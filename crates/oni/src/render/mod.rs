//! wgpu renderer: loads a [`Scene`] onto the GPU and draws it with a textured,
//! baked-lit shader. Works both windowed and headless (offscreen).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use oni_schema::files::SkyFile;
use wgpu::util::DeviceExt;

use crate::anim::skel;
use crate::anim::skel::Character;
use crate::json;
use crate::world::lasers::Beam;
use crate::world::quads::Quads;
use billboard::Particle;
use gamma::GammaPass;
use gltf::{Prim, Scene, Vertex};
use pipelines::{Layouts, Pipelines};
use texanim::TexAnim;

pub use draw::*;
pub use world_pass::Viewpoint;

pub mod billboard;
pub mod camera;
pub mod draw;
pub mod frame;
pub mod gamma;
pub mod gltf;
mod pipelines;
mod shaders;
pub mod texanim;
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

    /// Billboard particles, batched by texture (each texture appended to
    /// the table). Each particle contributes a quad (4 verts / 6 indices);
    /// the quad is oriented in the vertex shader.
    fn upload_particles(&mut self, gpu: &Gpu, particles: &[Particle]) -> Vec<ParticleGroup> {
        let device = &gpu.device;
        let mut particle_tex: BTreeMap<PathBuf, usize> = BTreeMap::new();
        let mut batches: BTreeMap<usize, (Vec<ParticleVertex>, Vec<u32>)> = BTreeMap::new();
        for p in particles {
            let Some(path) = &p.texture else { continue };
            let tex = *particle_tex.entry(path.clone()).or_insert_with(|| {
                self.tex_bgs
                    .push(load_texture(gpu, &self.tex_bgl, &self.sampler, path));
                self.tex_bgs.len() - 1
            });
            let (verts, indices) = batches.entry(tex).or_default();
            let base = verts.len() as u32;
            // Corners CCW: (-,-) (+,-) (+,+) (-,+); the texture's top row on
            // the sprite's −Y side, as the original draws sprites.
            for (cx, cy, u, v) in [
                (-1.0, -1.0, 0.0, 0.0),
                (1.0, -1.0, 1.0, 0.0),
                (1.0, 1.0, 1.0, 1.0),
                (-1.0, 1.0, 0.0, 1.0),
            ] {
                verts.push(ParticleVertex {
                    center: p.position.to_array(),
                    size: p.size,
                    corner: [cx, cy],
                    uv: [u, v],
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        batches
            .into_iter()
            .map(|(texture, (verts, indices))| {
                let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("particle_vbuf"),
                    contents: bytemuck::cast_slice(&verts),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("particle_ibuf"),
                    contents: bytemuck::cast_slice(&indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                ParticleGroup {
                    vbuf,
                    ibuf,
                    count: indices.len() as u32,
                    texture,
                }
            })
            .collect()
    }

    /// A rigid model (a gun's `.glb`) as a character model whose every part
    /// rides the first bone — loaded once per file; None if it won't load.
    /// A model with every part's texture replaced by `texture` (a console's
    /// screen in its state), loaded once per pair.
    pub fn model_textured(&mut self, gpu: &Gpu, path: &Path, texture: &Path) -> Option<usize> {
        let key = PathBuf::from(format!("{}#{}", path.display(), texture.display()));
        if let Some(m) = self.models_by_path.get(&key) {
            return *m;
        }
        let texture = if texture.is_file() {
            texture.to_path_buf()
        } else {
            texture.with_file_name("NONE.png")
        };
        let m = skel::load_character(path).ok().map(|mut ch| {
            for p in &mut ch.parts {
                p.bone = 0;
                p.texture = Some(texture.clone());
            }
            self.add_character(gpu, &ch)
        });
        self.models_by_path.insert(key, m);
        m
    }

    pub fn model_from(&mut self, gpu: &Gpu, path: &Path) -> Option<usize> {
        if let Some(m) = self.models_by_path.get(path) {
            return *m;
        }
        let m = skel::load_character(path).ok().map(|mut ch| {
            for p in &mut ch.parts {
                p.bone = 0;
            }
            self.add_character(gpu, &ch)
        });
        self.models_by_path.insert(path.to_path_buf(), m);
        m
    }

    /// Uploads a character model's bone-local parts and returns its model index
    /// (for [`CharDraw::model`]). Several world instances can share one uploaded
    /// model, each drawn with its own pose. Character textures are appended to
    /// the shared texture table and de-duplicated within this model.
    /// The level's sky (`levels/NN/sky.json`,;
    /// `MSrGeomContext_Method_Skybox_Create`): a box 5 each way round the
    /// eye, its top, left, right, front and back faces each one texture
    /// across it (clamped at the edges, so the faces meet cleanly). None
    /// without the file.
    pub fn attach_sky(&mut self, gpu: &Gpu, level_dir: &Path) {
        self.sky.clear();
        let Some(doc) = json::read_some::<SkyFile>(level_dir.join("sky.json")) else {
            return;
        };
        const D: f32 = 5.0;
        let corner = [
            [-D, D, -D],
            [D, D, -D],
            [D, D, D],
            [-D, D, D],
            [-D, -D, -D],
            [D, -D, -D],
            [D, -D, D],
            [-D, -D, D],
        ];
        // (Top, left, right, front, back: the corners each face takes, in
        // the order of its texture's (0,0), (1,0), (1,1), (0,1).)
        const FACES: [[usize; 4]; 5] = [
            [3, 2, 1, 0],
            [3, 0, 4, 7],
            [1, 2, 6, 5],
            [0, 1, 5, 4],
            [2, 3, 7, 6],
        ];
        const UV: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let sampler = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let common = level_dir.join("../../common/textures");
        for (face, name) in FACES.iter().zip(&doc.textures) {
            let Some(name) = name else { continue };
            let path = [
                level_dir.join("textures").join(format!("{name}.png")),
                common.join(format!("{name}.png")),
            ]
            .into_iter()
            .find(|p| p.is_file());
            let Some((w, h, rgba)) = path.and_then(|p| load_png(&p).ok()) else {
                continue;
            };
            self.tex_bgs
                .push(make_texture_bg(gpu, &self.tex_bgl, &sampler, w, h, &rgba));
            let texture = self.tex_bgs.len() - 1;
            let vertices = face
                .iter()
                .zip(UV)
                .map(|(&c, uv)| Vertex {
                    pos: corner[c],
                    normal: [0.0, 1.0, 0.0],
                    uv,
                    color: [0.8; 3],
                })
                .collect();
            let prim = Prim {
                vertices,
                indices: vec![0, 1, 2, 0, 2, 3],
                texture: None,
                blend: false,
                additive: false,
                door: None,
                leaf: 0,
                visible: true,
                collide: false,
                env_ref: None,
                glass: None,
                one_sided: false,
            };
            self.sky.push(SkyFace {
                prim: upload_prim(&gpu.device, &prim),
                texture,
            });
        }
    }

    /// The movie's picture this frame (`w` × `h` RGBA, display values): its
    /// texture made the first time (or at a new size), then rewritten.
    pub fn movie_frame(&mut self, gpu: &Gpu, w: u32, h: u32, rgba: &[u8]) {
        if self.movie.as_ref().is_none_or(|m| m.size != (w, h)) {
            let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("movie"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            // (Smoothed as it is scaled to the window.)
            let bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("movie"),
                layout: &self.tex_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.tex_bgs.push(bg);
            self.movie = Some(Movie {
                texture: tex,
                index: self.tex_bgs.len() - 1,
                size: (w, h),
            });
        }
        let Some(Movie { texture: tex, .. }) = &self.movie else {
            return;
        };
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * w),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn add_character(&mut self, gpu: &Gpu, ch: &Character) -> usize {
        let device = &gpu.device;
        let mut char_tex: BTreeMap<PathBuf, usize> = BTreeMap::new();
        let mut prims = Vec::with_capacity(ch.parts.len());
        for part in &ch.parts {
            let texture = part.texture.as_ref().map(|path| {
                *char_tex.entry(path.clone()).or_insert_with(|| {
                    self.tex_bgs
                        .push(load_texture(gpu, &self.tex_bgl, &self.sampler, path));
                    let i = self.tex_bgs.len() - 1;
                    self.tex_paths.insert(i, path.clone());
                    i
                })
            });
            let bucket = if part.additive {
                Bucket::Additive
            } else if part.blend {
                Bucket::Alpha
            } else {
                Bucket::Opaque
            };
            let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("char_vbuf"),
                contents: bytemuck::cast_slice(&part.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("char_ibuf"),
                contents: bytemuck::cast_slice(&part.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
            prims.push(GpuPrim {
                vbuf,
                ibuf,
                count: part.indices.len() as u32,
                texture: texture.unwrap_or(usize::MAX),
                bucket,
                door: None,
                env_ref: None,
                glass: None,
                bone: Some(part.bone),
                cull: false,
            });
        }
        // (Its animated textures' frames, once the table is known.)
        for i in char_tex.into_values() {
            self.animate_texture(gpu, i);
        }
        self.char_models.push(CharModel { prims });
        self.char_models.len() - 1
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

/// Some of a prim's triangles: their index buffer and its length.
struct Indices {
    buf: wgpu::Buffer,
    count: u32,
}

/// A prim split for the jello: its solid rest and its see-through part.
struct JelloSplit {
    solid: Indices,
    seen: Indices,
}

/// The jello last built: for which quads (sorted), and each prim's split
/// (by prim index).
#[derive(Default)]
struct JelloCache {
    quads: Vec<u32>,
    split: HashMap<usize, JelloSplit>,
}

/// A batch of decals sharing a texture and a blend: its vertex and index
/// buffers, its index count.
struct DecalBatch {
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    count: u32,
    texture: usize,
    additive: bool,
}

/// One face of the sky box, and its texture.
struct SkyFace {
    prim: GpuPrim,
    texture: usize,
}

/// The depth buffer, and the size it was made for.
struct DepthTarget {
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// The movie playing's picture: its texture (rewritten each frame), its
/// place in the texture table, its size.
struct Movie {
    texture: wgpu::Texture,
    index: usize,
    size: (u32, u32),
}

/// A level prim's triangles (its index list) and the quad each came from.
struct TriQuads {
    indices: Vec<u32>,
    quads: Vec<u32>,
}

/// How wide a drawn laser beam is.
const BEAM_WIDTH: f32 = 0.25;

impl Renderer {
    /// Learns which level quad each of the scene's level triangles came
    /// from (matching their corners exactly: the converter copies them),
    /// so quads can be drawn see-through.
    pub fn attach_quads(&mut self, scene: &Scene, quads: &Quads) {
        // (A triangle by its corners in any order: a quad may be wound
        // either way round to face along its plane.)
        let key = |a: [f32; 3], b: [f32; 3], c: [f32; 3]| -> [u32; 9] {
            let mut t = [a, b, c].map(|v| v.map(f32::to_bits));
            t.sort_unstable();
            std::array::from_fn(|i| t[i / 3][i % 3])
        };
        let mut by_tri = HashMap::new();
        for (qi, q) in quads.quads.iter().enumerate() {
            let p = |k: usize| quads.corner(q, k).to_array();
            by_tri.insert(key(p(0), p(1), p(2)), qi as u32);
            if q.corners() == 4 {
                by_tri.insert(key(p(0), p(2), p(3)), qi as u32);
            }
        }
        self.tri_quads = scene
            .prims
            .iter()
            .filter(|p| p.visible)
            .map(|p| {
                let at = |i: u32| p.vertices[i as usize].pos;
                let tris: Vec<u32> = p
                    .indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|t| {
                        by_tri
                            .get(&key(at(t[0]), at(t[1]), at(t[2])))
                            .copied()
                            .unwrap_or(u32::MAX)
                    })
                    .collect();
                tris.iter().any(|&q| q != u32::MAX).then(|| TriQuads {
                    indices: p.indices.clone(),
                    quads: tris,
                })
            })
            .collect();
    }

    /// How many see-through (jello) triangles the last frame drew.
    pub fn jello_triangles(&self) -> u32 {
        self.jello_cache
            .split
            .values()
            .map(|s| s.seen.count / 3)
            .sum()
    }

    /// How many of those were doors' (a closed door's own quads).
    pub fn jello_door_triangles(&self) -> u32 {
        self.jello_cache
            .split
            .iter()
            .filter(|(&k, _)| self.prims.get(k).is_some_and(|p| p.door.is_some()))
            .map(|(_, s)| s.seen.count / 3)
            .sum()
    }

    /// Rebuilds the see-through split of the prims the jello touches, when
    /// it changed.
    fn jello_buffers(&mut self, gpu: &Gpu) {
        let mut want = self.scene.jello.clone();
        want.sort_unstable();
        if want == self.jello_cache.quads {
            return;
        }
        let set: HashSet<u32> = want.iter().copied().collect();
        let mut split = HashMap::new();
        for (k, tq) in self.tri_quads.iter().enumerate() {
            let Some(tq) = tq else { continue };
            if !tq.quads.iter().any(|q| set.contains(q)) {
                continue;
            }
            let (mut solid, mut seen) = (Vec::new(), Vec::new());
            for (t, q) in tq.indices.as_chunks::<3>().0.iter().zip(&tq.quads) {
                if set.contains(q) {
                    &mut seen
                } else {
                    &mut solid
                }
                .extend_from_slice(t);
            }
            let indices = |v: &[u32]| Indices {
                buf: gpu
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("jello ibuf"),
                        contents: bytemuck::cast_slice(if v.is_empty() {
                            &[0u32, 0, 0][..]
                        } else {
                            v
                        }),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
                count: v.len() as u32,
            };
            split.insert(
                k,
                JelloSplit {
                    solid: indices(&solid),
                    seen: indices(&seen),
                },
            );
        }
        self.jello_cache = JelloCache { quads: want, split };
    }

    /// Draws this frame's overlay over the target, in order.
    fn overlay_pass(
        &mut self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) {
        let draws = std::mem::take(&mut self.overlay);
        if draws.is_empty() {
            return;
        }
        let [w, h] = self.overlay_size;
        let mut verts: Vec<OverlayVertex> = Vec::new();
        let mut batches: Vec<(Option<usize>, bool, Range<u32>)> = Vec::new();
        for d in &draws {
            let tex = d.texture.as_ref().map(|p| {
                if let (true, Some(movie)) = (p.as_path() == Path::new(MOVIE_TEXTURE), &self.movie)
                {
                    return movie.index;
                }
                if let Some(&i) = self.overlay_textures.get(p) {
                    return i;
                }
                self.tex_bgs
                    .push(load_texture(gpu, &self.tex_bgl, &self.nearest, p));
                let i = self.tex_bgs.len() - 1;
                self.overlay_textures.insert(p.clone(), i);
                i
            });
            let start = verts.len() as u32;
            for v in &d.tris {
                verts.push(OverlayVertex {
                    pos: [v[0] / w * 2.0 - 1.0, 1.0 - v[1] / h * 2.0],
                    uv: [v[2], v[3]],
                    color: d.color,
                });
            }
            let end = verts.len() as u32;
            match batches.last_mut() {
                Some((t, a, r)) if *t == tex && *a == d.additive && r.end == start => r.end = end,
                _ => batches.push((tex, d.additive, start..end)),
            }
        }
        if verts.is_empty() {
            return;
        }
        let vbuf = gpu
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("overlay vbuf"),
                contents: bytemuck::cast_slice(&verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_vertex_buffer(0, vbuf.slice(..));
        for (tex, additive, range) in batches {
            pass.set_pipeline(if additive {
                &self.pipes.overlay_additive
            } else {
                &self.pipes.overlay
            });
            let bg = tex
                .and_then(|t| self.tex_bgs.get(t))
                .unwrap_or(&self.overlay_white);
            pass.set_bind_group(0, bg, &[]);
            pass.draw(range, 0..1);
        }
    }

    /// Takes the animated textures (`common/texture_animations.json`) and
    /// loads the frames of those among the scene's and models' textures;
    /// models added later get theirs as they load.
    pub fn attach_texture_anims(&mut self, gpu: &Gpu, anims: &HashMap<String, TexAnim>) {
        self.tex_anims = anims.clone();
        let loaded: Vec<usize> = self.tex_paths.keys().copied().collect();
        for i in loaded {
            self.animate_texture(gpu, i);
        }
    }

    /// The animated textures loaded, by file stem, with the frame each
    /// shows now (sorted by name).
    pub fn animated_textures(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = self
            .animated
            .iter()
            .filter_map(|(i, (anim, _))| {
                let stem = self
                    .tex_paths
                    .get(i)?
                    .file_stem()?
                    .to_string_lossy()
                    .into_owned();
                Some((stem, anim.frame(self.scene.anim_time, 0)))
            })
            .collect();
        out.sort();
        out.dedup_by(|a, b| a.0 == b.0);
        out
    }

    /// Loads texture `i`'s frames if it animates.
    fn animate_texture(&mut self, gpu: &Gpu, i: usize) {
        if self.animated.contains_key(&i) {
            return;
        }
        let Some(stem) = self
            .tex_paths
            .get(&i)
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
        else {
            return;
        };
        let Some(anim) = self.tex_anims.get(&stem).cloned() else {
            return;
        };
        let mut frames = vec![i];
        for f in anim.frames.iter().skip(1) {
            frames.push(self.texture_index(gpu, f));
        }
        self.animated.insert(i, (anim, frames));
    }

    /// The texture showing for texture `i` now: an animated one's frame at
    /// the game time (`M3iResolveTexture`; the level's draws carry no random
    /// index of their own: 0).
    fn shown(&self, i: usize) -> usize {
        match self.animated.get(&i) {
            Some((anim, frames)) => {
                frames[anim.frame(self.scene.anim_time, 0).min(frames.len() - 1)]
            }
            None => i,
        }
    }

    /// An overlay texture made in memory (`name`: how draws refer to it;
    /// given again, replaced), drawn smoothed or pixel for pixel.
    pub fn overlay_texture(
        &mut self,
        gpu: &Gpu,
        name: &Path,
        w: u32,
        h: u32,
        rgba: &[u8],
        smooth: bool,
    ) {
        let sampler = if smooth { &self.sampler } else { &self.nearest };
        self.tex_bgs
            .push(make_texture_bg(gpu, &self.tex_bgl, sampler, w, h, rgba));
        let i = self.tex_bgs.len() - 1;
        self.overlay_textures.insert(name.to_path_buf(), i);
    }

    /// Whether an overlay texture `name` is there (made or loaded).
    pub fn has_overlay_texture(&self, name: &Path) -> bool {
        self.overlay_textures.contains_key(name)
    }

    /// A texture from a PNG file, loaded once.
    fn texture_index(&mut self, gpu: &Gpu, path: &Path) -> usize {
        if let Some(&i) = self.textures_by_path.get(path) {
            return i;
        }
        let (w, h, rgba) = load_png(path).unwrap_or_else(|_| (1, 1, vec![255, 255, 255, 255]));
        self.tex_bgs.push(make_texture_bg(
            gpu,
            &self.tex_bgl,
            &self.sampler,
            w,
            h,
            &rgba,
        ));
        let i = self.tex_bgs.len() - 1;
        self.textures_by_path.insert(path.to_path_buf(), i);
        i
    }

    /// This frame's particle sprites as additive textured quads, one mesh
    /// per texture.
    fn sprite_prims(&mut self, gpu: &Gpu, right: Vec3, up: Vec3) -> Vec<GpuPrim> {
        let sprites = std::mem::take(&mut self.scene.sprites);
        let mut by_texture: BTreeMap<(usize, bool), (Vec<Vertex>, Vec<u32>)> = Default::default();
        for s in &sprites {
            let t = self.texture_index(gpu, &s.texture);
            if let SpriteMode::Quad(corners) = s.mode {
                let (verts, idx) = by_texture.entry((t, s.no_depth)).or_default();
                let base = verts.len() as u32;
                for (p, uv, color) in corners {
                    verts.push(Vertex {
                        pos: p.into(),
                        normal: [0.0, 1.0, 0.0],
                        uv,
                        color,
                    });
                }
                idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
                continue;
            }
            let (mut x, mut y) = match s.mode {
                SpriteMode::Facing => (right, up),
                // Its direction's on-screen heading becomes its X.
                SpriteMode::Rotated(d) => {
                    let (ox, oy) = (right.dot(d), up.dot(d));
                    let l = (ox * ox + oy * oy).sqrt();
                    let (ox, oy) = if l * l < 1e-8 {
                        (1.0, 0.0)
                    } else {
                        (ox / l, oy / l)
                    };
                    (ox * right + oy * up, oy * right - ox * up)
                }
                // Along its direction; across it, square to the line of
                // sight to it.
                SpriteMode::Billboard(d) => {
                    let x = d.try_normalize().unwrap_or(Vec3::Y);
                    (
                        x,
                        x.cross(s.at - self.scene.eye).try_normalize().unwrap_or(up),
                    )
                }
                SpriteMode::Fixed([u, v]) => (u, v),
                SpriteMode::Quad(_) => unreachable!("drawn above"),
            };
            if s.rotation != 0.0 {
                let (sin, cos) = s.rotation.to_radians().sin_cos();
                (x, y) = (x * cos - y * sin, x * sin + y * cos);
            }
            let (x, y) = (x * s.size[0], y * s.size[1]);
            let (verts, idx) = by_texture.entry((t, s.no_depth)).or_default();
            let base = verts.len() as u32;
            // (The texture's top row — v 0 — on the sprite's −Y side, as the
            // original's sprite drawing has it.)
            for (p, uv) in [
                (s.at - x - y, [0.0, 0.0]),
                (s.at + x - y, [1.0, 0.0]),
                (s.at + x + y, [1.0, 1.0]),
                (s.at - x + y, [0.0, 1.0]),
            ] {
                let uv = if s.contrail { [uv[1], uv[0]] } else { uv };
                verts.push(Vertex {
                    pos: p.into(),
                    normal: [0.0, 1.0, 0.0],
                    uv,
                    color: s.color,
                });
            }
            idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        by_texture
            .into_iter()
            .map(|((t, flare), (vertices, indices))| {
                let prim = Prim {
                    vertices,
                    indices,
                    texture: None,
                    blend: false,
                    additive: true,
                    door: None,
                    leaf: 0,
                    visible: true,
                    collide: false,
                    env_ref: None,
                    glass: None,
                    one_sided: false,
                };
                let mut g = upload_prim(&gpu.device, &prim);
                g.texture = t;
                if flare {
                    g.bucket = Bucket::Flare;
                }
                g
            })
            .collect()
    }

    /// This frame's decals as meshes: consecutive ones sharing a texture
    /// and blend in one (so the drawing order holds).
    fn decal_batches(&mut self, gpu: &Gpu) -> Vec<DecalBatch> {
        let decals = std::mem::take(&mut self.scene.decals);
        let mut batches: Vec<(usize, bool, Vec<DecalVertex>, Vec<u32>)> = Vec::new();
        for d in &decals {
            let t = self.texture_index(gpu, &d.texture);
            if !batches
                .last()
                .is_some_and(|b| b.0 == t && b.1 == d.additive)
            {
                batches.push((t, d.additive, Vec::new(), Vec::new()));
            }
            let b = batches.last_mut().unwrap();
            let base = b.2.len() as u32;
            let m = &d.positions;
            for k in 0..m.positions.len() {
                // Lit as the level is (its baked shades, a little brighter).
                let s = m.shades[k];
                let ch = |shift: u32| (((s >> shift) & 0xFF) as f32 / 255.0).max(0.12) * 1.25;
                b.2.push(DecalVertex {
                    pos: m.positions[k].into(),
                    uv: m.uvs[k],
                    color: [ch(16), ch(8), ch(0), d.alpha],
                });
            }
            b.3.extend(m.indices.iter().map(|&i| base + u32::from(i)));
        }
        batches
            .into_iter()
            .filter(|b| !b.3.is_empty())
            .map(|(t, additive, v, i)| {
                let vbuf = gpu
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("decal vbuf"),
                        contents: bytemuck::cast_slice(&v),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                let ibuf = gpu
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("decal ibuf"),
                        contents: bytemuck::cast_slice(&i),
                        usage: wgpu::BufferUsages::INDEX,
                    });
                DecalBatch {
                    vbuf,
                    ibuf,
                    count: i.len() as u32,
                    texture: t,
                    additive,
                }
            })
            .collect()
    }

    /// This frame's laser beams as one additive strip mesh.
    fn beam_prim(&self, device: &wgpu::Device, right: Vec3, up: Vec3) -> Option<GpuPrim> {
        if self.scene.beams.is_empty() {
            return None;
        }
        let forward = right.cross(up).normalize_or_zero();
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for &Beam {
            from: a,
            to: b,
            color,
        } in &self.scene.beams
        {
            let side = (b - a).cross(forward).try_normalize().unwrap_or(up) * BEAM_WIDTH;
            let base = vertices.len() as u32;
            for p in [a - side, a + side, b + side, b - side] {
                vertices.push(Vertex {
                    pos: p.into(),
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                    color,
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        let prim = Prim {
            vertices,
            indices,
            texture: None,
            blend: false,
            additive: true,
            door: None,
            leaf: 0,
            visible: true,
            collide: false,
            env_ref: None,
            glass: None,
            one_sided: false,
        };
        Some(upload_prim(device, &prim))
    }
}

fn upload_prim(device: &wgpu::Device, p: &Prim) -> GpuPrim {
    let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("vbuf"),
        contents: bytemuck::cast_slice(&p.vertices),
        usage: wgpu::BufferUsages::VERTEX,
    });
    let ibuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("ibuf"),
        contents: bytemuck::cast_slice(&p.indices),
        usage: wgpu::BufferUsages::INDEX,
    });
    let bucket = if p.additive {
        Bucket::Additive
    } else if p.blend {
        Bucket::Alpha
    } else {
        Bucket::Opaque
    };
    GpuPrim {
        vbuf,
        ibuf,
        count: p.indices.len() as u32,
        texture: p.texture.unwrap_or(usize::MAX),
        bucket,
        door: p.door.map(|d| (d, p.leaf)),
        env_ref: p.env_ref,
        glass: p.glass,
        bone: None,
        cull: p.one_sided,
    }
}

/// The world's sampler: repeating, smoothed and mipmapped. (Anisotropic,
/// #97: floors and walls at a slant stay sharp at today's resolutions.)
fn level_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: 16,
        ..Default::default()
    })
}

/// The overlay's sampler: unfiltered, clamped (as the original draws the
/// HUD).
fn nearest_sampler(device: &wgpu::Device) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::FilterMode::Nearest,
        ..Default::default()
    })
}

/// A texture file's bind group (missing or unreadable: magenta).
fn load_texture(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    path: &Path,
) -> wgpu::BindGroup {
    let (w, h, rgba) = load_png(path).unwrap_or_else(|_| (1, 1, vec![255, 0, 255, 255]));
    make_texture_bg(gpu, layout, sampler, w, h, &rgba)
}

fn make_texture_bg(
    gpu: &Gpu,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    w: u32,
    h: u32,
    rgba: &[u8],
) -> wgpu::BindGroup {
    // Full mip chain (CPU box-filter) — kills distant-texture shimmer.
    let mips = generate_mips(w, h, rgba.to_vec());
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tex"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, (lw, lh, data)) in mips.iter().enumerate() {
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * lw),
                rows_per_image: Some(*lh),
            },
            wgpu::Extent3d {
                width: *lw,
                height: *lh,
                depth_or_array_layers: 1,
            },
        );
    }
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tex"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Builds a full mip chain by 2×2 box filtering, averaging RGB in **linear**
/// space (sRGB-correct) and alpha directly, down to 1×1.
fn generate_mips(w: u32, h: u32, base: Vec<u8>) -> Vec<(u32, u32, Vec<u8>)> {
    let lut: [f32; 256] = std::array::from_fn(|i| {
        let x = i as f32 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let to_srgb = |x: f32| -> u8 {
        let v = if x <= 0.0031308 {
            x * 12.92
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        };
        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
    };

    let mut chain = vec![(w, h, base)];
    loop {
        let (pw, ph, prev) = {
            let last = chain.last().unwrap();
            if last.0 == 1 && last.1 == 1 {
                break;
            }
            (last.0, last.1, last.2.clone())
        };
        let (nw, nh) = ((pw / 2).max(1), (ph / 2).max(1));
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                let mut acc = [0f32; 4];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let sx = (x * 2 + dx).min(pw - 1);
                        let sy = (y * 2 + dy).min(ph - 1);
                        let o = ((sy * pw + sx) * 4) as usize;
                        acc[0] += lut[prev[o] as usize];
                        acc[1] += lut[prev[o + 1] as usize];
                        acc[2] += lut[prev[o + 2] as usize];
                        acc[3] += prev[o + 3] as f32 / 255.0;
                    }
                }
                let o = ((y * nw + x) * 4) as usize;
                out[o] = to_srgb(acc[0] / 4.0);
                out[o + 1] = to_srgb(acc[1] / 4.0);
                out[o + 2] = to_srgb(acc[2] / 4.0);
                out[o + 3] = (acc[3] / 4.0 * 255.0 + 0.5) as u8;
            }
        }
        chain.push((nw, nh, out));
    }
    chain
}

/// Loads a PNG as RGBA8.
pub(crate) fn load_png(path: &Path) -> io::Result<(u32, u32, Vec<u8>)> {
    let file = File::open(path)?;
    let decoder = png::Decoder::new(file);
    let mut reader = decoder.read_info().map_err(io::Error::other)?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(io::Error::other)?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return Err(io::Error::other("unsupported PNG color type")),
    };
    Ok((info.width, info.height, rgba))
}
