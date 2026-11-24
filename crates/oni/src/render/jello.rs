//! The camera's jello: the level quads in its way drawn see-through. Each
//! prim the jello touches is split into its solid rest and its see-through
//! part.

use std::collections::{HashMap, HashSet};

use wgpu::util::DeviceExt;

use super::gltf::Scene;
use super::{Gpu, Renderer};
use crate::world::quads::Quads;

/// Some of a prim's triangles: their index buffer and its length.
pub(super) struct Indices {
    pub(super) buf: wgpu::Buffer,
    pub(super) count: u32,
}

/// A prim split for the jello: its solid rest and its see-through part.
pub(super) struct JelloSplit {
    pub(super) solid: Indices,
    pub(super) seen: Indices,
}

/// The jello last built: for which quads (sorted), and each prim's split
/// (by prim index).
#[derive(Default)]
pub(super) struct JelloCache {
    quads: Vec<u32>,
    pub(super) split: HashMap<usize, JelloSplit>,
}

/// A level prim's triangles (its index list) and the quad each came from.
pub(super) struct TriQuads {
    indices: Vec<u32>,
    quads: Vec<u32>,
}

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
    pub(super) fn jello_buffers(&mut self, gpu: &Gpu) {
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
}
