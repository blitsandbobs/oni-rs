//! The frame: the world pass (the sky, then each blend bucket in turn —
//! the level, see-through walls and objects, beams, sprites, characters,
//! faded bodies, magic, decals — then the particles), the lens flares, the
//! overlay and the gamma ramp.

use glam::{Mat4, Vec3};

use super::{
    gamma, push_block, shade_extra, BillboardPush, Bucket, CharDraw, DecalBatch, GpuPrim,
    MagicDraw, MagicKind, Renderer, Uniforms,
};
use crate::render::Gpu;

/// What this frame draws besides the level and the characters (built
/// fresh each frame): the laser beams, the sprites, the decals, and the
/// magic effects with their textures.
struct Extras {
    beams: Option<GpuPrim>,
    sprites: Vec<GpuPrim>,
    decals: Vec<DecalBatch>,
    magic: Vec<Magic>,
}

/// A magic effect to draw, and its texture's index.
struct Magic {
    draw: MagicDraw,
    texture: usize,
}

/// How a part draws: placed by `model`, with the push constants' vec4
/// `extra`, in texture `texture` (an index into the table; the default
/// texture if none).
#[derive(Clone, Copy)]
struct Placing {
    model: Mat4,
    extra: [f32; 4],
    texture: usize,
}

/// Where the frame is seen from: the view-projection matrix, and the
/// camera's right and up (sprites and particles face it).
#[derive(Clone, Copy)]
pub struct Viewpoint {
    pub view_proj: Mat4,
    pub right: Vec3,
    pub up: Vec3,
}

/// A part's world matrix: its bone's in the pose (none: as modelled).
fn bone_model(d: &CharDraw, p: &GpuPrim) -> Mat4 {
    p.bone
        .and_then(|i| d.bones.get(i).copied())
        .unwrap_or(Mat4::IDENTITY)
}

impl Renderer {
    /// Renders the scene into `target` (`w`×`h`) from `cam`. `characters`
    /// lists the character instances to draw this frame, each naming an uploaded
    /// model and its posed bone world-matrices (empty for an environment-only
    /// view).
    pub fn render(
        &mut self,
        gpu: &Gpu,
        target: &wgpu::TextureView,
        w: u32,
        h: u32,
        characters: &[CharDraw],
        cam: Viewpoint,
    ) {
        self.ensure_depth(&gpu.device, w, h);
        // (Gamma set: the frame drawn into a texture, then through the ramp.)
        let power = gamma::power(self.gamma);
        let ramp = (power - 1.0).abs() > 1e-3;
        let screen = target;
        let frame = ramp.then(|| self.gamma_pass.frame(&gpu.device, w, h));
        let target = frame.as_ref().unwrap_or(screen);
        let extras = self.extras(gpu, cam);
        self.jello_buffers(gpu);
        self.write_uniforms(gpu, cam.view_proj);
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        self.world_pass(&mut encoder, target, characters, &extras, cam);
        if self.flares_behind_characters {
            self.flare_pass(&mut encoder, target, characters, &extras.sprites);
        }
        self.overlay_pass(gpu, &mut encoder, target);
        if ramp {
            self.gamma_pass.apply(&mut encoder, screen, power);
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// The lens flares when characters hide them (`flares_behind_characters`):
    /// the solid bodies' depth laid down on its own (the colour kept), then
    /// the flares added where no body is in front of them.
    fn flare_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        characters: &[CharDraw],
        sprites: &[GpuPrim],
    ) {
        let Some(depth) = self.char_depth.as_ref() else {
            return;
        };
        let flares = self
            .prims
            .iter()
            .chain(sprites)
            .filter(|p| p.bucket == Bucket::Flare);
        if flares.clone().next().is_none() {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("flares behind characters"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_bind_group(0, &self.uniform_bg, &[]);
        // (Unshaded: the push constants' vec4 off.)
        let unshaded = |p: &GpuPrim, model: Mat4| Placing {
            model,
            extra: [0.0; 4],
            texture: self.shown(p.texture),
        };
        pass.set_pipeline(&self.pipes.char_depth);
        for d in characters
            .iter()
            .filter(|d| !d.see_through && d.alpha >= 1.0)
        {
            let Some(cm) = self.char_models.get(d.model) else {
                continue;
            };
            for p in cm.prims.iter().filter(|p| p.bucket == Bucket::Opaque) {
                self.draw(&mut pass, p, unshaded(p, bone_model(d, p)));
            }
        }
        pass.set_pipeline(&self.pipes.flare_depth);
        for p in flares {
            self.draw(&mut pass, p, unshaded(p, Mat4::IDENTITY));
        }
    }

    fn extras(&mut self, gpu: &Gpu, cam: Viewpoint) -> Extras {
        let beams = self.beam_prim(&gpu.device, cam.right, cam.up);
        let sprites = self.sprite_prims(gpu, cam.right, cam.up);
        let decals = self.decal_batches(gpu);
        // The magic effects, their textures loaded.
        let magic = std::mem::take(&mut self.scene.magic)
            .into_iter()
            .map(|draw| {
                let texture = self.texture_index(gpu, &draw.texture);
                Magic { draw, texture }
            })
            .collect();
        Extras {
            beams,
            sprites,
            decals,
            magic,
        }
    }

    fn write_uniforms(&self, gpu: &Gpu, view_proj: Mat4) {
        let fog = &self.scene.fog;
        gpu.queue.write_buffer(
            &self.uniform_buf,
            0,
            bytemuck::bytes_of(&Uniforms {
                view_proj: view_proj.to_cols_array_2d(),
                fog_color: [fog.color[0], fog.color[1], fog.color[2], 1.0],
                fog: [fog.start, fog.end, 0.0, 0.0],
            }),
        );
    }

    fn world_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        characters: &[CharDraw],
        extras: &Extras,
        cam: Viewpoint,
    ) {
        let depth_view = &self.depth.as_ref().unwrap().view;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("level"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.04,
                        g: 0.05,
                        b: 0.07,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_bind_group(0, &self.uniform_bg, &[]);
        self.draw_sky(&mut pass);
        // Opaque (depth write), then alpha, then additive glow on top, then
        // the flares. Within each bucket: the baked world-space scene prims,
        // then every character instance's parts posed by that instance's
        // bones.
        for bucket in [
            Bucket::Opaque,
            Bucket::Alpha,
            Bucket::Additive,
            Bucket::Flare,
        ] {
            // (The option: the flares in a pass of their own, after.)
            if bucket == Bucket::Flare && self.flares_behind_characters {
                continue;
            }
            self.draw_bucket(&mut pass, bucket, characters, extras);
        }
        self.draw_particles(&mut pass, cam);
    }

    /// The pipelines a bucket draws with: as usual, and for one-sided
    /// level quads (backs culled).
    fn bucket_pipelines(&self, bucket: Bucket) -> (&wgpu::RenderPipeline, &wgpu::RenderPipeline) {
        let p = &self.pipes;
        match bucket {
            Bucket::Opaque => (&p.opaque, &p.opaque_cull),
            Bucket::Alpha => (&p.blend, &p.blend_cull),
            Bucket::Additive => (&p.additive, &p.additive_cull),
            Bucket::Flare => (&p.flare, &p.flare),
        }
    }

    /// One bucket's draws. (It starts on its pipeline: what follows the
    /// level's prims — beams, sprites, characters, objects — draws with it,
    /// unculled; each draw on another pipeline goes back to it after.)
    fn draw_bucket(
        &self,
        pass: &mut wgpu::RenderPass,
        bucket: Bucket,
        characters: &[CharDraw],
        extras: &Extras,
    ) {
        let (pipeline, _) = self.bucket_pipelines(bucket);
        pass.set_pipeline(pipeline);
        self.draw_level(pass, bucket);
        if bucket == Bucket::Alpha && !self.jello_cache.split.is_empty() {
            self.draw_jello_walls(pass);
            pass.set_pipeline(pipeline);
        }
        if bucket == Bucket::Alpha && !self.scene.jello_doors.is_empty() {
            self.draw_jello_objects(pass);
            pass.set_pipeline(pipeline);
        }
        if bucket == Bucket::Alpha && characters.iter().any(|d| d.see_through) {
            self.draw_see_through_characters(pass, characters);
            pass.set_pipeline(pipeline);
        }
        if let Some(b) = extras.beams.as_ref().filter(|b| b.bucket == bucket) {
            self.draw(pass, b, self.level_placing(b, Mat4::IDENTITY));
        }
        for p in extras.sprites.iter().filter(|p| p.bucket == bucket) {
            self.draw(pass, p, self.level_placing(p, Mat4::IDENTITY));
        }
        self.draw_characters(pass, bucket, characters);
        if bucket == Bucket::Alpha && characters.iter().any(|d| d.alpha < 1.0 && d.alpha > 0.0) {
            self.draw_faded(pass, characters);
            pass.set_pipeline(pipeline);
        }
        if bucket == Bucket::Additive && !extras.magic.is_empty() {
            self.draw_magic(pass, &extras.magic);
            pass.set_pipeline(pipeline);
        }
        if bucket == Bucket::Opaque {
            self.draw_decals(pass, &extras.decals);
        }
    }

    /// Draws `p` whole.
    fn draw(&self, pass: &mut wgpu::RenderPass, p: &GpuPrim, at: Placing) {
        self.draw_indices(pass, p, &p.ibuf, p.count, at);
    }

    /// Draws `count` of `p`'s triangle corners, as `indices` lists them.
    fn draw_indices(
        &self,
        pass: &mut wgpu::RenderPass,
        p: &GpuPrim,
        indices: &wgpu::Buffer,
        count: u32,
        at: Placing,
    ) {
        pass.set_push_constants(
            wgpu::ShaderStages::VERTEX,
            0,
            bytemuck::cast_slice(&push_block(at.model, at.extra)),
        );
        let bg = self.tex_bgs.get(at.texture).unwrap_or(&self.default_tex);
        pass.set_bind_group(1, bg, &[]);
        pass.set_vertex_buffer(0, p.vbuf.slice(..));
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..count, 0, 0..1);
    }

    /// A level part's (or beam's, or sprite's) placing: its texture's frame
    /// now, shaded by its script reference (or, a door's quads, flat in the
    /// door's shade).
    fn level_placing(&self, p: &GpuPrim, model: Mat4) -> Placing {
        let shade = p
            .env_ref
            .and_then(|r| self.scene.env_shades.get(&r))
            .or_else(|| p.door.and_then(|(d, _)| self.scene.door_shades.get(&d)))
            .copied();
        Placing {
            model,
            extra: shade_extra(shade),
            texture: self.shown(p.texture),
        }
    }

    /// A character part's placing: its texture's frame now, lit flat in
    /// `shade` (if any).
    fn part_placing(&self, p: &GpuPrim, model: Mat4, shade: Option<[f32; 3]>) -> Placing {
        Placing {
            model,
            extra: shade_extra(shade),
            texture: self.shown(p.texture),
        }
    }

    /// Where a level part is: a door leaf where it has moved to, else as
    /// baked.
    fn door_model(&self, p: &GpuPrim) -> Mat4 {
        p.door
            .and_then(|d| self.scene.door_motion.get(&d))
            .copied()
            .unwrap_or(Mat4::IDENTITY)
    }

    /// Not hidden by its script reference, nor glass broken.
    fn visible(&self, p: &GpuPrim) -> bool {
        p.env_ref
            .is_none_or(|r| !self.scene.hidden_refs.contains(&r))
            && p.glass
                .is_none_or(|g| !self.scene.broken_glass.contains(&g))
    }

    /// A door in the camera's way: its solid and see-through parts drawn
    /// see-through (what glows on it glows on).
    fn door_seen_through(&self, p: &GpuPrim) -> bool {
        matches!(p.bucket, Bucket::Opaque | Bucket::Alpha)
            && p.door.is_some_and(|d| self.scene.jello_doors.contains(&d))
    }

    /// The sky first, round the eye (`ONrSky_Draw`).
    fn draw_sky(&self, pass: &mut wgpu::RenderPass) {
        if self.sky.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipes.sky);
        let model = Mat4::from_translation(self.scene.eye);
        for face in &self.sky {
            let at = Placing {
                model,
                extra: [0.0; 4],
                texture: face.texture,
            };
            self.draw(pass, &face.prim, at);
        }
    }

    /// The level's prims in this bucket (a partly see-through one: its
    /// solid rest only, here).
    fn draw_level(&self, pass: &mut wgpu::RenderPass, bucket: Bucket) {
        let (pipeline, cull_pipeline) = self.bucket_pipelines(bucket);
        let mut culling = false;
        for (k, p) in
            self.prims.iter().enumerate().filter(|(_, p)| {
                p.bucket == bucket && self.visible(p) && !self.door_seen_through(p)
            })
        {
            if culling != p.cull {
                pass.set_pipeline(if p.cull { cull_pipeline } else { pipeline });
                culling = p.cull;
            }
            let at = self.level_placing(p, self.door_model(p));
            match self.jello_cache.split.get(&k) {
                Some(split) => self.draw_indices(pass, p, &split.solid.buf, split.solid.count, at),
                None => self.draw(pass, p, at),
            }
        }
        if culling {
            pass.set_pipeline(pipeline);
        }
    }

    /// The see-through walls' see-through parts. (Both sides: the original
    /// counts a jello quad two-sided, `AKcGQ_Flag_2Sided`, so from behind it
    /// is still faintly there. A door's leaf where it stands: a closed
    /// door's quads go see-through as any wall's.)
    fn draw_jello_walls(&self, pass: &mut wgpu::RenderPass) {
        for (&k, split) in &self.jello_cache.split {
            let p = &self.prims[k];
            if split.seen.count == 0 || !self.visible(p) {
                continue;
            }
            pass.set_pipeline(&self.pipes.jello);
            let at = self.level_placing(p, self.door_model(p));
            self.draw_indices(pass, p, &split.seen.buf, split.seen.count, at);
        }
    }

    /// The objects in the camera's way, faint (`OBrDraw`'s jello alpha, 31
    /// of 255): all their parts.
    fn draw_jello_objects(&self, pass: &mut wgpu::RenderPass) {
        pass.set_pipeline(&self.pipes.object_jello);
        for p in self
            .prims
            .iter()
            .filter(|p| self.door_seen_through(p) && self.visible(p))
        {
            self.draw(pass, p, self.level_placing(p, self.door_model(p)));
        }
    }

    /// Characters (objects drawn as characters) in the camera's way, faint
    /// as the objects are: all their parts.
    fn draw_see_through_characters(&self, pass: &mut wgpu::RenderPass, characters: &[CharDraw]) {
        pass.set_pipeline(&self.pipes.object_jello);
        for d in characters.iter().filter(|d| d.see_through) {
            let Some(cm) = self.char_models.get(d.model) else {
                continue;
            };
            for p in &cm.prims {
                self.draw(pass, p, self.part_placing(p, bone_model(d, p), d.shade));
            }
        }
    }

    /// The characters drawn as usual: their parts in this bucket.
    fn draw_characters(
        &self,
        pass: &mut wgpu::RenderPass,
        bucket: Bucket,
        characters: &[CharDraw],
    ) {
        for d in characters
            .iter()
            .filter(|d| !d.see_through && d.alpha >= 1.0)
        {
            let Some(cm) = self.char_models.get(d.model) else {
                continue;
            };
            for p in cm.prims.iter().filter(|p| p.bucket == bucket) {
                self.draw(pass, p, self.part_placing(p, bone_model(d, p), d.shade));
            }
        }
    }

    /// Bodies fading (invisibility): every part blended at the body's
    /// alpha, depth unwritten (`ONrCharacter_Draw`).
    fn draw_faded(&self, pass: &mut wgpu::RenderPass, characters: &[CharDraw]) {
        pass.set_pipeline(&self.pipes.faded);
        for d in characters
            .iter()
            .filter(|d| !d.see_through && d.alpha < 1.0 && d.alpha > 0.0)
        {
            let Some(cm) = self.char_models.get(d.model) else {
                continue;
            };
            for p in &cm.prims {
                let at = Placing {
                    model: bone_model(d, p),
                    extra: [d.alpha, 0.0, 0.0, 0.0],
                    texture: self.shown(p.texture),
                };
                self.draw(pass, p, at);
            }
        }
    }

    /// The magic effects over the bodies, added on (`TRrBody_DrawMagic`):
    /// each part at its own alpha.
    fn draw_magic(&self, pass: &mut wgpu::RenderPass, magic: &[Magic]) {
        pass.set_pipeline(&self.pipes.magic);
        for Magic { draw: m, texture } in magic {
            let Some(cm) = self.char_models.get(m.model) else {
                continue;
            };
            let kind = match m.kind {
                MagicKind::Shield => 0.0,
                MagicKind::Daodan => 1.0,
                MagicKind::Invis => 2.0,
            };
            for p in &cm.prims {
                let Some(bone) = p.bone else { continue };
                let alpha = m.alpha.get(bone).copied().unwrap_or(0.0);
                if alpha <= 0.0 {
                    continue;
                }
                let at = Placing {
                    model: m.bones.get(bone).copied().unwrap_or(Mat4::IDENTITY),
                    extra: [alpha, m.time as f32, kind, 0.0],
                    texture: *texture,
                };
                self.draw(pass, p, at);
            }
        }
    }

    /// The decals: after the solid scene, before what is seen through or
    /// glows (in order: the level's, then the rest, oldest first).
    fn draw_decals(&self, pass: &mut wgpu::RenderPass, decals: &[DecalBatch]) {
        for d in decals {
            pass.set_pipeline(if d.additive {
                &self.pipes.decal_additive
            } else {
                &self.pipes.decal
            });
            let bg = self.tex_bgs.get(d.texture).unwrap_or(&self.default_tex);
            pass.set_bind_group(1, bg, &[]);
            pass.set_vertex_buffer(0, d.vbuf.slice(..));
            pass.set_index_buffer(d.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..d.count, 0, 0..1);
        }
    }

    /// Billboard particles last: additive glow on top of everything,
    /// oriented to the camera via the push-constant right/up basis.
    fn draw_particles(&self, pass: &mut wgpu::RenderPass, cam: Viewpoint) {
        if self.particles.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pipes.particle);
        let push = BillboardPush {
            right: cam.right.to_array(),
            _pad0: 0.0,
            up: cam.up.to_array(),
            _pad1: 0.0,
        };
        pass.set_push_constants(wgpu::ShaderStages::VERTEX, 0, bytemuck::bytes_of(&push));
        for g in &self.particles {
            let bg = self.tex_bgs.get(g.texture).unwrap_or(&self.default_tex);
            pass.set_bind_group(1, bg, &[]);
            pass.set_vertex_buffer(0, g.vbuf.slice(..));
            pass.set_index_buffer(g.ibuf.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..g.count, 0, 0..1);
        }
    }
}
