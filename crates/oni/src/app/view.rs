//! The frame: the world (or the static viewer's character), then the
//! movie, the launcher, the main menu and the pointer over it.

use std::path::PathBuf;

use glam::Mat4;

use super::State;
use crate::render::frame;
use crate::render::frame::{quad, WorldFrame};
use crate::render::Viewpoint;
use crate::render::{CharDraw, OverlayDraw};

impl State {
    /// One frame: the world (with the HUD, a splash over it), else the
    /// static viewer's character; the movie, the launcher or the main menu
    /// over everything; the pointer.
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
        let world_frame = self.world_overlay();
        if world_frame.is_none() {
            self.renderer.scene.magic.clear();
        }
        self.renderer.gamma = self.gamma;
        self.movie_overlay();
        self.launcher_overlay();
        // The main menu over everything (black behind it).
        if let Some(o) = self.menu_overlay() {
            let (w, h) = self.ui_screen();
            self.renderer.overlay = o;
            self.renderer.overlay_size = [w, h];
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

    /// In play: the HUD (in the window's logical pixels: its size on a 640
    /// × 480 screen of the time on a high-density display), a splash screen
    /// over everything (black, its picture in the middle, the fade's black
    /// over it), and the world's frame. None outside play.
    fn world_overlay(&mut self) -> Option<WorldFrame> {
        let (w, h) = self.ui_screen();
        let pw = self.play.as_mut()?;
        self.renderer.overlay = frame::world_overlay(&mut pw.world, w, h);
        self.renderer.overlay_size = [w, h];
        pw.world.skip_drawn();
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
        Some(WorldFrame::build(
            &pw.world,
            &mut self.renderer,
            &self.gpu,
            self.cam.eye,
            true,
        ))
    }

    /// The movie over everything: its picture this frame, on black, as big
    /// as fits, centred (`BKcScale_Fill_Window`).
    fn movie_overlay(&mut self) {
        let (w, h) = self.ui_screen();
        let Some(m) = self.movie.as_mut() else { return };
        let (mw, mh) = m.movie.size();
        if let Some(rgba) = m.movie.take_picture() {
            self.renderer.movie_frame(&self.gpu, mw, mh, rgba);
        }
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

    /// The launcher, with no game yet.
    fn launcher_overlay(&mut self) {
        let ui = self.ui_scale();
        let (w, h) = self.ui_screen();
        if let Some(l) = self.launcher.as_mut() {
            self.renderer.overlay = l.draw(&mut self.renderer, &self.gpu, w, h, ui);
            self.renderer.overlay_size = [w, h];
        }
    }
}
