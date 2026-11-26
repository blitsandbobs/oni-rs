//! Play: the world driven at 60 Hz from the keys and mouse, the level's
//! scripts, the flow from level to level (splashes, the ending movie), and
//! building a level for mission play.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use glam::Vec3;
use oni_config::{Action, InputTuning};
use winit::keyboard::KeyCode;

use super::game::{next_level, splash_texture, After, Continue, Splash};
use super::movie::Movie;
use super::opening::Opening;
use super::{game, opening, State, MOUSE_SENS, TICK};
use crate::ai::melee::profile::Profile;
use crate::anim::collection::AnimCollection;
use crate::anim::input::key;
use crate::app::to_config_key;
use crate::audio::mixer::{Clip, Law, Mixer, Play, Side, Voice};
use crate::audio::{output, Audio};
use crate::mission;
use crate::mission::{Host, Mission};
use crate::render::gltf;
use crate::render::gltf::Scene;
use crate::render::{Gpu, Renderer};
use crate::world::classes::Classes;
use crate::world::doors;
use crate::world::{CharClass, World};

/// Play-mode controller: the [`World`](crate::world::World) (player = fighter 0,
/// plus any spawned dummies) driven at a fixed 60 Hz, with a third-person follow
/// camera. The per-tick driving now lives in [`Fighter`](crate::world::fighter::Fighter);
/// this holds the mouse/aim accumulators and the key press-edges.
pub(super) struct PlayWorld {
    pub(super) world: World,
    /// Mouse delta accumulated since the last tick (applied once per frame).
    pub(super) mouse_dx: f32,
    pub(super) mouse_dy: f32,
    pub(super) accum: f32,
    /// Real time banked for the sound alone (the game standing still).
    pub(super) audio_accum: f32,
    /// The level's own scripts (`--mission`), and the classes they spawn
    /// from.
    pub(super) mission: Option<LevelScripts>,
    /// The sound output (none without a device).
    pub(super) _audio: Option<output::Output>,
    /// Mission play's flow: which level, a splash up,
    /// a key pressed since the last frame.
    pub(super) flow: Option<Flow>,
}

impl PlayWorld {
    /// This frame's mouse motion onto the player (none while frozen): X
    /// turns the facing it wants (negated; at most ±π) — or, in look mode,
    /// its aim off the facing — and Y its aim's pitch (±π/2). (As the game
    /// ships, its "invert mouse" option on, the mouse moved down aims down;
    /// with a gun the mouse moves at the gun's aiming speed × ½.)
    fn steer(&mut self, tuning: InputTuning, controls: u32, frozen: bool) {
        let dx = std::mem::take(&mut self.mouse_dx);
        let dy = std::mem::take(&mut self.mouse_dy);
        let (dx, dy) = if frozen { (0.0, 0.0) } else { (dx, dy) };
        let dy = if tuning.invert_y { dy } else { -dy };
        let sens = MOUSE_SENS * tuning.mouse_sensitivity;
        let sens = sens * self.world.aiming_speed(0).map_or(1.0, |s| s * 0.5);
        let look = controls & key::LOOK != 0;
        if let Some(player) = self.world.player_mut() {
            let turn = (-dx * sens).clamp(-std::f32::consts::PI, std::f32::consts::PI);
            if look {
                player.aim.lr = (player.aim.lr + turn)
                    .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
            } else {
                player.facing.adjust_desired(turn);
            }
            player.aim.ud = (player.aim.ud + dy * sens)
                .clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2);
        }
    }
}

/// Where mission play is, and what it goes on to.
/// The level's own scripts, and the character classes they spawn from.
pub(super) struct LevelScripts {
    pub(super) mission: Mission,
    pub(super) classes: Classes,
}

pub(super) struct Flow {
    pub(super) oni_root: PathBuf,
    level: u16,
    pub(super) splash: Option<Splash>,
    pub(super) key: bool,
}

/// What a level is played with (the command line's choices).
#[derive(Clone)]
pub(super) struct Settings {
    pub(super) player: String,
    pub(super) difficulty: String,
    pub(super) faithful: bool,
    pub(super) subtitles: bool,
    pub(super) sound_law: Law,
    /// The overall volume (the options').
    pub(super) volume: f32,
}

/// Where a level starts: which level, its save point (0: its start), and
/// the save kept there for its scripts to restore.
pub(super) struct LevelStart {
    pub(super) level: u16,
    pub(super) save_point: i64,
    pub(super) saved: Option<Continue>,
}

/// Builds a level for mission play (`ONrLevel_Load`): its scene drawn, its
/// world set up, its scripts begun from the save point with the save kept
/// for them to restore. The scene can be given when it is already loaded.
pub(super) fn mission_level(
    gpu: &Gpu,
    format: wgpu::TextureFormat,
    oni_root: &Path,
    start: LevelStart,
    scene: Option<Scene>,
    set: &Settings,
    progress: &mut dyn FnMut(u32),
) -> Result<(Renderer, PlayWorld), String> {
    let LevelStart {
        level,
        save_point,
        saved,
    } = start;
    // (The level-load dialog's steps, `ONrLevel_Load`: the original's
    // percents at the matching points of this loading order.)
    progress(0);
    progress(10);
    let level_dir = oni_root.join(format!("levels/{level:02}"));
    let scene = match scene {
        Some(s) => s,
        None => {
            let path = level_dir.join("environment.glb");
            eprintln!("loading {}...", path.display());
            let mut s = gltf::load(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            doors::split_leaves(&mut s, &doors::load(&level_dir));
            s
        }
    };
    progress(20);
    let mut renderer = Renderer::new(gpu, &scene, &[], format);
    progress(28);
    let mut classes = Classes::open(oni_root, level).map_err(|e| format!("classes: {e}"))?;
    let kind = classes.char_class(&set.player, |ch| renderer.add_character(gpu, ch))?;
    // (A level begun: the place last played, the level unlocked.)
    game::level_begun(level);
    let mut world = opening::open_world(
        gpu,
        &mut renderer,
        &scene,
        &mut classes,
        Opening {
            level_dir: &level_dir,
            faithful: set.faithful,
            difficulty: &set.difficulty,
            player: &kind,
            at: Vec3::ZERO,
        },
        progress,
    );
    world.hud.subtitles_on = set.subtitles;
    world.progress.saved = saved;
    world.progress.persist_continues = true;
    // What the player has met in earlier runs (the pause screen's pages);
    // a level begun afresh flags its new moves.
    if let Some((items, weapons)) = game::load_unlocks() {
        world.hud.items_seen = items;
        world.hud.weapon_classes_seen = weapons;
    }
    if save_point == 0 {
        world.hud.level_started();
    }
    let mut m = Mission::load(&level_dir)?;
    m.state
        .vars
        .insert("save_point".into(), mlua::Value::Integer(save_point));
    {
        let mut host = PlayHost {
            world: &mut world,
            classes: &mut classes,
            renderer: &mut renderer,
            gpu,
        };
        m.begin(&mut host);
    }
    progress(85);
    let audio = open_audio(&mut world, set.sound_law, set.volume);
    progress(90);
    progress(100);
    Ok((
        renderer,
        PlayWorld {
            world,
            mouse_dx: 0.0,
            mouse_dy: 0.0,
            accum: 0.0,
            audio_accum: 0.0,
            mission: Some(LevelScripts {
                mission: m,
                classes,
            }),
            _audio: audio,
            flow: Some(Flow {
                oni_root: oni_root.to_path_buf(),
                level,
                splash: None,
                key: false,
            }),
        },
    ))
}

/// Runs script file `path` in the mission (its functions, in the level
/// scripts' Lua form) and starts its `start` function.
pub(super) fn exec_file(m: &mut Mission, path: &Path) {
    let run = std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|code| m.exec(&code));
    match run {
        Err(e) => eprintln!("--exec {}: {e}", path.display()),
        Ok(()) if !m.start("start", &[]) => {
            eprintln!("--exec {}: no `start` function", path.display())
        }
        Ok(()) => eprintln!("--exec {}: started", path.display()),
    }
}

/// The world's sound to the audio device (none: played silently).
pub(super) fn open_audio(world: &mut World, law: Law, volume: f32) -> Option<output::Output> {
    world.audio.mixer.lock().unwrap().law = law;
    world.audio.set_volume(volume);
    let audio = output::Output::open(world.audio.mixer.clone());
    world.audio.realtime = audio.is_some();
    if audio.is_none() {
        eprintln!("audio: no output device; playing silently");
    }
    audio
}

/// What the level's scripts reach in play mode.
pub(super) struct PlayHost<'a> {
    pub(super) world: &'a mut World,
    pub(super) classes: &'a mut Classes,
    pub(super) renderer: &'a mut Renderer,
    pub(super) gpu: &'a Gpu,
}

impl Host for PlayHost<'_> {
    fn world(&mut self) -> &mut World {
        self.world
    }
    fn char_class(&mut self, class: &str) -> Result<Rc<CharClass>, String> {
        let (renderer, gpu) = (&mut *self.renderer, self.gpu);
        self.classes
            .char_class(class, |ch| renderer.add_character(gpu, ch))
    }
    fn melee(&mut self, id: u16) -> Option<Rc<Profile>> {
        self.classes.melee_by_id(id)
    }
    fn clip(&mut self, name: &str) -> Option<Rc<AnimCollection>> {
        self.classes.clip(name)
    }
    fn classes(&self) -> Option<&Classes> {
        Some(self.classes)
    }
}

/// The ending movie playing: the player, its sound's own mixer and output,
/// whether a key or click asked it to stop, and where the game goes after
/// (the main menu, else closing).
pub(super) struct MoviePlay {
    pub(super) movie: Movie,
    pub(super) mixer: Arc<Mutex<Mixer>>,
    pub(super) output: Option<output::Output>,
    pub(super) volume: f32,
    pub(super) skip: bool,
    pub(super) to_menu: bool,
}

/// The win or fail splash's music (`ONrGameState_SplashScreen`): every
/// other sound stopped, `music` started silent and faded in over a second.
fn splash_music(audio: &mut Audio, splash: Option<&mut Splash>, music: &'static str) {
    let Some(splash) = splash else { return };
    audio.stop_all();
    if audio.script_start(music, 0.0) {
        audio.script_volume(music, 1.0, 1.0);
        splash.music = Some(music);
    }
}

/// The sound alone ticked on by real time (the game standing still: a
/// splash, the pause screen, a console's text).
fn audio_only(pw: &mut PlayWorld, dt: f32) {
    pw.audio_accum += dt;
    while pw.audio_accum >= TICK {
        pw.audio_accum -= TICK;
        pw.world.audio.tick(Some(&pw.world.quads));
    }
}

impl State {
    pub(super) fn update(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        if self.movie.is_some() {
            self.movie_tick(dt);
            return;
        }
        // The menus: their sound, and what they started.
        self.front_tick(dt);
        if self.play.is_none() && self.front.is_some() {
            return;
        }

        // Play mode: drive the character at a fixed 60 Hz.
        if self.play.is_some() {
            self.update_play(dt);
            return;
        }

        let fast =
            self.keys.contains(&KeyCode::ShiftLeft) || self.keys.contains(&KeyCode::ShiftRight);
        let speed = self.move_speed * dt * if fast { 4.0 } else { 1.0 };
        let fwd = self.cam.forward();
        let right = self.cam.right();
        let mut mv = Vec3::ZERO;
        if self.keys.contains(&KeyCode::KeyW) {
            mv += fwd;
        }
        if self.keys.contains(&KeyCode::KeyS) {
            mv -= fwd;
        }
        if self.keys.contains(&KeyCode::KeyD) {
            mv += right;
        }
        if self.keys.contains(&KeyCode::KeyA) {
            mv -= right;
        }
        if self.keys.contains(&KeyCode::KeyE) {
            mv += Vec3::Y;
        }
        if self.keys.contains(&KeyCode::KeyQ) {
            mv -= Vec3::Y;
        }
        if mv != Vec3::ZERO {
            self.cam.eye += mv.normalize() * speed;
        }
    }

    /// Play-mode character controller: W/S move, A/D strafe, mouse turn; the
    /// camera follows the player third-person. Stepped at a fixed 60 Hz, driving
    /// every fighter in the world (player from keys, dummies idle for now).
    fn update_play(&mut self, dt: f32) {
        let controls = self.controls();
        // A splash screen up: the game stands still until it is over, then
        // goes on as the splash says (its sound still running).
        if let Some(pw) = self
            .play
            .as_mut()
            .filter(|p| p.flow.as_ref().is_some_and(|f| f.splash.is_some()))
        {
            audio_only(pw, dt);
        }
        if let Some(after) = self.splash_tick(dt) {
            self.after_splash(after);
            return;
        }
        if self
            .play
            .as_ref()
            .and_then(|p| p.flow.as_ref())
            .is_some_and(|f| f.splash.is_some())
        {
            return;
        }
        let menu_up = self.front.as_ref().is_some_and(|f| f.menu.is_some());
        let tuning = self.tuning;
        let Some(pw) = self.play.as_mut() else {
            return;
        };
        // (A data console's text up, or the main menu: the game stands
        // still.)
        // (The bot turns a console text's pages.)
        if !menu_up {
            crate::bot::reads(&mut pw.world);
        }
        let frozen = pw.world.hud.modal() || menu_up;
        pw.steer(tuning, controls, frozen);
        self.run_ticks(dt, controls, frozen);
        // The game camera (`world/camera.rs`).
        let aspect = self.config.width as f32 / self.config.height as f32;
        if let Some(pw) = self.play.as_mut() {
            pw.world.camera.aspect = aspect;
            self.cam = pw.world.camera.render_camera(aspect);
        }
        self.flow_check();
    }

    /// The controls held: the keys and mouse buttons down, through the
    /// bindings (Oni defaults: WASD = forward/back + strafe, Caps Lock =
    /// walk), as the game's control bits.
    fn controls(&self) -> u32 {
        let held = |a: Action| {
            self.keys
                .iter()
                .filter_map(|&k| to_config_key(k))
                .any(|k| self.bindings.key_action(k) == Some(a))
                || self
                    .mouse_held
                    .iter()
                    .any(|&b| self.bindings.mouse_action(b) == Some(a))
        };
        let mut controls = 0u32;
        for (action, bit) in [
            (Action::Forward, key::FORWARD),
            (Action::Backward, key::BACKWARD),
            (Action::StepLeft, key::STEP_LEFT),
            (Action::StepRight, key::STEP_RIGHT),
            (Action::Walk, key::WALK),
            (Action::Crouch, key::CROUCH),
            (Action::Jump, key::JUMP),
            (Action::Punch, key::PUNCH),
            (Action::Kick, key::KICK),
            (Action::Fire1, key::FIRE1),
            (Action::Fire2, key::FIRE2),
            (Action::Fire3, key::FIRE3),
            (Action::Use, key::ACTION),
            (Action::Swap, key::SWAP),
            (Action::Reload, key::RELOAD),
            (Action::Drop, key::DROP),
            (Action::LookMode, key::LOOK),
            (Action::Hypo, key::HYPO),
        ] {
            if held(action) {
                controls |= bit;
            }
        }
        controls
    }

    /// The level's ticks this frame, each the mission's game tick (or the
    /// world's step): a cutscene being skipped 32, whatever the clock; else
    /// those passed on the clock (slow motion: at half the real one) — at
    /// most 6 a frame (`iComputeDeltaTicks`; a cutscene owes the rest to
    /// the next). None while frozen, the sound running on.
    fn run_ticks(&mut self, dt: f32, controls: u32, frozen: bool) {
        let Some(pw) = self.play.as_mut() else {
            return;
        };
        pw.accum += dt / pw.world.time_scale();
        let mut fast = if frozen { None } else { pw.world.skip_frame() };
        if frozen {
            // (The sound runs on: loops, fades, the volume.)
            pw.accum = 0.0;
            audio_only(pw, dt);
        }
        if fast.is_some() {
            pw.accum = 0.0;
        }
        let mut ticks = 0;
        if fast.is_none() && !frozen {
            let available = (pw.accum / TICK) as u32;
            pw.accum -= available as f32 * TICK;
            ticks = pw.world.frame_ticks(available);
        }
        loop {
            match fast.as_mut() {
                Some(0) => break,
                Some(n) => *n -= 1,
                None if ticks > 0 => ticks -= 1,
                None => break,
            }
            match pw.mission.as_mut() {
                Some(LevelScripts {
                    mission: m,
                    classes,
                }) => {
                    let mut host = PlayHost {
                        world: &mut pw.world,
                        classes,
                        renderer: &mut self.renderer,
                        gpu: &self.gpu,
                    };
                    mission::game_tick(&mut host, Some(m), controls);
                }
                None => {
                    pw.world.step(controls);
                    game::persist(std::mem::take(&mut pw.world.outbox.persist));
                }
            }
        }
    }

    /// After the level's ticks (`Oni.c`'s loop): a splash a script asked
    /// for; the level won (the win splash, then the next level — or the
    /// end) or lost (the fail splash, then the level again from its save
    /// point).
    fn flow_check(&mut self) {
        let Some(pw) = self.play.as_mut() else { return };
        let Some(flow) = pw.flow.as_mut() else { return };
        if let Some(name) = pw.world.progress.pending_splash.take() {
            if let Some(t) = splash_texture(&flow.oni_root, flow.level, &name) {
                flow.splash = Some(Splash::new(t, After::Resume));
            }
        }
        match pw.world.progress.victory.take() {
            Some(true) => {
                eprintln!("game: level {} won", flow.level);
                pw.world.progress.saved = None;
                let after = match next_level(&flow.oni_root, flow.level) {
                    Some(n) if flow.level != 19 => After::Next(n),
                    _ => After::End,
                };
                flow.splash = Some(Splash::new(
                    splash_texture(&flow.oni_root, flow.level, "win_splash_screen")
                        .unwrap_or_default(),
                    after,
                ));
                splash_music(&mut pw.world.audio, flow.splash.as_mut(), "main_menu_win");
            }
            Some(false) => {
                eprintln!("game: level {} lost", flow.level);
                flow.splash = Some(Splash::new(
                    splash_texture(&flow.oni_root, flow.level, "fail_splash_screen")
                        .unwrap_or_default(),
                    After::Restart,
                ));
                splash_music(
                    &mut pw.world.audio,
                    flow.splash.as_mut(),
                    "loss_screen_music",
                );
            }
            None => {}
        }
        flow.key = false;
    }

    /// Moves the splash on by real time — its music fading out with it,
    /// halted at its end; what follows once it is over.
    fn splash_tick(&mut self, dt: f32) -> Option<After> {
        let pw = self.play.as_mut()?;
        let flow = pw.flow.as_mut()?;
        let key = std::mem::take(&mut flow.key);
        let splash = flow.splash.as_mut()?;
        let was_out = splash.fading_out();
        let after = splash.tick(dt * 60.0, key);
        if let Some(music) = splash.music {
            if splash.fading_out() && !was_out {
                pw.world.audio.script_volume(music, 0.0, 1.0);
            }
            if after.is_some() {
                pw.world.audio.script_halt(music);
            }
        }
        let after = after?;
        flow.splash = None;
        // (A splash over a cutscene: its skip waits to settle again.)
        pw.world.cutscene.ticks = 0;
        Some(after)
    }

    /// The ending movie begins: its sound on a mixer of its own (the
    /// level's is gone), at the options' volume.
    pub(super) fn start_movie(&mut self, movie: Movie, to_menu: bool) {
        let mixer = Arc::new(Mutex::new(Mixer::new(44100.0)));
        let output = output::Output::open(mixer.clone());
        eprintln!("movie: the ending ({} frames)", movie.frame_count());
        self.movie = Some(MoviePlay {
            movie,
            mixer,
            output,
            volume: self.settings.volume,
            skip: false,
            to_menu,
        });
    }

    /// The movie, `dt` on: its picture to the frame due, its sound queued
    /// half a second at a time on the first stereo channel (played through
    /// by hand without an output device); at its end, or asked to stop,
    /// the game goes on as after the last level.
    fn movie_tick(&mut self, dt: f32) {
        let Some(m) = self.movie.as_mut() else { return };
        let done = match m.movie.advance(f64::from(dt)) {
            Ok(done) => done || m.skip,
            Err(e) => {
                eprintln!("movie: {e}");
                true
            }
        };
        if let Some((rate, channels)) = m.movie.audio_format() {
            let mut mixer = m.mixer.lock().unwrap();
            let room = mixer.voice(0).is_none_or(|v| v.next.is_none());
            if room {
                if let Some(samples) = m.movie.take_audio() {
                    let clip = Arc::new(Clip {
                        name: "outro".into(),
                        rate: rate as f32,
                        channels,
                        samples,
                    });
                    let play = Play {
                        clip,
                        pitch: 1.0,
                        volume: 1.0,
                        looping: false,
                        part: 0,
                    };
                    match mixer.voice_mut(0) {
                        Some(v) => v.next = Some(play),
                        None => mixer.start(0, Voice::new(play, m.volume, (Side::Centre, 1.0))),
                    }
                }
            }
            if m.output.is_none() {
                let frames = (f64::from(dt) * f64::from(mixer.rate)) as usize;
                mixer.mix(None, frames);
            }
        }
        if done {
            let to_menu = m.to_menu;
            eprintln!("movie: over");
            self.movie = None;
            if to_menu {
                self.open_menu();
            } else {
                self.quit = true;
            }
        }
    }

    /// The level again from its save point, or the next level from its
    /// start, or the end.
    fn after_splash(&mut self, after: After) {
        let Some(pw) = self.play.as_mut() else { return };
        let Some(flow) = pw.flow.as_ref() else { return };
        let (oni_root, level) = (flow.oni_root.clone(), flow.level);
        let (target, save_point, saved) = match after {
            After::Resume => return,
            After::End => {
                eprintln!("game: the end");
                // (Won: the cheat codes work from now on.)
                game::mark_won_game();
                let to_menu = self.front.as_ref().is_some_and(|f| f.started_here);
                // The ending movie, then on (`Oni.c`: after level 19's win).
                let outro = oni_root.join("movies/outro.bik");
                match Movie::open(&outro) {
                    Ok(movie) => {
                        self.play = None;
                        self.start_movie(movie, to_menu);
                        return;
                    }
                    Err(e) => eprintln!("movie: no ending movie ({e})"),
                }
                // (Begun at the menu: back to it.)
                if to_menu {
                    self.play = None;
                    self.open_menu();
                } else {
                    self.quit = true;
                }
                return;
            }
            After::Restart => {
                let saved = pw.world.progress.saved.take();
                (level, saved.as_ref().map_or(0, |c| c.save_point), saved)
            }
            After::Next(n) => (n, 0, None),
        };
        // (The old level's sound stops with its world.)
        self.play = None;
        match self.load_level(&oni_root, target, save_point, saved) {
            Ok(()) => eprintln!("game: level {target}, save point {save_point}"),
            Err(e) => {
                eprintln!("game: can't load level {target}: {e}");
                self.quit = true;
            }
        }
    }
}
