//! Uploading geometry: the level's prims, character and rigid models, the
//! sky box and the particles.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use oni_schema::files::SkyFile;
use wgpu::util::DeviceExt;

use super::billboard::Particle;
use super::gltf::{Prim, Vertex};
use super::textures::{load_png, load_texture, make_texture_bg};
use super::{Bucket, CharModel, Gpu, GpuPrim, ParticleGroup, ParticleVertex, Renderer};
use crate::anim::skel::{self, Character};
use crate::json;

pub(super) fn upload_prim(device: &wgpu::Device, p: &Prim) -> GpuPrim {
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

/// One face of the sky box, and its texture.
pub(super) struct SkyFace {
    pub(super) prim: GpuPrim,
    pub(super) texture: usize,
}

impl Renderer {
    /// Billboard particles, batched by texture (each texture appended to
    /// the table). Each particle contributes a quad (4 verts / 6 indices);
    /// the quad is oriented in the vertex shader.
    pub(super) fn upload_particles(
        &mut self,
        gpu: &Gpu,
        particles: &[Particle],
    ) -> Vec<ParticleGroup> {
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
}
