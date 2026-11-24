//! The frame: the world (or the static viewer's character), then the
//! movie, the launcher, the main menu and the pointer over it.

use std::path::PathBuf;

use glam::Mat4;

use super::{display, State};
use crate::render::frame;
use crate::render::frame::{quad, WorldFrame};
use crate::render::Viewpoint;
use crate::render::{CharDraw, OverlayDraw};

impl State {
    pub(super) fn render(&mut self) {
        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(_) => {
                self.surface.configure(&self.gpu.device, &self.config);
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        // The world's part (in play mode), shared with the scenario host.
        let mut world_frame = None;
        if let Some(pw) = &mut self.play {
            // The HUD, in the window's logical pixels (its size on a 640 × 480
            // screen of the time on a high-density display).
            let scale = display::ui_scale(
                self.display.ui_scale,
                self.config.height,
                self.window.scale_factor(),
            );
            let (w, h) = (
                self.config.width as f32 / scale,
                self.config.height as f32 / scale,
            );
            self.renderer.overlay = frame::world_overlay(&mut pw.world, w, h);
            self.renderer.overlay_size = [w, h];
            pw.world.skip_drawn();
            // A splash screen over everything: black, its picture in the
            // middle (640 × 480), the fade's black over it.
            if let Some(sp) = pw.flow.as_ref().and_then(|f| f.splash.as_ref()) {
                self.renderer.overlay.push(frame::black(w, h, 1.0));
                let (x, y) = ((w - 640.0) * 0.5, (h - 480.0) * 0.5);
                self.renderer.overlay.push(OverlayDraw {
                    texture: Some(sp.texture.clone()),
                    tris: quad([x, y, x + 640.0, y + 480.0]),
                    color: [1.0; 4],
                    additive: false,
                });
                self.renderer.overlay.push(frame::black(w, h, sp.blanket()));
            }
            world_frame = Some(WorldFrame::build(
                &pw.world,
                &mut self.renderer,
                &self.gpu,
                self.cam.eye,
                true,
            ));
        } else {
            self.renderer.scene.magic.clear();
        }
        self.renderer.gamma = self.gamma;
        // The movie over everything: on black, as big as fits, centred
        // (`BKcScale_Fill_Window`).
        if let Some(m) = self.movie.as_mut() {
            let (mw, mh) = m.movie.size();
            if let Some(rgba) = m.movie.take_picture() {
                self.renderer.movie_frame(&self.gpu, mw, mh, rgba);
            }
            let scale = display::ui_scale(
                self.display.ui_scale,
                self.config.height,
                self.window.scale_factor(),
            );
            let (w, h) = (
                self.config.width as f32 / scale,
                self.config.height as f32 / scale,
            );
            let s = (w / mw as f32).min(h / mh as f32);
            let (dw, dh) = (mw as f32 * s, mh as f32 * s);
            let (x, y) = ((w - dw) * 0.5, (h - dh) * 0.5);
            self.renderer.overlay = vec![
                OverlayDraw {
                    texture: None,
                    tris: quad([0.0, 0.0, w, h]),
                    color: [0.0, 0.0, 0.0, 1.0],
                    additive: false,
                },
                OverlayDraw {
                    texture: (m.movie.frame().is_some())
                        .then(|| PathBuf::from(crate::render::MOVIE_TEXTURE)),
                    tris: quad([x, y, x + dw, y + dh]),
                    color: [1.0; 4],
                    additive: false,
                },
            ];
            self.renderer.overlay_size = [w, h];
        }
        // The launcher, with no game yet.
        if let Some(l) = self.launcher.as_mut() {
            let ui = display::ui_scale(
                self.display.ui_scale,
                self.config.height,
                self.window.scale_factor(),
            );
            let (w, h) = (
                self.config.width as f32 / ui,
                self.config.height as f32 / ui,
            );
            self.renderer.overlay = l.draw(&mut self.renderer, &self.gpu, w, h, ui);
            self.renderer.overlay_size = [w, h];
        }
        // The main menu over everything (black behind it).
        if let Some(o) = self.menu_overlay() {
            let scale = self.ui_scale();
            self.renderer.overlay = o;
            self.renderer.overlay_size = [
                self.config.width as f32 / scale,
                self.config.height as f32 / scale,
            ];
        }
        // The pointer over the game's own screens: the original's arrow.
        self.sync_mouse();
        self.draw_arrow();
        // The static viewer: the single character, looping over elapsed time.
        let posed: Vec<Mat4> = match (&self.play, &self.charview) {
            (None, Some(cv)) => {
                let dur = cv.clip.as_ref().map(|c| c.duration).unwrap_or(1.0);
                let t = self.start.elapsed().as_secs_f32() % dur.max(0.001);
                cv.bones(t)
            }
            _ => Vec::new(),
        };
        let draws: Vec<CharDraw> = match (&self.play, &world_frame, self.char_model) {
            (Some(pw), Some(f), _) => f.draws(&pw.world),
            (None, _, Some(m)) if !posed.is_empty() => vec![CharDraw {
                model: m,
                bones: &posed,
                see_through: false,
                alpha: 1.0,
                shade: None,
            }],
            _ => Vec::new(),
        };
        let (cam_right, cam_up) = self.cam.billboard_basis();
        self.renderer.render(
            &self.gpu,
            &view,
            self.config.width,
            self.config.height,
            &draws,
            Viewpoint {
                view_proj: self.cam.view_proj(),
                right: cam_right,
                up: cam_up,
            },
        );
        frame.present();
    }
}
