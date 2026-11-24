//! The window's input: who takes a key or a click (the movie, the
//! launcher, the main menu, the modal screens, then play), the cursor and
//! the wheel, the window resized or losing focus; and the keys and mouse
//! buttons as the game's bindings name them.

use oni_config::Key;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta};
use winit::keyboard::{KeyCode, PhysicalKey};

use super::State;

/// Maps a winit mouse button to the portable config identifier.
pub(super) fn to_config_mouse(b: MouseButton) -> Option<oni_config::MouseButton> {
    match b {
        MouseButton::Left => Some(oni_config::MouseButton::Left),
        MouseButton::Right => Some(oni_config::MouseButton::Right),
        MouseButton::Middle => Some(oni_config::MouseButton::Middle),
        _ => None,
    }
}

/// Maps a `winit` physical key to the portable `oni_config::Key` the bindings
/// are keyed on (variant names mirror `winit`'s). Unmapped keys return `None`.
pub(super) fn to_config_key(code: KeyCode) -> Option<Key> {
    use oni_config::Key as K;
    Some(match code {
        KeyCode::KeyA => K::KeyA,
        KeyCode::KeyB => K::KeyB,
        KeyCode::KeyC => K::KeyC,
        KeyCode::KeyD => K::KeyD,
        KeyCode::KeyE => K::KeyE,
        KeyCode::KeyF => K::KeyF,
        KeyCode::KeyG => K::KeyG,
        KeyCode::KeyH => K::KeyH,
        KeyCode::KeyI => K::KeyI,
        KeyCode::KeyJ => K::KeyJ,
        KeyCode::KeyK => K::KeyK,
        KeyCode::KeyL => K::KeyL,
        KeyCode::KeyM => K::KeyM,
        KeyCode::KeyN => K::KeyN,
        KeyCode::KeyO => K::KeyO,
        KeyCode::KeyP => K::KeyP,
        KeyCode::KeyQ => K::KeyQ,
        KeyCode::KeyR => K::KeyR,
        KeyCode::KeyS => K::KeyS,
        KeyCode::KeyT => K::KeyT,
        KeyCode::KeyU => K::KeyU,
        KeyCode::KeyV => K::KeyV,
        KeyCode::KeyW => K::KeyW,
        KeyCode::KeyX => K::KeyX,
        KeyCode::KeyY => K::KeyY,
        KeyCode::KeyZ => K::KeyZ,
        KeyCode::Space => K::Space,
        KeyCode::Enter => K::Enter,
        KeyCode::Semicolon => K::Semicolon,
        KeyCode::Quote => K::Quote,
        KeyCode::BracketLeft => K::BracketLeft,
        KeyCode::Comma => K::Comma,
        KeyCode::Backslash => K::Backslash,
        KeyCode::F13 => K::F13,
        KeyCode::Escape => K::Escape,
        KeyCode::Tab => K::Tab,
        KeyCode::CapsLock => K::CapsLock,
        KeyCode::ShiftLeft => K::ShiftLeft,
        KeyCode::ShiftRight => K::ShiftRight,
        KeyCode::ControlLeft => K::ControlLeft,
        KeyCode::ControlRight => K::ControlRight,
        KeyCode::AltLeft => K::AltLeft,
        KeyCode::AltRight => K::AltRight,
        KeyCode::F1 => K::F1,
        _ => return None,
    })
}

impl State {
    /// The window resized: the surface and the camera's aspect follow; a
    /// window's size is kept (fullscreen's is the monitor's).
    pub(super) fn resized(&mut self, new: PhysicalSize<u32>) {
        if self.window.fullscreen().is_none() && !self.display.fullscreen {
            let size: winit::dpi::LogicalSize<u32> = new.to_logical(self.window.scale_factor());
            self.display.window = Some((size.width, size.height));
        }
        self.config.width = new.width.max(1);
        self.config.height = new.height.max(1);
        self.surface.configure(&self.gpu.device, &self.config);
        self.cam.aspect = self.config.width as f32 / self.config.height as f32;
    }

    /// Lost focus (e.g. alt-tab): free the cursor so it isn't trapped, and
    /// drop any held buttons so none stays stuck down.
    pub(super) fn focus_lost(&mut self) {
        self.mouse_held.clear();
        self.keys.clear();
        self.mouse.focused = false;
        self.sync_mouse();
    }

    /// The cursor moved (kept in the UI's pixels): the launcher's and the
    /// menu's hover follow it.
    pub(super) fn cursor_moved(&mut self, position: PhysicalPosition<f64>) {
        let scale = self.ui_scale();
        self.cursor = [position.x as f32 / scale, position.y as f32 / scale];
        if let Some(l) = self.launcher.as_mut() {
            l.hover(self.cursor[0], self.cursor[1]);
        }
        self.menu_cursor();
    }

    /// The wheel: the menu's lists scroll by whole lines.
    pub(super) fn wheel(&mut self, delta: MouseScrollDelta) {
        if self.menu_open() {
            let lines = match delta {
                MouseScrollDelta::LineDelta(_, y) => y.round() as i32,
                MouseScrollDelta::PixelDelta(p) => (p.y / 16.0).round() as i32,
            };
            self.menu_wheel(lines);
        }
    }

    /// A key pressed or released, offered in turn to: Alt+Enter, the movie,
    /// the main menu, Esc for the menu, the data console's text, the pause
    /// screen, a cutscene's skip, F1, Esc freeing the mouse; else held for
    /// play. True: quit (Esc with nothing to play).
    pub(super) fn key(&mut self, event: &KeyEvent) -> bool {
        let pressed = event.state == ElementState::Pressed;
        let fresh = pressed && !event.repeat;
        // Alt+Enter: fullscreen or a window, at any time.
        if self.alt
            && fresh
            && matches!(
                event.physical_key,
                PhysicalKey::Code(KeyCode::Enter | KeyCode::NumpadEnter)
            )
        {
            self.toggle_fullscreen();
            return false;
        }
        // The movie: a key ends it (`BFW_Bink.c`).
        if let Some(m) = self.movie.as_mut() {
            if fresh {
                m.skip = true;
            }
            return false;
        }
        if fresh {
            if let Some(f) = self.play.as_mut().and_then(|p| p.flow.as_mut()) {
                f.key = true;
            }
        }
        let PhysicalKey::Code(code) = event.physical_key else {
            return false;
        };
        // The main menu up: its dialogs take the keys.
        if !event.repeat && self.menu_key(code, pressed) {
            return false;
        }
        if code == KeyCode::Escape && fresh && self.front.is_some() {
            self.escape_to_menu();
            return false;
        }
        if self.text_console_key(code, fresh) || self.pause_key(code, fresh) {
            return false;
        }
        // Space in a cutscene skips it (restored: as shipped the call is
        // commented out, Q18).
        if code == KeyCode::Space && fresh {
            if let Some(pw) = self.play.as_mut().filter(|p| p.world.cutscene.on) {
                pw.world.skip_cutscene();
            }
        }
        // F1: the pause screen (the cursor freed for its buttons).
        if code == KeyCode::F1 && fresh {
            if let Some(pw) = self.play.as_mut() {
                pw.world.pause_toggle();
            }
            self.keys.clear();
            return false;
        }
        let mut quit = false;
        if code == KeyCode::Escape && pressed {
            if self.play.is_some() {
                // Play without the main menu (a developer launch, `--play`):
                // Esc releases / recaptures the mouse (close the window to
                // quit); otherwise Esc quits. (With the menu, Esc opens it,
                // above.)
                self.captured = !self.captured;
                self.mouse_held.clear();
            } else {
                quit = true;
            }
        }
        if pressed {
            self.keys.insert(code);
        } else {
            self.keys.remove(&code);
        }
        quit
    }

    /// Esc over mission play: the main menu (not in a cutscene, nor over a
    /// splash: `ONiGameState_ProcessMiscActions`).
    fn escape_to_menu(&mut self) {
        let free = self.play.as_ref().is_some_and(|p| {
            p.world.menu_allowed() && p.flow.as_ref().is_some_and(|f| f.splash.is_none())
        });
        if free {
            self.open_menu();
        }
    }

    /// A data console's text up (modal: `ONiTC_HandleKeyDown`): Space for the
    /// next page, Esc to close; nothing else. True: it took the key.
    fn text_console_key(&mut self, code: KeyCode, fresh: bool) -> bool {
        let Some(pw) = self
            .play
            .as_mut()
            .filter(|p| p.world.hud.text_console.is_some())
        else {
            return false;
        };
        if fresh {
            match code {
                KeyCode::Space => pw.world.hud.text_console_next(),
                KeyCode::Escape => pw.world.hud.text_console_close(),
                _ => {}
            }
        }
        self.keys.clear();
        true
    }

    /// The pause screen up (modal): F1 closes it once it has been up a
    /// second, Esc is its Close, letters type the cheat codes; nothing else.
    /// True: it took the key.
    fn pause_key(&mut self, code: KeyCode, fresh: bool) -> bool {
        let Some(pw) = self.play.as_mut().filter(|p| p.world.hud.pause.is_some()) else {
            return false;
        };
        if fresh {
            match code {
                KeyCode::F1 => pw.world.pause_toggle(),
                KeyCode::Escape => pw.world.pause_press(2, false),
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
        self.keys.clear();
        true
    }

    /// The screen's size in the UI's pixels (what the in-game UI lays out on).
    pub(super) fn ui_screen(&self) -> (f32, f32) {
        let scale = self.ui_scale();
        (
            self.config.width as f32 / scale,
            self.config.height as f32 / scale,
        )
    }

    /// A mouse button, offered in turn to: the movie, the launcher, the
    /// main menu, the pause screen, the data console's text; else play (a
    /// click grabs the mouse; grabbed, the buttons act through the
    /// bindings) or the static viewer's look.
    pub(super) fn mouse_input(&mut self, pressed: bool, button: MouseButton) {
        let left = button == MouseButton::Left;
        // The movie: so does a left click.
        if let Some(m) = self.movie.as_mut() {
            m.skip |= pressed && left;
            return;
        }
        // The launcher up: its buttons.
        if self.launcher.is_some() {
            if pressed && left {
                self.launcher_click();
            }
            return;
        }
        // The main menu up: the left button is on its dialogs.
        if self.menu_open() {
            if left {
                self.menu_mouse(pressed);
            }
            return;
        }
        if self.modal_click(pressed && left) {
            return;
        }
        if pressed {
            if let Some(f) = self.play.as_mut().and_then(|p| p.flow.as_mut()) {
                f.key = true;
            }
        }
        if left {
            self.looking = pressed;
        }
        if self.play.is_some() && !self.mouse.grabbed {
            // Click into the window to grab the mouse (not a fire press).
            if pressed && left {
                self.captured = true;
            }
        } else if let Some(b) = to_config_mouse(button) {
            // Captured: the buttons act through the bindings (fire 1/2/3 by
            // default — punch / kick / crouch while unarmed).
            if pressed {
                self.mouse_held.insert(b);
            } else {
                self.mouse_held.remove(&b);
            }
        }
    }

    /// The pause screen up: a left click is on its buttons; a data
    /// console's text up: on its Next / Close (`ONcTC_Btn_Next`, `_Close`).
    /// True: one was up (it took the button).
    fn modal_click(&mut self, left_press: bool) -> bool {
        let (w, h) = self.ui_screen();
        let [x, y] = self.cursor;
        let Some(pw) = self.play.as_mut() else {
            return false;
        };
        if pw.world.hud.pause.is_some() {
            if left_press {
                if let Some(id) = pw.world.hud.pause_hit(w, h, x, y) {
                    pw.world.pause_press(id, true);
                }
            }
            return true;
        }
        if pw.world.hud.text_console.is_some() {
            if left_press && pw.world.hud.text_console_hit(w, h, x, y) {
                pw.world.text_console_click();
            }
            return true;
        }
        false
    }
}
