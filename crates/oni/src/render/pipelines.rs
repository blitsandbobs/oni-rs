//! The render pipelines: every way something is drawn (opaque, see-through,
//! glowing, culled, the sky, the overlay …), each built from a [`Spec`].

use wgpu::{BlendState, CompareFunction, Face, TextureFormat, VertexBufferLayout};

use super::gltf::Vertex;
use super::{shaders, DecalVertex, OverlayVertex, ParticleVertex, DEPTH_FORMAT, PUSH_SIZE};

/// Additive: src × alpha + dst (glowing).
pub(super) const ADDITIVE: BlendState = BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

/// The colour left as it is (depth alone written).
const KEEP_COLOUR: BlendState = BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Zero,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

const ALPHA: BlendState = BlendState::ALPHA_BLENDING;

/// How a pipeline uses the depth buffer: whether it writes it, and its test.
#[derive(Clone, Copy)]
struct Depth {
    write: bool,
    test: CompareFunction,
}

impl Depth {
    /// Tested and written (solid things).
    const SOLID: Depth = Depth {
        write: true,
        test: CompareFunction::Less,
    };
    /// Tested, not written (see-through and glowing things).
    const TESTED: Depth = Depth {
        write: false,
        test: CompareFunction::Less,
    };
    /// Neither (over everything).
    const IGNORED: Depth = Depth {
        write: false,
        test: CompareFunction::Always,
    };
}

/// One pipeline: its shader stages and vertex layout, how it blends, its
/// depth use (none: no depth buffer at all) and which faces it culls.
#[derive(Clone, Copy)]
struct Spec<'a> {
    label: &'a str,
    layout: &'a wgpu::PipelineLayout,
    shader: &'a wgpu::ShaderModule,
    vertex: &'a str,
    fragment: &'a str,
    buffer: &'a VertexBufferLayout<'a>,
    blend: Option<BlendState>,
    depth: Option<Depth>,
    cull: Option<Face>,
}

fn build(device: &wgpu::Device, format: TextureFormat, s: Spec) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(s.label),
        layout: Some(s.layout),
        vertex: wgpu::VertexState {
            module: s.shader,
            entry_point: Some(s.vertex),
            buffers: std::slice::from_ref(s.buffer),
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: s.shader,
            entry_point: Some(s.fragment),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: s.blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: s.cull,
            ..Default::default()
        },
        depth_stencil: s.depth.map(|d| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: d.write,
            depth_compare: d.test,
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

fn shader(device: &wgpu::Device, label: &str, source: &str) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    })
}

/// The bind group layouts: the uniforms (group 0 of the world's shaders)
/// and a texture with its sampler.
pub(super) struct Layouts {
    pub(super) uniform: wgpu::BindGroupLayout,
    pub(super) texture: wgpu::BindGroupLayout,
}

impl Layouts {
    pub(super) fn new(device: &wgpu::Device) -> Layouts {
        let uniform = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let texture = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        Layouts { uniform, texture }
    }
}

pub(super) struct Pipelines {
    pub(super) opaque: wgpu::RenderPipeline,
    pub(super) blend: wgpu::RenderPipeline,
    pub(super) additive: wgpu::RenderPipeline,
    /// The one-sided level quads' (backs culled).
    pub(super) opaque_cull: wgpu::RenderPipeline,
    pub(super) blend_cull: wgpu::RenderPipeline,
    pub(super) additive_cull: wgpu::RenderPipeline,
    /// See-through walls (the camera's jello), and the objects in the
    /// camera's way (31 of 255).
    pub(super) jello: wgpu::RenderPipeline,
    pub(super) object_jello: wgpu::RenderPipeline,
    /// A body fading (invisibility), and magic effects over bodies.
    pub(super) faded: wgpu::RenderPipeline,
    pub(super) magic: wgpu::RenderPipeline,
    /// Lens flares: over everything; or (the option) tested against the
    /// characters' depth, which `char_depth` lays down.
    pub(super) flare: wgpu::RenderPipeline,
    pub(super) flare_depth: wgpu::RenderPipeline,
    pub(super) char_depth: wgpu::RenderPipeline,
    pub(super) sky: wgpu::RenderPipeline,
    pub(super) particle: wgpu::RenderPipeline,
    pub(super) decal: wgpu::RenderPipeline,
    pub(super) decal_additive: wgpu::RenderPipeline,
    pub(super) overlay: wgpu::RenderPipeline,
    pub(super) overlay_additive: wgpu::RenderPipeline,
}

impl Pipelines {
    pub(super) fn new(device: &wgpu::Device, format: TextureFormat, l: &Layouts) -> Pipelines {
        let world_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("level"),
            bind_group_layouts: &[&l.uniform, &l.texture],
            push_constant_ranges: &[wgpu::PushConstantRange {
                stages: wgpu::ShaderStages::VERTEX,
                range: 0..PUSH_SIZE,
            }],
        });
        let overlay_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("overlay"),
            bind_group_layouts: &[&l.texture],
            push_constant_ranges: &[],
        });
        let level_shader = shader(device, "level", shaders::LEVEL);
        let particle_shader = shader(device, "particle", shaders::PARTICLE);
        let decal_shader = shader(device, "decal", shaders::DECAL);
        let overlay_shader = shader(device, "overlay", shaders::OVERLAY);
        let level_vertex = VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, // pos
                1 => Float32x3, // normal
                2 => Float32x2, // uv
                3 => Float32x3, // color
            ],
        };
        let particle_vertex = VertexBufferLayout {
            array_stride: std::mem::size_of::<ParticleVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, // center
                1 => Float32,   // size
                2 => Float32x2, // corner
                3 => Float32x2, // uv
            ],
        };
        let decal_vertex = VertexBufferLayout {
            array_stride: std::mem::size_of::<DecalVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x3, // pos
                1 => Float32x2, // uv
                2 => Float32x4, // color
            ],
        };
        let overlay_vertex = VertexBufferLayout {
            array_stride: std::mem::size_of::<OverlayVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
        };

        // The level's, characters' and objects' draws (two-sided, but for
        // the level's one-sided quads: their backs culled, as the original
        // culls them).
        let level = Spec {
            label: "opaque",
            layout: &world_layout,
            shader: &level_shader,
            vertex: "vs_main",
            fragment: "fs_main",
            buffer: &level_vertex,
            blend: None,
            depth: Some(Depth::SOLID),
            cull: None,
        };
        let see_through = Spec {
            blend: Some(ALPHA),
            depth: Some(Depth::TESTED),
            ..level
        };
        // (Additive textures draw with the fog forced off, as the original's
        // GL engine does — `gl_utility.c`, "force fog off!")
        let glowing = Spec {
            blend: Some(ADDITIVE),
            depth: Some(Depth::TESTED),
            fragment: "fs_nofog",
            ..level
        };
        let culled = Some(Face::Back);
        let particle = Spec {
            label: "particle",
            shader: &particle_shader,
            fragment: "fs_main",
            buffer: &particle_vertex,
            ..glowing
        };
        let decal = Spec {
            label: "decal",
            shader: &decal_shader,
            fragment: "fs_main",
            buffer: &decal_vertex,
            ..see_through
        };
        let overlay = Spec {
            label: "overlay",
            layout: &overlay_layout,
            shader: &overlay_shader,
            fragment: "fs_main",
            buffer: &overlay_vertex,
            depth: None,
            ..see_through
        };
        let b = |s: Spec| build(device, format, s);
        Pipelines {
            opaque: b(level),
            blend: b(Spec {
                label: "alpha",
                ..see_through
            }),
            additive: b(Spec {
                label: "additive",
                ..glowing
            }),
            opaque_cull: b(Spec {
                label: "opaque culled",
                cull: culled,
                ..level
            }),
            blend_cull: b(Spec {
                label: "alpha culled",
                cull: culled,
                ..see_through
            }),
            additive_cull: b(Spec {
                label: "additive culled",
                cull: culled,
                ..glowing
            }),
            jello: b(Spec {
                label: "jello",
                fragment: "fs_jello",
                ..see_through
            }),
            object_jello: b(Spec {
                label: "object jello",
                fragment: "fs_jello_object",
                ..see_through
            }),
            // A faded body (blended at its alpha) and magic effects (added
            // on): their own vertex stages.
            faded: b(Spec {
                label: "faded",
                vertex: "vs_faded",
                fragment: "fs_faded",
                ..see_through
            }),
            magic: b(Spec {
                label: "magic",
                vertex: "vs_magic",
                fragment: "fs_magic",
                ..glowing
            }),
            flare: b(Spec {
                label: "flare",
                depth: Some(Depth::IGNORED),
                ..glowing
            }),
            flare_depth: b(Spec {
                label: "flare behind characters",
                depth: Some(Depth {
                    write: false,
                    test: CompareFunction::LessEqual,
                }),
                ..glowing
            }),
            // (The option: the characters' depth laid down with the colour
            // left as it is, then the flares tested against it.)
            char_depth: b(Spec {
                label: "character depth",
                blend: Some(KEEP_COLOUR),
                ..level
            }),
            // The sky: under everything, unfogged
            // (`ONiGameState_Display_NonReflectable`: fog, depth writes and
            // the depth test off).
            sky: b(Spec {
                label: "sky",
                fragment: "fs_nofog",
                depth: Some(Depth::IGNORED),
                ..level
            }),
            particle: b(particle),
            decal: b(decal),
            decal_additive: b(Spec {
                label: "decal additive",
                blend: Some(ADDITIVE),
                ..decal
            }),
            overlay: b(overlay),
            overlay_additive: b(Spec {
                blend: Some(ADDITIVE),
                ..overlay
            }),
        }
    }
}
