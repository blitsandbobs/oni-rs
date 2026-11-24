//! The game in its window (winit's `ApplicationHandler`): the launcher
//! (no game installed), the main menu, mission play from level to level
//! with its splashes and the ending movie — or, given a level on the command
//! line, free play (a training dummy or a sparring opponent) or the static
//! character viewer (a free-fly camera: WASD, Q/E, the left mouse to look).
//!
//! `mod.rs` holds the state and the window's events as they arrive; the
//! play world and its flow are in `play.rs`, the frame in `view.rs`, input
//! conversions in `input.rs`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use glam::Vec3;
use oni_config::{Bindings, InputTuning};
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio::mixer::Law;
use crate::render::billboard::Particle;
use crate::render::camera::Camera;
use crate::render::frame::quad;
use crate::render::gltf::Scene;
use crate::render::{Gpu, Renderer};
use crate::world::classes::Classes;
use crate::{Cast, CharView};
use display::{Display, Overrides};

pub mod display;
mod front;
pub mod game;
pub mod install;
pub(crate) mod launcher;
mod mouse;
pub mod movie;
pub mod opening;
pub mod settings;

mod input;
mod play;
mod setup;
mod view;

use input::{to_config_key, to_config_mouse};
use play::{mission_level, MoviePlay, PlayWorld, Settings};
use setup::open_surface;

const TICK: f32 = 1.0 / 60.0;
/// Mouse sensitivity: radians of desired-facing per pixel of motion (tuned to
/// feel like Oni's `/64` base; rebindable scale lives in `oni_config`).
const MOUSE_SENS: f32 = 0.0022;

struct State {
    /// How the game is shown (#97), kept when it changes and at the end.
    display: Display,
    /// Alt (Option) held: Alt+Enter toggles fullscreen.
    alt: bool,
    gpu: Gpu,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
    cam: Camera,
    window: Arc<Window>,
    keys: HashSet<KeyCode>,
    /// Mouse buttons held while the cursor is captured (play mode).
    mouse_held: HashSet<oni_config::MouseButton>,
    looking: bool,
    /// The cursor (logical pixels), for the pause screen's buttons.
    cursor: [f32; 2],
    /// Play mode: whether the mouse is captured (locked + hidden, turning the
    /// character). Toggled with Esc so the cursor can be freed without quitting.
    captured: bool,
    /// The mouse as set: focus, grab, the arrow (`app/mouse.rs`).
    mouse: mouse::Mouse,
    /// Player key/mouse bindings (Oni defaults; rebindable later).
    bindings: Bindings,
    tuning: InputTuning,
    move_speed: f32,
    last: Instant,
    start: Instant,
    charview: Option<CharView>,
    /// Uploaded render model index for `charview` (non-play static viewer).
    char_model: Option<usize>,
    play: Option<PlayWorld>,
    /// What mission play's levels are built with.
    settings: Settings,
    /// The out-of-game menus (`app/front.rs`): at start-up with no level
    /// given, and over mission play (Esc).
    front: Option<front::Front>,
    /// The gamma option (`render/gamma.rs`).
    gamma: f32,
    /// The game is over: close.
    quit: bool,
    /// The ending movie playing.
    movie: Option<MoviePlay>,
    /// No game installed: the launcher (#104).
    launcher: Option<launcher::Launcher>,
}

pub struct App {
    scene: Option<Scene>,
    charview: Option<CharView>,
    particles: Vec<Particle>,
    eye: Option<Vec3>,
    target: Option<Vec3>,
    /// What the command line asked for.
    setup: PlaySetup,
    state: Option<State>,
}

/// Play-mode settings: whether to run the character controller, and what it
/// drives the character with.
pub struct PlaySetup {
    /// Enable the third-person character controller (needs a character).
    pub play: bool,
    /// The character classes to spawn from.
    pub classes: Option<Classes>,
    /// The player's class and the opponent's.
    pub cast: Cast,
    /// Reproduce the original's known bugs (`docs/deviations.md`).
    pub faithful: bool,
    /// The character in front of the player fights back (sparring AI)
    /// instead of standing as a passive training dummy.
    pub spar: bool,
    /// Run the level's own scripts (the player at its placement, the
    /// level's characters as its scripts spawn them) instead of a dummy.
    pub mission: bool,
    /// Show dialogue subtitles (the game's option).
    pub subtitles: bool,
    /// Where the level's scripts start it (`save_point`: 0 its start; on
    /// level 1, 1 the warehouse after the training).
    pub save_point: i64,
    /// A script of one's own run in the mission once it has begun (its
    /// level-script functions; `start` is started), e.g. to skip ahead.
    pub exec: Option<PathBuf>,
    /// How volumes become loudness: the PC build's (default) or the Mac's.
    pub sound_law: Law,
    /// Start at the main menu (the converted assets' root): the player's
    /// default, `oni` with no arguments.
    pub front_end: Option<PathBuf>,
    /// With the menu: play the ending movie first (`oni --outro`).
    pub outro: bool,
    /// The command line's say on the window.
    pub display: Overrides,
    /// No game installed: the launcher installs it, then the main menu.
    pub launcher: bool,
}

/// Runs the windowed viewer (consumes the scene, optional character, particles).
pub fn run(
    scene: Scene,
    charview: Option<CharView>,
    particles: Vec<Particle>,
    eye: Option<Vec3>,
    target: Option<Vec3>,
    setup: PlaySetup,
) {
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        scene: Some(scene),
        charview,
        particles,
        eye,
        target,
        setup,
        state: None,
    };
    event_loop.run_app(&mut app).expect("run");
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let scene = self.scene.take().expect("scene");
        let (display, window) = self.open_window(event_loop);
        let gpu = pollster::block_on(Gpu::new(None));
        eprintln!("GPU: {}", gpu.adapter.get_info().name);
        let (surface, config) = open_surface(&gpu, &window);
        let format = config.format;
        let mut charview = self.charview.take();
        let mut renderer = Renderer::new(&gpu, &scene, &self.particles, format);
        // The player's options: at the menu they set the game up; given on
        // the command line, the line's choices win.
        let user = settings::Settings::load();
        renderer.flares_behind_characters = user.flares_behind_characters;
        let settings = self.level_settings(&user);
        let mut front = self
            .setup
            .front_end
            .clone()
            .map(|root| front::Front::new(root, user.clone(), true));
        // Play mode consumes the character into a `World` of fighters; the
        // static viewer keeps the single `CharView` for direct posing.
        let mission_play = if self.setup.play && self.setup.mission {
            self.mission_play(&gpu, format, &scene, &settings, &user)
        } else {
            None
        };
        let (char_model, play) = if let Some((r, pw, f)) = mission_play {
            renderer = r;
            charview = None;
            front = Some(f);
            (None, Some(pw))
        } else if self.setup.play {
            let pw = self.free_play(&gpu, &mut renderer, &scene, &mut charview, &settings);
            (None, pw)
        } else {
            // Static viewer: keep the single character for direct posing.
            let model = charview
                .as_ref()
                .map(|c| renderer.add_character(&gpu, &c.character));
            (model, None)
        };
        let aspect = config.width as f32 / config.height as f32;
        let cam = self.start_camera(&scene, charview.as_ref(), aspect);
        let now = Instant::now();
        let focused = window.has_focus();
        self.state = Some(State {
            display,
            alt: false,
            gpu,
            surface,
            config,
            renderer,
            cam,
            window,
            keys: HashSet::new(),
            mouse_held: HashSet::new(),
            looking: false,
            cursor: [0.0, 0.0],
            captured: self.setup.play,
            mouse: mouse::Mouse::new(focused),
            bindings: Bindings::oni_defaults(),
            tuning: InputTuning {
                invert_y: user.invert_mouse,
                ..InputTuning::default()
            },
            move_speed: scene.extent() * 0.4,
            last: now,
            start: now,
            charview,
            char_model,
            play,
            settings,
            front,
            gamma: user.gamma,
            quit: false,
            movie: None,
            launcher: self.setup.launcher.then(launcher::Launcher::new),
        });
        self.start_front();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(st) = self.state.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new) => {
                // (A window's size is kept; fullscreen's is the monitor's.)
                if st.window.fullscreen().is_none() && !st.display.fullscreen {
                    let size: winit::dpi::LogicalSize<u32> =
                        new.to_logical(st.window.scale_factor());
                    st.display.window = Some((size.width, size.height));
                }
                st.config.width = new.width.max(1);
                st.config.height = new.height.max(1);
                st.surface.configure(&st.gpu.device, &st.config);
                st.cam.aspect = st.config.width as f32 / st.config.height as f32;
            }
            WindowEvent::ModifiersChanged(m) => st.alt = m.state().alt_key(),
            WindowEvent::KeyboardInput { event, .. } => {
                // Alt+Enter: fullscreen or a window, at any time.
                if st.alt
                    && event.state == ElementState::Pressed
                    && !event.repeat
                    && matches!(
                        event.physical_key,
                        PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter)
                    )
                {
                    st.toggle_fullscreen();
                    return;
                }
                // The movie: a key ends it (`BFW_Bink.c`).
                if let Some(m) = st.movie.as_mut() {
                    if event.state == ElementState::Pressed && !event.repeat {
                        m.skip = true;
                    }
                    return;
                }
                if event.state == ElementState::Pressed && !event.repeat {
                    if let Some(f) = st.play.as_mut().and_then(|p| p.flow.as_mut()) {
                        f.key = true;
                    }
                }
                if let PhysicalKey::Code(code) = event.physical_key {
                    // The main menu up: its dialogs take the keys.
                    if !event.repeat && st.menu_key(code, event.state == ElementState::Pressed) {
                        return;
                    }
                    // Esc over mission play: the main menu (not in a
                    // cutscene, nor over a splash: `ONiGameState_ProcessMiscActions`).
                    if code == KeyCode::Escape
                        && event.state == ElementState::Pressed
                        && !event.repeat
                        && st.front.is_some()
                    {
                        let free = st.play.as_ref().is_some_and(|p| {
                            p.world.menu_allowed()
                                && p.flow.as_ref().is_some_and(|f| f.splash.is_none())
                        });
                        if free {
                            st.open_menu();
                        }
                        return;
                    }
                    // A data console's text up (modal: `ONiTC_HandleKeyDown`):
                    // Space for the next page, Esc to close; nothing else.
                    if let Some(pw) = st
                        .play
                        .as_mut()
                        .filter(|p| p.world.hud.text_console.is_some())
                    {
                        if event.state == ElementState::Pressed && !event.repeat {
                            match code {
                                KeyCode::Space => pw.world.hud.text_console_next(),
                                KeyCode::Escape => pw.world.hud.text_console_close(),
                                _ => {}
                            }
                        }
                        st.keys.clear();
                        return;
                    }
                    // The pause screen up (modal): F1 closes it once it has
                    // been up a second, Esc is its Close; nothing else.
                    if let Some(pw) = st.play.as_mut().filter(|p| p.world.hud.pause.is_some()) {
                        if event.state == ElementState::Pressed && !event.repeat {
                            match code {
                                KeyCode::F1 => pw.world.pause_toggle(),
                                KeyCode::Escape => pw.world.pause_press(2, false),
                                // (Letters typed: the cheat codes.)
                                _ => {
                                    if let Some(c) = format!("{code:?}")
                                        .strip_prefix("Key")
                                        .and_then(|k| k.chars().next())
                                        .filter(|_| format!("{code:?}").len() == 4)
                                    {
                                        pw.world.cheat_key(c.to_ascii_lowercase());
                                    }
                                }
                            }
                        }
                        st.keys.clear();
                        return;
                    }
                    // Space in a cutscene skips it (restored: as shipped the
                    // call is commented out, Q18).
                    if code == KeyCode::Space
                        && event.state == ElementState::Pressed
                        && !event.repeat
                    {
                        if let Some(pw) = st.play.as_mut().filter(|p| p.world.cutscene.on) {
                            pw.world.skip_cutscene();
                        }
                    }
                    // F1: the pause screen (the cursor freed for its buttons).
                    if code == KeyCode::F1 && event.state == ElementState::Pressed && !event.repeat
                    {
                        if let Some(pw) = st.play.as_mut() {
                            pw.world.pause_toggle();
                        }
                        st.keys.clear();
                        return;
                    }
                    if code == KeyCode::Escape && event.state == ElementState::Pressed {
                        if st.play.is_some() {
                            // Play without the main menu (a developer launch, `--play`):
                            // Esc releases / recaptures the mouse (close the window to
                            // quit); otherwise Esc quits. (With the menu, Esc opens it,
                            // above.)
                            st.captured = !st.captured;
                            st.mouse_held.clear();
                        } else {
                            event_loop.exit();
                        }
                    }
                    match event.state {
                        ElementState::Pressed => {
                            st.keys.insert(code);
                        }
                        ElementState::Released => {
                            st.keys.remove(&code);
                        }
                    }
                }
            }
            WindowEvent::Focused(false) => {
                // Lost focus (e.g. alt-tab): free the cursor so it isn't trapped,
                // and drop any held buttons so none stays stuck down.
                st.mouse_held.clear();
                st.keys.clear();
                st.mouse.focused = false;
                st.sync_mouse();
            }
            WindowEvent::Focused(true) => st.mouse.focused = true,
            WindowEvent::CursorEntered { .. } => st.mouse.inside = true,
            WindowEvent::CursorLeft { .. } => st.mouse.inside = false,
            WindowEvent::CursorMoved { position, .. } => {
                let scale = st.ui_scale();
                st.cursor = [position.x as f32 / scale, position.y as f32 / scale];
                if let Some(l) = st.launcher.as_mut() {
                    l.hover(st.cursor[0], st.cursor[1]);
                }
                st.menu_cursor();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if st.menu_open() {
                    let lines = match delta {
                        winit::event::MouseScrollDelta::LineDelta(_, y) => y.round() as i32,
                        winit::event::MouseScrollDelta::PixelDelta(p) => {
                            (p.y / 16.0).round() as i32
                        }
                    };
                    st.menu_wheel(lines);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                // The movie: so does a left click.
                if let Some(m) = st.movie.as_mut() {
                    m.skip |= pressed && button == MouseButton::Left;
                    return;
                }
                // The launcher up: its buttons.
                if st.launcher.is_some() {
                    if pressed && button == MouseButton::Left {
                        st.launcher_click();
                    }
                    return;
                }
                // The main menu up: the left button is on its dialogs.
                if st.menu_open() {
                    if button == MouseButton::Left {
                        st.menu_mouse(pressed);
                    }
                    return;
                }
                // The pause screen up: a click is on its buttons.
                if let Some(pw) = st.play.as_mut().filter(|p| p.world.hud.pause.is_some()) {
                    if pressed && button == MouseButton::Left {
                        let scale = display::ui_scale(
                            st.display.ui_scale,
                            st.config.height,
                            st.window.scale_factor(),
                        );
                        let (w, h) = (
                            st.config.width as f32 / scale,
                            st.config.height as f32 / scale,
                        );
                        if let Some(id) = pw.world.hud.pause_hit(w, h, st.cursor[0], st.cursor[1]) {
                            pw.world.pause_press(id, true);
                        }
                    }
                    return;
                }
                // A console's text up: a click is on its button, Next or
                // Close (`ONcTC_Btn_Next`, `_Close`).
                if let Some(pw) = st
                    .play
                    .as_mut()
                    .filter(|p| p.world.hud.text_console.is_some())
                {
                    if pressed && button == MouseButton::Left {
                        let scale = display::ui_scale(
                            st.display.ui_scale,
                            st.config.height,
                            st.window.scale_factor(),
                        );
                        let (w, h) = (
                            st.config.width as f32 / scale,
                            st.config.height as f32 / scale,
                        );
                        if pw
                            .world
                            .hud
                            .text_console_hit(w, h, st.cursor[0], st.cursor[1])
                        {
                            pw.world.text_console_click();
                        }
                    }
                    return;
                }
                if pressed {
                    if let Some(f) = st.play.as_mut().and_then(|p| p.flow.as_mut()) {
                        f.key = true;
                    }
                }
                if button == MouseButton::Left {
                    st.looking = pressed;
                }
                if st.play.is_some() && !st.mouse.grabbed {
                    // Click into the window to grab the mouse (not a fire press).
                    if pressed && button == MouseButton::Left {
                        st.captured = true;
                    }
                } else if let Some(b) = to_config_mouse(button) {
                    // Captured: the buttons act through the bindings (fire 1/2/3
                    // by default — punch / kick / crouch while unarmed).
                    if pressed {
                        st.mouse_held.insert(b);
                    } else {
                        st.mouse_held.remove(&b);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                st.launcher_poll();
                st.update();
                st.render();
            }
            _ => {}
        }
    }

    fn device_event(&mut self, _el: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        if let (Some(st), DeviceEvent::MouseMotion { delta }) = (self.state.as_mut(), event) {
            if st.play.is_some() {
                // Play mode: the mouse turns the character (accumulated, applied
                // per tick) — only while the mouse is grabbed.
                if st.mouse.grabbed {
                    if let Some(play) = st.play.as_mut() {
                        play.mouse_dx += delta.0 as f32;
                        play.mouse_dy += delta.1 as f32;
                    }
                }
            } else if st.looking {
                let s = 0.0025;
                st.cam.yaw += delta.0 as f32 * s;
                st.cam.pitch = (st.cam.pitch - delta.1 as f32 * s).clamp(-1.54, 1.54);
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(st) = self.state.as_ref() {
            display::keep(&st.display);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.as_ref().is_some_and(|st| st.quit) {
            event_loop.exit();
            return;
        }
        if let Some(st) = self.state.as_ref() {
            st.window.request_redraw();
        }
    }
}

impl State {
    /// A click on the launcher: a source chosen in the system's own dialog
    /// starts the install; Cancel stops it.
    fn launcher_click(&mut self) {
        let [x, y] = self.cursor;
        let Some(ask) = self.launcher.as_mut().and_then(|l| l.click(x, y)) else {
            return;
        };
        let dialog = rfd::FileDialog::new().set_parent(&*self.window);
        let picked = match ask {
            launcher::Ask::PickArchive => dialog
                .set_title("The Anniversary Edition's archive")
                .add_filter("7z archive", &["7z"])
                .pick_file(),
            launcher::Ask::PickFolder => dialog
                .set_title("The Anniversary Edition's folder")
                .pick_folder(),
            launcher::Ask::Cancel => None,
            launcher::Ask::Search => {
                if let Err(e) = open::that_detached(launcher::SEARCH_URL) {
                    eprintln!("launcher: can't open the browser ({e})");
                }
                None
            }
        };
        if let (Some(path), Some(l)) = (picked, self.launcher.as_mut()) {
            l.start(path);
        }
    }

    /// The launcher's install done: the game's main menu.
    fn launcher_poll(&mut self) {
        let Some(root) = self.launcher.as_mut().and_then(|l| l.poll()) else {
            return;
        };
        eprintln!("oni: installed at {}", root.display());
        self.launcher = None;
        let user = settings::Settings::load();
        self.front = Some(front::Front::new(root, user, true));
        self.open_menu();
    }

    /// The 2D screens' scale (#97): the setting's, else from the window's
    /// height (a Retina display's own doubling included).
    fn ui_scale(&self) -> f32 {
        display::ui_scale(
            self.display.ui_scale,
            self.config.height,
            self.window.scale_factor(),
        )
    }

    /// The window as `d` has it: fullscreen or not, its size (a window's).
    fn set_display(&mut self, d: Display) {
        if d.fullscreen != self.display.fullscreen {
            display::set_fullscreen(&self.window, d.fullscreen);
        }
        if let (Some((w, h)), false) = (d.window, d.fullscreen) {
            if d.window != self.display.window {
                let _ = self
                    .window
                    .request_inner_size(winit::dpi::LogicalSize::new(w, h));
            }
        }
        self.display = d;
    }

    /// Fullscreen (borderless, native) or back to the window, kept.
    fn toggle_fullscreen(&mut self) {
        self.display.fullscreen = !self.display.fullscreen;
        display::set_fullscreen(&self.window, self.display.fullscreen);
        display::keep(&self.display);
    }
}
