//! What a frame adds to the world: sprites, decals and laser beams, built
//! fresh from the scene each frame.

use std::collections::BTreeMap;

use glam::Vec3;
use wgpu::util::DeviceExt;

use super::gltf::{Prim, Vertex};
use super::models::upload_prim;
use super::{Bucket, DecalVertex, Gpu, GpuPrim, Renderer, SpriteMode};
use crate::world::lasers::Beam;

/// A batch of decals sharing a texture and a blend: its vertex and index
/// buffers, its index count.
pub(super) struct DecalBatch {
    pub(super) vbuf: wgpu::Buffer,
    pub(super) ibuf: wgpu::Buffer,
    pub(super) count: u32,
    pub(super) texture: usize,
    pub(super) additive: bool,
}

/// How wide a drawn laser beam is.
const BEAM_WIDTH: f32 = 0.25;

impl Renderer {
    /// This frame's particle sprites as additive textured quads, one mesh
    /// per texture.
    pub(super) fn sprite_prims(&mut self, gpu: &Gpu, right: Vec3, up: Vec3) -> Vec<GpuPrim> {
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
    pub(super) fn decal_batches(&mut self, gpu: &Gpu) -> Vec<DecalBatch> {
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
    pub(super) fn beam_prim(
        &self,
        device: &wgpu::Device,
        right: Vec3,
        up: Vec3,
    ) -> Option<GpuPrim> {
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
