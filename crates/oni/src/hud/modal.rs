//! The HUD's modal screens as the game drives them: a data console's text
//! and the pause screen (what it has met: items, weapons, the diary).

use super::{console, pause, Hud};

impl Hud {
    /// `text_console name`: opens that console's pages, the first showing
    /// (false: no such console).
    pub fn open_text_console(&mut self, name: &str) -> bool {
        let Some(pages) = self
            .consoles
            .get(&name.to_ascii_lowercase())
            .filter(|p| !p.is_empty())
        else {
            return false;
        };
        self.text_console = Some(console::Open {
            name: name.to_string(),
            pages: pages.clone(),
            page: 0,
        });
        true
    }

    /// Space / Next: the next page — past the last, closed.
    pub fn text_console_next(&mut self) {
        if let Some(c) = self.text_console.as_mut() {
            if !c.next() {
                self.text_console = None;
            }
        }
    }

    /// Esc / Close: closed.
    pub fn text_console_close(&mut self) {
        self.text_console = None;
    }

    /// The console text's button (Next or Close) on a `w` × `h` screen.
    pub fn text_console_button(&self, w: f32, h: f32) -> Option<[f32; 4]> {
        self.text_console.as_ref()?;
        self.console_dialog
            .as_ref()
            .map(|d| console::button_rect(d, w, h))
    }

    /// Whether screen `x`, `y` is on the console text's button.
    pub fn text_console_hit(&self, w: f32, h: f32, x: f32, y: f32) -> bool {
        self.text_console_button(w, h)
            .is_some_and(|[l, t, bw, bh]| x >= l && x < l + bw && y >= t && y < t + bh)
    }

    /// Whether a modal screen is up (a console's text, the pause screen):
    /// the game stands still.
    pub fn modal(&self) -> bool {
        self.text_console.is_some() || self.pause.is_some()
    }

    /// This level's new moves flag the diary (`ONiPS_DiaryPage_Init` at the
    /// level's start — not when restoring a saved game).
    pub fn level_started(&mut self) {
        self.new_move = self.pause_data.new_moves(i64::from(self.level));
        self.immediate_prompt |= self.new_move;
    }

    /// The player met an item kind (`WPrPowerup_Give`): new, the first time
    /// (the LSI always: it is only read about while carried).
    pub fn item_met(&mut self, kind: u32) {
        if kind == 5 || self.items_seen & (1 << kind) == 0 {
            if kind != 5 {
                self.items_seen |= 1 << kind;
            }
            self.new_item = Some(kind);
        }
    }

    /// The player took up a weapon class: new, the first time
    /// (`ONrInGameUI_NewWeapon`).
    pub fn weapon_met(&mut self, class: &str) {
        if !self
            .weapon_classes_seen
            .iter()
            .any(|c| c.eq_ignore_ascii_case(class))
        {
            self.weapon_classes_seen.push(class.to_string());
            self.new_weapon_class = Some(class.to_string());
        }
    }

    /// F1 (`ONrPauseScreen_Display`): opens the pause screen; once it has
    /// been up a second, closes it.
    pub fn pause_toggle(&mut self, has_lsi: bool, weapon: Option<&str>) {
        if let Some(p) = &self.pause {
            if p.may_close() {
                self.pause = None;
                self.help_on = false;
            }
            return;
        }
        let player = pause::Player {
            level: i64::from(self.level),
            objective: self.objective,
            has_lsi,
            weapon,
            items_seen: self.items_seen,
            weapons_seen: &self.weapon_classes_seen,
            new_objective: self.new_objective,
            new_item: self.new_item,
            new_weapon: self.new_weapon_class.as_deref(),
            new_move: self.new_move,
        };
        let p = pause::Pause::open(&self.pause_data, &player);
        self.help_on = p.tab == pause::Tab::Help;
        self.pause = Some(p);
        self.pause_read();
    }

    /// A pause screen button (by id: 101–105 the sections, 106 / 107
    /// Previous / Next, 2 Close).
    pub fn pause_press(&mut self, id: i64) {
        let Some(mut p) = self.pause.take() else {
            return;
        };
        if p.press(&self.pause_data, id) {
            // (`ONiPS_SetTab`: the overlay with the Help page.)
            self.help_on = p.tab == pause::Tab::Help;
            self.pause = Some(p);
            self.pause_read();
        } else {
            self.help_on = false;
        }
    }

    /// The pause screen button at a screen point (`w` × `h` screen).
    pub fn pause_hit(&self, w: f32, h: f32, x: f32, y: f32) -> Option<i64> {
        self.pause
            .as_ref()
            .and_then(|p| p.hit(&self.pause_data, w, h, x, y))
    }

    /// The section showing is read: it stops flashing, and what was new
    /// there isn't (the objective: no more prompting).
    fn pause_read(&mut self) {
        let Some(p) = self.pause.as_mut() else { return };
        p.mark_read();
        match p.tab {
            pause::Tab::Objective => self.read_objective(),
            pause::Tab::Items => self.new_item = None,
            pause::Tab::Weapons => self.new_weapon_class = None,
            pause::Tab::Diary => {
                self.new_move = false;
                self.messages.fade(Some("new_move"));
            }
            pause::Tab::Help => {}
        }
    }

    /// The pause screen's state, for tests.
    pub fn pause_state(&self) -> Option<pause::State> {
        let p = self.pause.as_ref()?;
        let (pages, page) = p.pages(&self.pause_data);
        let shown = p.page(&self.pause_data).map(|(pg, _)| pg);
        let strings = |f: fn(&console::Page) -> &Vec<console::Line>| {
            shown
                .map(|pg| f(pg).iter().map(|l| l.text.clone()).collect())
                .unwrap_or_default()
        };
        let (previous, next) = p.buttons(&self.pause_data);
        Some(pause::State {
            tab: p.tab,
            page,
            pages,
            text: strings(|pg| &pg.text),
            hint: strings(|pg| &pg.hint),
            previous,
            next,
        })
    }
}
