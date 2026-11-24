//! A menu dialog's state and input: its controls (shown, checked, slid,
//! picked), the mouse and keys, popup menus.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::window_draw::{slider_press, slider_track};
use super::{
    Click, Command, Control, Ctl, Data, DialogDef, Key, Look, Notify, Window, BOX, BUTTON,
    BUTTON_DEFAULT, CANCEL, CHECKBOX, DOUBLE_CLICK, FLAG_DISABLED, FLAG_MOUSE_TRANSPARENT,
    FLAG_VISIBLE, FULLSCREEN, HIDE_FLARES, LISTBOX, LIST_SCROLLBAR, MENU_LEFT, MENU_RIGHT, PICTURE,
    POPUP, POPUP_RUNTIME, PROGRESSBAR, SLIDER, SLIDER_REPEAT, SUBTITLES, TEXT,
};

/// The options dialog with the port's rows on the Graphics panel: "Hide
/// Lens Flares" (#58) and "Fullscreen" (#97), each a label like Gamma's
/// and a box like Subtitles'. The panel two rows taller, the Sound panel
/// below it as much lower; the misc panel (difficulty, subtitles, invert
/// mouse) to the right at its own height, out of their way and with room
/// to grow. The Close button stays.
fn add_port_rows(def: &mut DialogDef) {
    const ROW: f32 = 25.0;
    let label = def
        .items
        .iter()
        .find(|i| i.id == 0 && i.title == "Gamma:")
        .cloned();
    let check = def.items.iter().find(|i| i.id == SUBTITLES).cloned();
    let (Some(label), Some(check)) = (label, check) else {
        return;
    };
    const RIGHT: f32 = 330.0;
    for i in &mut def.items {
        let [_, y, _, h] = i.rect;
        if i.title == "Graphics" && h > 50.0 {
            i.rect[3] += 2.0 * ROW;
        } else if y > 150.0 && y < 290.0 && h < 400.0 {
            i.rect[1] += 2.0 * ROW;
        } else if (290.0..400.0).contains(&y) && h < 400.0 {
            i.rect[0] += RIGHT;
        }
    }
    for (k, (id, title)) in [
        (HIDE_FLARES, "Hide Lens Flares:"),
        (FULLSCREEN, "Fullscreen:"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 140.0 + k as f32 * ROW;
        let mut l = label.clone();
        l.title = title.into();
        l.rect = [30.0, y, 130.0, 20.0];
        let mut c = check.clone();
        c.id = id;
        c.title = "On".into();
        c.rect = [165.0, y, 50.0, 20.0];
        def.items.insert(0, c);
        def.items.insert(0, l);
    }
}

impl Window {
    /// The dialog `name` made up (`WMrDialog_Create`): each item a control,
    /// visible as its flags say.
    pub fn new(data: &Data, name: &str) -> Window {
        let mut def = data.dialogs.get(name).cloned().unwrap_or_default();
        if name == "options" {
            add_port_rows(&mut def);
        }
        let mut line = HashMap::new();
        let controls = def
            .items
            .iter()
            .enumerate()
            .map(|(k, i)| {
                let ctl = match i.kind {
                    BUTTON => Ctl::Button {
                        hilite: false,
                        down: false,
                    },
                    CHECKBOX => Ctl::Check(false),
                    SLIDER => Ctl::Slider {
                        min: 0,
                        max: 100,
                        value: 0,
                        drag: None,
                        held: false,
                    },
                    PROGRESSBAR => Ctl::Progress(0),
                    LISTBOX => {
                        line.insert(k, data.look.line_height(i.font));
                        Ctl::List {
                            rows: Vec::new(),
                            selected: None,
                            start: 0,
                        }
                    }
                    POPUP => {
                        let items = if i.style & POPUP_RUNTIME != 0 {
                            Vec::new()
                        } else {
                            data.popups.get(&i.title).cloned().unwrap_or_default()
                        };
                        Ctl::Popup {
                            items,
                            selected: 0,
                            open: false,
                            fresh: false,
                            hover: None,
                        }
                    }
                    _ => Ctl::Static,
                };
                Control {
                    def: i.clone(),
                    visible: i.flags & FLAG_VISIBLE != 0,
                    enabled: i.flags & FLAG_DISABLED == 0,
                    ctl,
                }
            })
            .collect();
        Window {
            name: name.to_string(),
            size: def.size,
            controls,
            focus: None,
            last_click: None,
            line,
            timer: Instant::now() + Duration::from_secs_f32(SLIDER_REPEAT),
        }
    }

    fn index(&self, id: i64) -> Option<usize> {
        self.controls.iter().position(|c| c.def.id == id)
    }

    pub fn control(&self, id: i64) -> Option<&Control> {
        self.index(id).map(|k| &self.controls[k])
    }

    pub fn control_mut(&mut self, id: i64) -> Option<&mut Control> {
        self.index(id).map(|k| &mut self.controls[k])
    }

    pub fn set_visible(&mut self, id: i64, on: bool) {
        if let Some(c) = self.control_mut(id) {
            c.visible = on;
        }
    }

    pub fn set_check(&mut self, id: i64, on: bool) {
        if let Some(Ctl::Check(c)) = self.control_mut(id).map(|c| &mut c.ctl) {
            *c = on;
        }
    }

    pub fn check(&self, id: i64) -> bool {
        matches!(self.control(id).map(|c| &c.ctl), Some(Ctl::Check(true)))
    }

    /// A progress bar's percent (`WMcMessage_SetValue`: at most 100).
    pub fn set_progress(&mut self, id: i64, percent: u32) {
        if let Some(Ctl::Progress(p)) = self.control_mut(id).map(|c| &mut c.ctl) {
            *p = percent.min(100);
        }
    }

    pub fn set_slider(&mut self, id: i64, min: i32, max: i32, value: i32) {
        if let Some(Ctl::Slider {
            min: a,
            max: b,
            value: v,
            ..
        }) = self.control_mut(id).map(|c| &mut c.ctl)
        {
            (*a, *b, *v) = (min, max, value.clamp(min, max));
        }
    }

    /// Control `id` takes input, or not (greyed).
    pub fn set_enabled(&mut self, id: i64, on: bool) {
        if let Some(c) = self.control_mut(id) {
            c.enabled = on;
        }
    }

    pub fn slider(&self, id: i64) -> Option<i32> {
        match self.control(id)?.ctl {
            Ctl::Slider { value, .. } => Some(value),
            _ => None,
        }
    }

    pub fn set_popup(&mut self, id: i64, items: Option<Vec<(i64, String)>>, selected_id: i64) {
        if let Some(Ctl::Popup {
            items: its,
            selected,
            ..
        }) = self.control_mut(id).map(|c| &mut c.ctl)
        {
            if let Some(i) = items {
                *its = i;
            }
            *selected = its.iter().position(|(k, _)| *k == selected_id).unwrap_or(0);
        }
    }

    pub fn popup(&self, id: i64) -> Option<i64> {
        match &self.control(id)?.ctl {
            Ctl::Popup {
                items, selected, ..
            } => items.get(*selected).map(|(k, _)| *k),
            _ => None,
        }
    }

    pub fn set_rows(&mut self, id: i64, rows: Vec<(String, u32)>, selected: Option<usize>) {
        let k = self.index(id);
        let visible = k.map_or(1, |k| self.visible_rows(k));
        if let Some(Ctl::List {
            rows: r,
            selected: s,
            start,
        }) = self.control_mut(id).map(|c| &mut c.ctl)
        {
            *r = rows;
            *s = selected;
            *start = selected.map_or(0, |s| s.saturating_sub(visible.saturating_sub(1)));
        }
    }

    /// The selected row's data (`WMrListBox_GetItemData(…, -1)`).
    pub fn selected_data(&self, id: i64) -> Option<u32> {
        match &self.control(id)?.ctl {
            Ctl::List { rows, selected, .. } => selected.and_then(|s| rows.get(s)).map(|r| r.1),
            _ => None,
        }
    }

    pub fn rows(&self, id: i64) -> Vec<String> {
        match self.control(id).map(|c| &c.ctl) {
            Some(Ctl::List { rows, .. }) => rows.iter().map(|r| r.0.clone()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn focus(&mut self, id: i64) {
        self.focus = self.index(id);
    }

    /// Where it sits on a `w` × `h` screen: centred.
    pub fn at(&self, w: f32, h: f32) -> [f32; 2] {
        [
            ((w - self.size[0]) * 0.5).floor().max(0.0),
            ((h - self.size[1]) * 0.5).floor().max(0.0),
        ]
    }

    pub(super) fn visible_rows(&self, k: usize) -> usize {
        let h = self.controls[k].def.rect[3];
        ((h / self.line.get(&k).copied().unwrap_or(14.0)).floor() as usize).max(1)
    }

    /// The control the mouse is over, front to back
    /// (`WMiWindow_GetWindowUnderPoint`).
    fn under(&self, at: [f32; 2], x: f32, y: f32) -> Option<usize> {
        self.controls.iter().position(|c| {
            c.visible
                && c.def.flags & FLAG_MOUSE_TRANSPARENT == 0
                && c.def.kind != PICTURE
                && c.def.kind != TEXT
                && c.def.kind != BOX
                && c.contains(at, x, y)
        })
    }

    /// An open popup's menu: its index, and its items' rows (screen x, y,
    /// width, height each).
    pub(super) fn open_menu(&self, look: &Look, at: [f32; 2]) -> Option<(usize, Vec<[f32; 4]>)> {
        let k = self
            .controls
            .iter()
            .position(|c| matches!(c.ctl, Ctl::Popup { open: true, .. }))?;
        let c = &self.controls[k];
        let Ctl::Popup { items, .. } = &c.ctl else {
            return None;
        };
        let [bw, bh] = look.part("background").map_or([0.0; 2], |p| p.corner());
        let lh = look.line_height(c.def.font);
        let width = items
            .iter()
            .map(|(_, s)| look.width(c.def.font, s))
            .fold(0.0, f32::max)
            + 2.0 * bw
            + MENU_LEFT
            + MENU_RIGHT;
        let (x, y) = (at[0] + c.def.rect[0], at[1] + c.def.rect[1]);
        Some((
            k,
            (0..items.len())
                .map(|i| [x, y + bh + i as f32 * lh, width.max(c.def.rect[2]), lh])
                .collect(),
        ))
    }

    /// The left button down at screen `x`, `y`.
    pub fn mouse_down(&mut self, look: &Look, w: f32, h: f32, x: f32, y: f32) -> Vec<Command> {
        let at = self.at(w, h);
        // An open popup menu takes the click: an item chosen, else closed.
        if let Some((k, rows)) = self.open_menu(look, at) {
            let hit = rows
                .iter()
                .position(|r| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]);
            return self.close_menu(k, hit);
        }
        let Some(k) = self.under(at, x, y) else {
            return Vec::new();
        };
        if !self.controls[k].enabled {
            return Vec::new();
        }
        self.focus = Some(k);
        let lh = self.line.get(&k).copied().unwrap_or(14.0);
        let visible = self.visible_rows(k);
        let c = &mut self.controls[k];
        let [rx, ry, rw, _] = c.def.rect;
        let (lx, ly) = (x - at[0] - rx, y - at[1] - ry);
        if let Ctl::Slider { held, .. } = &mut c.ctl {
            *held = true;
            return slider_press(look, &c.def, &mut c.ctl, lx, ly)
                .into_iter()
                .collect();
        }
        let mut out = Vec::new();
        match &mut c.ctl {
            Ctl::Button { hilite, down } => {
                *hilite = true;
                *down = true;
            }
            Ctl::Popup {
                open, fresh, hover, ..
            } => {
                *open = true;
                *fresh = true;
                *hover = None;
            }
            Ctl::List {
                rows,
                selected,
                start,
            } => {
                let scroll_w = if c.def.style & LIST_SCROLLBAR != 0 {
                    look.part("up_arrow").map_or(0.0, |p| p.corner()[0])
                } else {
                    0.0
                };
                if scroll_w > 0.0 && lx >= rw - scroll_w {
                    // The scroll bar: its arrows a line, its track a page.
                    let arrow_h = look.part("up_arrow").map_or(0.0, |p| p.corner()[1]);
                    let most = rows.len().saturating_sub(visible);
                    *start = if ly < arrow_h {
                        start.saturating_sub(1)
                    } else if ly >= c.def.rect[3] - arrow_h {
                        (*start + 1).min(most)
                    } else if ly < c.def.rect[3] * 0.5 {
                        start.saturating_sub(visible)
                    } else {
                        (*start + visible).min(most)
                    };
                    return out;
                }
                let row = *start + (ly / lh).floor().max(0.0) as usize;
                if row < rows.len() && row < *start + visible {
                    *selected = Some(row);
                    let double = self.last_click.is_some_and(|c| {
                        c.control == k
                            && c.row == row
                            && c.at.elapsed().as_secs_f32() < DOUBLE_CLICK
                    });
                    self.last_click = Some(Click {
                        control: k,
                        row,
                        at: Instant::now(),
                    });
                    out.push(Command {
                        id: c.def.id,
                        notify: if double {
                            Notify::DoubleClick
                        } else {
                            Notify::Click
                        },
                        button: false,
                    });
                }
            }
            _ => {}
        }
        out
    }

    /// The window manager's timers (`WMiTimer_Update`), at `now` with the
    /// mouse at screen `x`, `y`: when the sliders' fires, each slider the
    /// left button is down on is pressed again where the mouse is
    /// (`WMiSlider_HandleTimer`) — paging on until the thumb comes under
    /// the mouse, which then takes it.
    pub fn tick(
        &mut self,
        look: &Look,
        w: f32,
        h: f32,
        x: f32,
        y: f32,
        now: Instant,
    ) -> Vec<Command> {
        if now <= self.timer {
            return Vec::new();
        }
        self.timer = now + Duration::from_secs_f32(SLIDER_REPEAT);
        let at = self.at(w, h);
        let mut out = Vec::new();
        for c in &mut self.controls {
            if matches!(c.ctl, Ctl::Slider { held: true, .. }) && c.enabled {
                let (lx, ly) = (x - at[0] - c.def.rect[0], y - at[1] - c.def.rect[1]);
                out.extend(slider_press(look, &c.def, &mut c.ctl, lx, ly));
            }
        }
        out
    }

    /// The mouse moved (the left button `held` or not).
    pub fn mouse_move(
        &mut self,
        look: &Look,
        w: f32,
        h: f32,
        x: f32,
        y: f32,
        held: bool,
    ) -> Vec<Command> {
        let at = self.at(w, h);
        if let Some((k, rows)) = self.open_menu(look, at) {
            let hit = rows
                .iter()
                .position(|r| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]);
            if let Ctl::Popup { hover, .. } = &mut self.controls[k].ctl {
                *hover = hit;
            }
            return Vec::new();
        }
        let mut out = Vec::new();
        for c in &mut self.controls {
            let inside = c.contains(at, x, y);
            match &mut c.ctl {
                Ctl::Button { hilite, down } if *down && held => *hilite = inside,
                Ctl::Slider {
                    min,
                    max,
                    value,
                    drag: Some(off),
                    ..
                } if held => {
                    let (track, thumb_w) = slider_track(look, c.def.rect[2]);
                    let span = (track[1] - track[0] - thumb_w).max(1.0);
                    let lx = x - at[0] - c.def.rect[0];
                    let v = (*min + ((lx - track[0] + *off) * (*max - *min) as f32 / span) as i32)
                        .clamp(*min, *max);
                    if v != *value {
                        *value = v;
                        out.push(Command {
                            id: c.def.id,
                            notify: Notify::NewPosition,
                            button: false,
                        });
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The left button up at screen `x`, `y`.
    pub fn mouse_up(&mut self, look: &Look, w: f32, h: f32, x: f32, y: f32) -> Vec<Command> {
        let at = self.at(w, h);
        if let Some((k, rows)) = self.open_menu(look, at) {
            let hit = rows
                .iter()
                .position(|r| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]);
            // (Released over the popup just after opening it: the menu
            // stays open for a click.)
            let over_popup = self.controls[k].contains(at, x, y);
            if let Ctl::Popup { fresh, .. } = &mut self.controls[k].ctl {
                if std::mem::take(fresh) && over_popup {
                    return Vec::new();
                }
            }
            return self.close_menu(k, hit);
        }
        let mut out = Vec::new();
        let focus = self.focus;
        for (k, c) in self.controls.iter_mut().enumerate() {
            let inside = c.contains(at, x, y) && c.visible && c.enabled;
            match &mut c.ctl {
                Ctl::Button { hilite, down } => {
                    if *down && inside {
                        out.push(Command {
                            id: c.def.id,
                            notify: Notify::Click,
                            button: true,
                        });
                    }
                    (*hilite, *down) = (false, false);
                }
                Ctl::Slider { drag, held, .. } => (*drag, *held) = (None, false),
                Ctl::Check(on) if inside && focus == Some(k) => {
                    *on = !*on;
                    out.push(Command {
                        id: c.def.id,
                        notify: Notify::Click,
                        button: false,
                    });
                }
                _ => {}
            }
        }
        out
    }

    fn close_menu(&mut self, k: usize, hit: Option<usize>) -> Vec<Command> {
        let id = self.controls[k].def.id;
        let Ctl::Popup {
            items,
            selected,
            open,
            fresh,
            hover,
        } = &mut self.controls[k].ctl
        else {
            return Vec::new();
        };
        *open = false;
        *fresh = false;
        *hover = None;
        match hit {
            Some(i) if i < items.len() => {
                *selected = i;
                vec![Command {
                    id,
                    notify: Notify::Menu(items[i].0),
                    button: false,
                }]
            }
            _ => Vec::new(),
        }
    }

    /// A key (`WMiDialog_HandleKeyEvent` and the focused control's): Enter
    /// clicks the default button, Escape the dialog's Cancel; the arrows and
    /// friends move the focused list's selection or slider.
    pub fn key(&mut self, key: Key) -> Vec<Command> {
        match key {
            Key::Enter => {
                let k = self.controls.iter().position(|c| {
                    c.def.kind == BUTTON
                        && c.def.style & BUTTON_DEFAULT != 0
                        && c.visible
                        && c.enabled
                });
                return k
                    .map(|k| {
                        vec![Command {
                            id: self.controls[k].def.id,
                            notify: Notify::Click,
                            button: false,
                        }]
                    })
                    .unwrap_or_default();
            }
            Key::Escape => {
                return vec![Command {
                    id: CANCEL,
                    notify: Notify::Click,
                    button: false,
                }]
            }
            _ => {}
        }
        let Some(k) = self.focus else {
            return Vec::new();
        };
        let visible = self.visible_rows(k);
        let c = &mut self.controls[k];
        match &mut c.ctl {
            Ctl::List {
                rows,
                selected,
                start,
            } if !rows.is_empty() => {
                let n = rows.len();
                let s = selected.unwrap_or(0);
                // (Nothing selected: -1, so Down lands on the first row.)
                let to = match key {
                    Key::Up => s.saturating_sub(1),
                    Key::Down => selected.map_or(0, |s| (s + 1).min(n - 1)),
                    Key::Home => 0,
                    Key::End => n - 1,
                    Key::PageUp => s.saturating_sub(visible),
                    Key::PageDown => (s + visible).min(n - 1),
                    _ => return Vec::new(),
                };
                *selected = Some(to);
                if to < *start {
                    *start = to;
                } else if to >= *start + visible {
                    *start = to + 1 - visible;
                }
                vec![Command {
                    id: c.def.id,
                    notify: Notify::Click,
                    button: false,
                }]
            }
            Ctl::Slider {
                min, max, value, ..
            } => {
                let page = ((*max - *min) / 10).max(1);
                let to = match key {
                    Key::Left => *value - 1,
                    Key::Right => *value + 1,
                    Key::PageUp => *value - page,
                    Key::PageDown => *value + page,
                    Key::Home => *min,
                    Key::End => *max,
                    _ => return Vec::new(),
                };
                *value = to.clamp(*min, *max);
                vec![Command {
                    id: c.def.id,
                    notify: Notify::NewPosition,
                    button: false,
                }]
            }
            _ => Vec::new(),
        }
    }

    /// The wheel over a list: its rows scroll.
    pub fn wheel(&mut self, w: f32, h: f32, x: f32, y: f32, lines: i32) {
        let at = self.at(w, h);
        let Some(k) = self.under(at, x, y) else {
            return;
        };
        let visible = self.visible_rows(k);
        if let Ctl::List { rows, start, .. } = &mut self.controls[k].ctl {
            let most = rows.len().saturating_sub(visible) as i32;
            *start = (*start as i32 - lines).clamp(0, most.max(0)) as usize;
        }
    }
}
