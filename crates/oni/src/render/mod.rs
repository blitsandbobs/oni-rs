//! wgpu renderer: loads a [`Scene`] onto the GPU and draws it with a textured,
//! baked-lit shader. Works both windowed and headless (offscreen).

use std::collections::HashMap;
use std::path::PathBuf;

use bytemuck::{Pod, Zeroable};
use glam::Mat4;

use billboard::Particle;
use effects::DecalBatch;
use gamma::GammaPass;
use gltf::Scene;
use jello::{JelloCache, TriQuads};
use models::{upload_prim, SkyFace};
use pipelines::{Layouts, Pipelines};
use texanim::TexAnim;
use textures::{level_sampler, load_texture, make_texture_bg, nearest_sampler, Movie};

pub use draw::*;
pub(crate) use textures::load_png;
pub use world_pass::Viewpoint;

pub mod billboard;
pub mod camera;
pub mod draw;
pub mod frame;
pub mod gamma;
pub mod gltf;
pub mod texanim;

mod effects;
mod jello;
mod models;
mod overlay;
mod pipelines;
mod shaders;
mod textures;
mod world_pass;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// A GPU device + queue (no surface — usable headless).
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    pub async fn new(compatible_surface: Option<&wgpu::Surface<'_>>) -> Gpu {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface,
                force_fallback_adapter: false,
            })
            .await
            .expect("no suitable GPU adapter");
        let limits = wgpu::Limits {
            max_push_constant_size: 128, // a 4x4 model matrix and a vec4
            ..wgpu::Limits::default()
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("oni"),
                required_features: wgpu::Features::PUSH_CONSTANTS,
                required_limits: limits,
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                trace: wgpu::Trace::Off,
            })
            .await
            .expect("failed to create device");
        Gpu {
            instance,
            adapter,
            device,
            queue,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    /// The fog's colour (rgb), and its start and end in screen depth (−1 at
    /// the near plane, 1 at the far).
    fog_color: [f32; 4],
    fog: [f32; 4],
}

/// One corner of a billboard quad. The world position is built in the vertex
/// shader as `center + (cam_right * corner.x + cam_up * corner.y) * size`, so
/// the quad always faces the camera.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParticleVertex {
    center: [f32; 3],
    size: f32,
    corner: [f32; 2],
    uv: [f32; 2],
}

/// One corner of a decal: where, its texture coordinate, its colour
/// (lighting × opacity).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DecalVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

/// Camera billboard basis, pushed per particle draw (right/up world vectors).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BillboardPush {
    right: [f32; 3],
    _pad0: f32,
    up: [f32; 3],
    _pad1: f32,
}

/// One corner of a screen-space overlay triangle (the HUD, text, the
/// letterbox): already in clip space, its texture coordinate, its colour.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct OverlayVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

/// A batch of billboards sharing one texture.
struct ParticleGroup {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    texture: usize,
}

/// Which blend bucket a primitive draws in (controls pass order + pipeline).
#[derive(Clone, Copy, PartialEq)]
enum Bucket {
    Opaque,
    Alpha,
    Additive,
    /// Lens flares: added over everything, without the depth test.
    Flare,
}

struct GpuPrim {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    texture: usize,
    bucket: Bucket,
    /// The door (object id) and leaf this is: drawn where the leaf has moved.
    door: Option<(u32, u8)>,
    /// The `env_show` reference it is drawn by.
    env_ref: Option<u32>,
    glass: Option<u32>,
    /// Bone index for a character part (world matrix comes from the pose), or
    /// `None` for pre-baked world-space environment geometry (identity model).
    bone: Option<usize>,
    /// Culled from behind (a one-sided level quad).
    cull: bool,
}

/// One uploaded character model (its bone-local parts). Several world instances
/// (fighters) can draw the same model with different per-instance poses, so the
/// mesh is uploaded once here and referenced by index.
struct CharModel {
    prims: Vec<GpuPrim>,
}

/// The push constants: a model matrix and a vec4 — for most draws an
/// override shade (r, g, b, on: flat lighting, `env_shade`), for the faded
/// and magic draws (alpha, time, kind).
const PUSH_SIZE: u32 = 80;

/// A draw's push constants: its model matrix, and the vec4.
fn push_block(model: Mat4, extra: [f32; 4]) -> [f32; 20] {
    let mut b = [0.0f32; 20];
    b[..16].copy_from_slice(&model.to_cols_array());
    b[16..].copy_from_slice(&extra);
    b
}

/// An override shade as the push constants' vec4 (none: off).
fn shade_extra(shade: Option<[f32; 3]>) -> [f32; 4] {
    shade.map_or([0.0; 4], |[r, g, b]| [r, g, b, 1.0])
}

pub struct Renderer {
    pipes: Pipelines,
    /// The world as this frame shows it (`render/frame.rs` fills it).
    pub scene: draw::Scene,
    /// The HUD's textures (unfiltered, as the original draws it), by file.
    overlay_textures: HashMap<PathBuf, usize>,
    /// The movie playing's picture (`app/movie.rs`): its texture (rewritten each
    /// frame), its place in `tex_bgs`, its size. An overlay draws it by
    /// naming [`MOVIE_TEXTURE`].
    movie: Option<Movie>,
    overlay_white: wgpu::BindGroup,
    nearest: wgpu::Sampler,
    /// This frame's overlay, in screen pixels of a screen `overlay_size`
    /// big (scaled to the target).
    pub overlay: Vec<OverlayDraw>,
    pub overlay_size: [f32; 2],
    /// The gamma option (0–1; 0.5 leaves the frame as drawn): `render/gamma.rs`.
    pub gamma: f32,
    gamma_pass: GammaPass,
    /// The level's prims' triangles by quad (`attach_quads`), for drawing
    /// some quads see-through.
    tri_quads: Vec<Option<TriQuads>>,
    /// Index buffers for the jello last built: for it, per prim, the solid
    /// rest and the see-through part.
    jello_cache: JelloCache,
    uniform_buf: wgpu::Buffer,
    uniform_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    tex_bgs: Vec<wgpu::BindGroup>,
    default_tex: wgpu::BindGroup,
    prims: Vec<GpuPrim>,
    char_models: Vec<CharModel>,
    /// Rigid models loaded by file (guns), drawn as one-bone characters.
    models_by_path: HashMap<PathBuf, Option<usize>>,
    textures_by_path: HashMap<PathBuf, usize>,
    /// The scene's and models' textures by index, their files (to find the
    /// animated ones).
    tex_paths: HashMap<usize, PathBuf>,
    /// The animated textures (by file stem) and, for each loaded one, its
    /// frames' texture indices (`texanim`).
    tex_anims: HashMap<String, TexAnim>,
    animated: HashMap<usize, (TexAnim, Vec<usize>)>,
    particles: Vec<ParticleGroup>,
    depth: Option<DepthTarget>,
    /// The characters' depth alone, for the lens flares when characters hide
    /// them (`flares_behind_characters`).
    char_depth: Option<wgpu::TextureView>,
    /// An option, off as the original draws it (#58,,
    /// *Lens flares*): lens flares tested against the characters' depth, so
    /// a body covers the glow behind it. The level still hides them only by
    /// the visibility ray.
    pub flares_behind_characters: bool,
    /// The level's sky: its box's faces, each a quad round
    /// the eye with its texture (in `tex_bgs`), drawn first — no depth, no
    /// fog — and its pipeline.
    sky: Vec<SkyFace>,
}

impl Renderer {
    pub fn new(
        gpu: &Gpu,
        scene: &Scene,
        particles: &[Particle],
        format: wgpu::TextureFormat,
    ) -> Renderer {
        let device = &gpu.device;
        let layouts = Layouts::new(device);
        let pipes = Pipelines::new(device, format, &layouts);
        let Layouts {
            uniform: uniform_bgl,
            texture: tex_bgl,
        } = layouts;
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("uniform"),
            layout: &uniform_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buf.as_entire_binding(),
            }],
        });
        let sampler = level_sampler(device);
        let nearest = nearest_sampler(device);
        // Textures (missing/unreadable → magenta placeholder). Scene textures
        // keep their indices; character textures are appended and mapped.
        let mut tex_bgs = Vec::with_capacity(scene.textures.len());
        let mut tex_paths = HashMap::new();
        for path in &scene.textures {
            tex_paths.insert(tex_bgs.len(), path.clone());
            tex_bgs.push(load_texture(gpu, &tex_bgl, &sampler, path));
        }
        let default_tex = make_texture_bg(gpu, &tex_bgl, &sampler, 1, 1, &[200, 200, 200, 255]);
        let overlay_white = make_texture_bg(gpu, &tex_bgl, &nearest, 1, 1, &[255, 255, 255, 255]);
        let prims: Vec<GpuPrim> = scene
            .prims
            .iter()
            .filter(|p| p.visible)
            .map(|p| upload_prim(device, p))
            .collect();
        let mut r = Renderer {
            pipes,
            overlay_textures: Default::default(),
            movie: None,
            overlay_white,
            nearest,
            scene: draw::Scene::default(),
            overlay: Vec::new(),
            overlay_size: [640.0, 480.0],
            gamma: 0.5,
            gamma_pass: GammaPass::new(device, format),
            tri_quads: Vec::new(),
            jello_cache: Default::default(),
            char_depth: None,
            flares_behind_characters: false,
            sky: Vec::new(),
            uniform_buf,
            uniform_bg,
            tex_bgl,
            sampler,
            tex_bgs,
            default_tex,
            prims,
            char_models: Vec::new(),
            models_by_path: Default::default(),
            textures_by_path: Default::default(),
            tex_paths,
            tex_anims: Default::default(),
            animated: Default::default(),
            particles: Vec::new(),
            depth: None,
        };
        r.particles = r.upload_particles(gpu, particles);
        r
    }

    fn ensure_depth(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        if self
            .depth
            .as_ref()
            .is_some_and(|d| d.width == w && d.height == h)
        {
            return;
        }
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth = Some(DepthTarget {
            view,
            width: w,
            height: h,
        });
        let chars = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("character depth"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.char_depth = Some(chars.create_view(&wgpu::TextureViewDescriptor::default()));
    }
}

/// The depth buffer, and the size it was made for.
struct DepthTarget {
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}
