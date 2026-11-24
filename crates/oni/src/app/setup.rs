//! Starting the game: the window and its surface, the settings a level is
//! played with, and the start the command line asks for — mission play,
//! free play (a training dummy or a sparring opponent) or the static
//! viewer — then the camera, and the main menu or the ending movie.

use std::path::Path;
use std::sync::Arc;

use glam::Vec3;
use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use super::display::Display;
use super::movie::Movie;
use super::opening::Opening;
use super::play::{
    exec_file, mission_level, open_audio, LevelScripts, LevelStart, PlayHost, PlayWorld, Settings,
};
use super::{display, front, game, opening, settings, App};
use crate::mission::Mission;
use crate::render::camera::Camera;
use crate::render::gltf::Scene;
use crate::render::{Gpu, Renderer};
use crate::world::World;
use crate::CharView;

/// The window's surface, configured: sRGB if it can, as big as the window,
/// in step with the display.
pub(super) fn open_surface(
    gpu: &Gpu,
    window: &Arc<Window>,
) -> (wgpu::Surface<'static>, wgpu::SurfaceConfiguration) {
    let surface = gpu
        .instance
        .create_surface(window.clone())
        .expect("surface");
    let caps = surface.get_capabilities(&gpu.adapter);
    let format = caps
        .formats
        .iter()
        .copied()
        .find(|f| f.is_srgb())
        .unwrap_or(caps.formats[0]);
    let sz = window.inner_size();
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: sz.width.max(1),
        height: sz.height.max(1),
        present_mode: wgpu::PresentMode::AutoVsync,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
    };
    surface.configure(&gpu.device, &config);
    (surface, config)
}

impl App {
    /// The window as kept, as the command line has it (#97).
    pub(super) fn open_window(&self, event_loop: &ActiveEventLoop) -> (Display, Arc<Window>) {
        let mut display = settings::Settings::load().display();
        self.setup.display.apply(&mut display);
        let window = Arc::new(
            event_loop
                .create_window(display::attributes(
                    &display,
                    display::first_monitor(event_loop),
                ))
                .expect("window"),
        );
        (display, window)
    }

    /// What a level is played with: the command line's choices, but the
    /// player's own difficulty and subtitles when the game starts at the
    /// menu (or the launcher).
    pub(super) fn level_settings(&self, user: &settings::Settings) -> Settings {
        let at_menu = self.setup.front_end.is_some() || self.setup.launcher;
        Settings {
            player: self.setup.cast.player.clone(),
            difficulty: if at_menu {
                user.difficulty.clone()
            } else {
                self.setup.cast.difficulty.clone()
            },
            faithful: self.setup.faithful,
            subtitles: self.setup.subtitles || (at_menu && user.subtitles),
            sound_law: self.setup.sound_law,
            volume: user.overall_volume,
        }
    }

    /// Mission play: the level as the game plays it (its scripts, its flow
    /// from level to level), from the save point asked for. Its renderer,
    /// its play world, and the main menu over it (Esc); none if it won't
    /// load.
    pub(super) fn mission_play(
        &mut self,
        gpu: &Gpu,
        format: wgpu::TextureFormat,
        scene: &Scene,
        settings: &Settings,
        user: &settings::Settings,
    ) -> Option<(Renderer, PlayWorld, front::Front)> {
        let level_dir = self.setup.cast.level_dir.clone();
        let level = level_dir
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .unwrap_or(1);
        let oni_root = level_dir
            .parent()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_default();
        // (Started at a save point: its continue, if one was kept.)
        let saved = (self.setup.save_point > 0)
            .then(|| game::load_continue(level, self.setup.save_point))
            .flatten();
        if self.setup.save_point > 0 && saved.is_none() {
            eprintln!(
                "game: no continue kept for save point {} (the level's start)",
                self.setup.save_point
            );
        }
        // (The game's mode kept with it, for its continues.)
        game::set_game_faithful(settings.faithful);
        let start = LevelStart {
            level,
            save_point: self.setup.save_point,
            saved,
        };
        match mission_level(
            gpu,
            format,
            &oni_root,
            start,
            Some(scene.clone()),
            settings,
            &mut |_| {},
        ) {
            Ok((r, mut pw)) => {
                if let (Some(path), Some(s)) = (&self.setup.exec, pw.mission.as_mut()) {
                    exec_file(&mut s.mission, path);
                }
                let front = front::Front::new(oni_root.clone(), user.clone(), false);
                Some((r, pw, front))
            }
            Err(e) => {
                eprintln!("mission: {e}");
                None
            }
        }
    }

    /// Free play: the player where the command line put the character, and
    /// a training dummy (or a sparring opponent) 14 units ahead facing back
    /// — or, if mission play was asked for but wouldn't start, the level's
    /// scripts on this world. The character is used up either way.
    pub(super) fn free_play(
        &mut self,
        gpu: &Gpu,
        renderer: &mut Renderer,
        scene: &Scene,
        charview: &mut Option<CharView>,
        settings: &Settings,
    ) -> Option<PlayWorld> {
        let kinds = self.setup.classes.as_mut().map(|classes| {
            let mut kind =
                |name: &str| classes.char_class(name, |ch| renderer.add_character(gpu, ch));
            let player = kind(&self.setup.cast.player);
            let opponent = match &self.setup.cast.opponent {
                Some(o) => kind(o),
                None => player.clone(),
            };
            (player, opponent)
        });
        let (cv, kind, opponent_kind) = match (charview.take(), kinds) {
            (Some(cv), Some((Ok(kind), Ok(opponent_kind)))) => (cv, kind, opponent_kind),
            (_, Some((Err(e), _) | (_, Err(e)))) => {
                eprintln!("play: {e}");
                return None;
            }
            _ => return None,
        };
        let spawn_pos = cv.placement.transform_point3(Vec3::ZERO);
        // (The kinds came from the classes.)
        let classes = self.setup.classes.as_mut().expect("classes");
        // Player faces +Z (yaw 0).
        let mut world = opening::open_world(
            gpu,
            renderer,
            scene,
            classes,
            Opening {
                level_dir: &self.setup.cast.level_dir,
                faithful: self.setup.faithful,
                difficulty: &self.setup.cast.difficulty,
                player: &kind,
                at: spawn_pos,
            },
            &mut |_| {},
        );
        let mut mission = None;
        world.hud.subtitles_on = self.setup.subtitles;
        if self.setup.mission {
            mission = self.free_play_mission(&mut world, renderer, gpu);
        } else {
            let dummy_pos = spawn_pos + Vec3::new(0.0, 0.0, 14.0);
            let opponent = world.spawn(
                &opponent_kind,
                dummy_pos,
                std::f32::consts::PI,
                !self.setup.spar,
            );
            if self.setup.spar && !world.fight(opponent, 0) {
                eprintln!("--spar: {} has no melee AI", opponent_kind.name);
            }
        }
        let audio = open_audio(&mut world, self.setup.sound_law, settings.volume);
        Some(PlayWorld {
            world,
            mouse_dx: 0.0,
            mouse_dy: 0.0,
            accum: 0.0,
            audio_accum: 0.0,
            mission,
            _audio: audio,
            flow: None,
        })
    }

    /// The fallback when mission play wouldn't start: the level's own
    /// scripts begun on the free-play world (from the save point), taking
    /// the classes with them.
    fn free_play_mission(
        &mut self,
        world: &mut World,
        renderer: &mut Renderer,
        gpu: &Gpu,
    ) -> Option<LevelScripts> {
        match (
            Mission::load(&self.setup.cast.level_dir),
            self.setup.classes.take(),
        ) {
            (Ok(mut m), Some(mut classes)) => {
                m.state.vars.insert(
                    "save_point".into(),
                    mlua::Value::Integer(self.setup.save_point),
                );
                let mut host = PlayHost {
                    world,
                    classes: &mut classes,
                    renderer,
                    gpu,
                };
                m.begin(&mut host);
                Some(LevelScripts {
                    mission: m,
                    classes,
                })
            }
            (Err(e), classes) => {
                eprintln!("mission: {e}");
                self.setup.classes = classes;
                None
            }
            (_, None) => {
                eprintln!("mission: no character classes");
                None
            }
        }
    }

    /// The camera: framing the character (the static viewer's), else the
    /// level; then where the command line put it.
    pub(super) fn start_camera(
        &self,
        scene: &Scene,
        charview: Option<&CharView>,
        aspect: f32,
    ) -> Camera {
        let mut cam = match charview {
            Some(cv) => crate::frame_character(cv, aspect, 0.0),
            None => crate::default_camera(scene, aspect),
        };
        match (self.eye, self.target) {
            (Some(e), Some(t)) => cam.look_at(e, t),
            (Some(e), None) => cam.look_at(e, scene.center()),
            _ => {}
        }
        cam
    }

    /// No level given: the main menu (after the ending movie, asked to).
    pub(super) fn start_front(&mut self) {
        let Some(st) = self
            .state
            .as_mut()
            .filter(|_| self.setup.front_end.is_some())
        else {
            return;
        };
        let outro = self
            .setup
            .front_end
            .as_ref()
            .filter(|_| self.setup.outro)
            .map(|r| r.join("movies/outro.bik"));
        match outro.map(|p| Movie::open(&p)) {
            Some(Ok(movie)) => st.start_movie(movie, true),
            Some(Err(e)) => {
                eprintln!("movie: {e}");
                st.open_menu();
            }
            None => st.open_menu(),
        }
    }
}
