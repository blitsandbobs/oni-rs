//! The main menu: its dialogs (main, new game, load game, options, quit)
//! and what each asks the game for.

use super::{
    Action, Command, Control, Ctl, Data, ItemDef, LoadRow, MainMenu, Notify, Window, CANCEL,
    CHECKBOX, CHECKBOX_TITLE, DIFFICULTIES, DIFFICULTY, FAITHFUL, FLAG_VISIBLE, FULLSCREEN, GAMMA,
    HIDE_FLARES, INVERT_MOUSE, LEVELS, LOAD_GAME, NEW_GAME, OK, OPTIONS, QUALITY, QUIT, RESOLUTION,
    RESOLUTIONS, RESUME, SUBTITLES, VOLUME,
};
use crate::app::settings::Settings;
use crate::hud::rect;
use crate::quirks::Quirks;
use crate::render::draw::OverlayDraw;

impl MainMenu {
    /// Opened (`ONiOGU_MainMenu_InitDialog`): in a level, Resume shows in
    /// Options' place; at the start, Options.
    pub fn open(data: &Data, in_game: bool, settings: Settings) -> MainMenu {
        let mut w = Window::new(data, "mainmenu");
        w.set_visible(OPTIONS, !in_game);
        w.set_visible(RESUME, in_game);
        MainMenu {
            stack: vec![w],
            in_game,
            settings,
            quirks: Quirks::FIXED,
            resolutions: Vec::new(),
        }
    }

    pub fn top(&self) -> Option<&Window> {
        self.stack.last()
    }

    pub fn top_mut(&mut self) -> Option<&mut Window> {
        self.stack.last_mut()
    }

    /// The load game dialog over it (`ONiOGU_LoadGame_InitDialog`,
    /// `OWrLevelList_Initialize`): `rows` — each level the player has
    /// reached, then its continues — the place last played selected.
    pub fn open_load(&mut self, data: &Data, rows: Vec<LoadRow>, place: Option<(u16, i64)>) {
        let mut w = Window::new(data, "loadgame");
        let selected = place.and_then(|(l, s)| {
            rows.iter()
                .position(|r| r.level == l && r.save_point == s && s > 0)
        });
        let list = rows
            .into_iter()
            .map(|r| (r.text, ((r.save_point as u32) << 8) | u32::from(r.level)))
            .collect();
        w.set_rows(LEVELS, list, selected);
        w.focus(LEVELS);
        self.stack.push(w);
    }

    fn open_options(&mut self, data: &Data) {
        let s = &self.settings;
        let mut w = Window::new(data, "options");
        // (Frozen at high: the port always draws every effect; the
        // original's lower settings only dropped effects for speed.)
        w.set_slider(QUALITY, 0, 2, 2);
        w.set_enabled(QUALITY, false);
        w.set_slider(GAMMA, 0, 100, (s.gamma * 100.0).round() as i32);
        w.set_slider(VOLUME, 0, 100, (s.overall_volume * 100.0).round() as i32);
        w.set_check(SUBTITLES, s.subtitles);
        w.set_check(HIDE_FLARES, s.flares_behind_characters);
        w.set_check(INVERT_MOUSE, s.invert_mouse);
        // (Q19: shipped, the box ticked for inverted is titled "Off".)
        if !self.quirks.invert_mouse_titled_off() {
            if let Some(c) = w.control_mut(INVERT_MOUSE) {
                c.def.title = "On".into();
            }
        }
        w.set_popup(
            DIFFICULTY,
            None,
            DIFFICULTIES
                .iter()
                .position(|d| *d == s.difficulty)
                .unwrap_or(1) as i64,
        );
        let list = self.resolution_list();
        let modes: Vec<(i64, String)> = list
            .iter()
            .enumerate()
            .map(|(i, (w, h))| (i as i64, format!("{w} x {h}")))
            .collect();
        // (The window's size, else the nearest offered.)
        let size = s.window_size.unwrap_or(s.resolution);
        let current = list
            .iter()
            .enumerate()
            .min_by_key(|(_, (w, h))| w.abs_diff(size.0) + h.abs_diff(size.1))
            .map_or(0, |(i, _)| i) as i64;
        w.set_popup(RESOLUTION, Some(modes), current);
        w.set_check(FULLSCREEN, s.fullscreen);
        // (Fullscreen is the display's own resolution.)
        w.set_enabled(RESOLUTION, !s.fullscreen);
        self.stack.push(w);
    }

    fn open_new_game(&mut self, data: &Data) {
        let mut w = Window::new(data, "NewGame");
        // (The port's own: play with the original's bugs. Under the
        // buttons, off.)
        let font = w.control(OK).map(|c| c.def.font).unwrap_or_default();
        let def = ItemDef {
            id: FAITHFUL,
            kind: CHECKBOX,
            title: "Faithful (the original's bugs)".into(),
            flags: FLAG_VISIBLE,
            style: CHECKBOX_TITLE,
            rect: [35.0, 115.0, 280.0, 20.0],
            font,
        };
        w.controls.insert(
            0,
            Control {
                def,
                visible: true,
                enabled: true,
                ctl: Ctl::Check(false),
            },
        );
        w.line.clear();
        self.stack.push(w);
    }

    /// A dialog's commands, as its callback takes them (`ONiOGU_*_Handle*`).
    /// `rows`: the load game list, when it opens.
    pub fn command(
        &mut self,
        data: &Data,
        cmd: Command,
        rows: &dyn Fn() -> (Vec<LoadRow>, Option<(u16, i64)>),
    ) -> Option<Action> {
        let name = self.top()?.name.clone();
        match (name.as_str(), cmd.id, cmd.notify) {
            ("mainmenu", NEW_GAME, Notify::Click) => self.open_new_game(data),
            ("mainmenu", LOAD_GAME, Notify::Click) => {
                let (r, place) = rows();
                self.open_load(data, r, place);
            }
            ("mainmenu", OPTIONS, Notify::Click) => self.open_options(data),
            ("mainmenu", QUIT, Notify::Click) => self.stack.push(Window::new(data, "QuitYesNo")),
            ("mainmenu", RESUME, Notify::Click) => return Some(Action::Resume),
            // (Escape resumes a game; at the start it does nothing.)
            ("mainmenu", CANCEL, Notify::Click) if self.in_game => return Some(Action::Resume),
            ("NewGame", OK, Notify::Click) => {
                let faithful = self.top().is_some_and(|w| w.check(FAITHFUL));
                return Some(Action::NewGame { faithful });
            }
            ("loadgame", LEVELS, Notify::DoubleClick) | ("loadgame", OK, Notify::Click) => {
                let data = self.top()?.selected_data(LEVELS)?;
                return Some(Action::Load {
                    level: (data & 0xFF) as u16,
                    save_point: i64::from(data >> 8),
                });
            }
            ("QuitYesNo", OK, Notify::Click) => return Some(Action::Quit),
            ("options", id, n) if id != CANCEL => return self.option(id, n),
            (_, CANCEL, Notify::Click) if self.stack.len() > 1 => {
                self.stack.pop();
            }
            _ => {}
        }
        None
    }

    /// An option changed (`ONiOGU_Options_HandleCommand`, `_MenuCommand`).
    fn option(&mut self, id: i64, n: Notify) -> Option<Action> {
        let w = self.stack.last()?;
        let s = &mut self.settings;
        match (id, n) {
            (QUALITY, Notify::NewPosition) => s.quality = 2,
            (GAMMA, Notify::NewPosition) => s.gamma = w.slider(GAMMA)? as f32 / 100.0,
            (VOLUME, Notify::NewPosition) => s.overall_volume = w.slider(VOLUME)? as f32 / 100.0,
            (SUBTITLES, Notify::Click) => s.subtitles = w.check(SUBTITLES),
            (HIDE_FLARES, Notify::Click) => s.flares_behind_characters = w.check(HIDE_FLARES),
            (INVERT_MOUSE, Notify::Click) => s.invert_mouse = w.check(INVERT_MOUSE),
            (DIFFICULTY, Notify::Menu(k)) => {
                s.difficulty = DIFFICULTIES.get(k as usize)?.to_string()
            }
            (RESOLUTION, Notify::Menu(k)) => {
                let size = *self.resolution_list().get(k as usize)?;
                let s = &mut self.settings;
                (s.resolution, s.window_size) = (size, Some(size));
                return Some(Action::Display(s.clone()));
            }
            (FULLSCREEN, Notify::Click) => {
                s.fullscreen = w.check(FULLSCREEN);
                let on = s.fullscreen;
                let s = s.clone();
                if let Some(w) = self.stack.last_mut() {
                    w.set_enabled(RESOLUTION, !on);
                }
                return Some(Action::Display(s));
            }
            _ => return None,
        }
        Some(Action::Options(s.clone()))
    }

    /// The window sizes offered: the display's, else the original's.
    fn resolution_list(&self) -> Vec<(u32, u32)> {
        if self.resolutions.is_empty() {
            RESOLUTIONS.to_vec()
        } else {
            self.resolutions.clone()
        }
    }

    /// The menus over a `w` × `h` screen: black behind (the desktop's
    /// background), each dialog up from the main menu out.
    pub fn draw(&self, data: &Data, w: f32, h: f32) -> Vec<OverlayDraw> {
        let mut out = vec![rect(None, [0.0, 0.0, w, h], [0.0, 0.0, 0.0, 1.0])];
        for win in &self.stack {
            out.extend(win.draw(&data.look, w, h));
        }
        out
    }
}
