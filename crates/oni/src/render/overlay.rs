//! The overlay pass: the HUD, text and the letterbox, drawn over the frame
//! in screen space.

use std::ops::Range;
use std::path::Path;

use wgpu::util::DeviceExt;

use super::textures::load_texture;
use super::{Gpu, OverlayVertex, Renderer, MOVIE_TEXTURE};

impl Renderer {
    /// Draws this frame's overlay over the target, in order.
    pub(super) fn overlay_pass(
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
}
