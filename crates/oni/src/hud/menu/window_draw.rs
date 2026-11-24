//! Drawing a menu dialog: each control in its skin, sliders, scroll bars,
//! strings fitted to their area.

use std::collections::BTreeSet;

use super::{
    Command, Control, Ctl, FontDef, ItemDef, Look, Notify, Window, BOX, BOX_TITLE, BUTTON_DEFAULT,
    CHECKBOX_GAP, CHECKBOX_TITLE, GRAY50, LIST_SCROLLBAR, LIST_TEXT_X, MENU_LEFT, PICTURE,
    PICTURE_SCALE, TEXT, TEXT_HCENTER, TEXT_HRIGHT, TEXT_VCENTER,
};
use crate::hud::console::{glyphs, rgba};
use crate::hud::rect;
use crate::hud::text::Layout;
use crate::hud::text::{self, Align};
use crate::render::draw::OverlayDraw;

/// A slider pressed at `lx`, `ly` in it (`WMiSlider_HandleMouseEvent`,
/// `WMcMessage_LMouseDown`): on the thumb (not yet held), the thumb taken;
/// else left of it (to its first pixel) a page less, right of it (from its
/// last) a page more — a tenth of the range, at least one — reported.
pub(super) fn slider_press(
    look: &Look,
    def: &ItemDef,
    ctl: &mut Ctl,
    lx: f32,
    ly: f32,
) -> Option<Command> {
    let Ctl::Slider {
        min,
        max,
        value,
        drag,
        ..
    } = ctl
    else {
        return None;
    };
    let [_, _, rw, rh] = def.rect;
    let (track, thumb_w) = slider_track(look, rw);
    let thumb_h = look.part("sl_thumb").map_or(0.0, |p| p.corner()[1]);
    let span = (track[1] - track[0] - thumb_w).max(1.0);
    let thumb = track[0] + ((*value - *min) as f32 * span / (*max - *min).max(1) as f32).floor();
    let thumb_top = ((rh - thumb_h) / 2.0).floor();
    let in_thumb =
        lx >= thumb && lx < thumb + thumb_w && ly >= thumb_top && ly < thumb_top + thumb_h;
    let in_height = ly >= 0.0 && ly < rh;
    let page = ((*max - *min) / 10).max(1);
    let step = if in_thumb && drag.is_none() {
        *drag = Some(thumb - lx);
        0
    } else if in_height && lx >= 0.0 && lx < thumb + 1.0 {
        -page
    } else if in_height && lx >= thumb + thumb_w - 1.0 && lx < rw {
        page
    } else {
        0
    };
    if step == 0 {
        return None;
    }
    *value = (*value + step).clamp(*min, *max);
    Some(Command {
        id: def.id,
        notify: Notify::NewPosition,
        button: false,
    })
}

/// A slider's track (its run between the track's end caps, within the
/// slider) and its thumb's width (`WMiSlider_GetTrackBounds`).
pub(super) fn slider_track(look: &Look, width: f32) -> ([f32; 2], f32) {
    let (l, r) = look
        .part("sl_track")
        .map_or((0.0, 0.0), |p| (p.corner()[0], p.right_width()));
    let thumb = look.part("sl_thumb").map_or(0.0, |p| p.corner()[0]);
    ([l, width - r], thumb)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Halign {
    Left,
    Center,
    Right,
}

/// A dialog being drawn: the look it is drawn in, and the draws so far.
struct Canvas<'a> {
    look: &'a Look,
    out: Vec<OverlayDraw>,
}

impl Canvas<'_> {
    /// Part `key` stretched over `w` × `h` at `at` (nothing if the look has
    /// no such part).
    fn part(&mut self, key: &str, at: [f32; 2], w: f32, h: f32) {
        if let Some(p) = self.look.part(key) {
            self.out.extend(p.draw(at, w, h));
        }
    }

    /// A string in an area (`DCrDraw_String`): wrapped to its width, placed
    /// as asked, centred top to bottom if `vcenter`.
    fn string(
        &mut self,
        f: FontDef,
        shade: u32,
        s: &str,
        area: [f32; 4],
        h: Halign,
        vcenter: bool,
    ) {
        let Some(font) = self.look.font(f) else {
            return;
        };
        let [x, y, w, ah] = area;
        let bounds = [
            x as i32,
            y as i32,
            (x + w) as i32,
            (y + ah.max(1000.0)) as i32,
        ];
        let align = if h == Halign::Center {
            Align::Center
        } else {
            Align::Left
        };
        let segments = text::format(
            font,
            &self.look.fonts.breaking,
            s,
            &Layout {
                bounds,
                left: x as i32,
                top: y as i32,
                align,
                formatting: false,
                color: shade & 0xFF_FFFF,
            },
        );
        let lines = segments
            .iter()
            .map(|s| s.top)
            .collect::<BTreeSet<_>>()
            .len()
            .max(1) as f32;
        let used = lines * font.line_height().max(1) as f32 - font.leading as f32;
        let dy = if vcenter {
            ((ah - used) / 2.0).floor()
        } else {
            0.0
        };
        for seg in &segments {
            let dx = if h == Halign::Right {
                (w - seg.width as f32).floor()
            } else {
                0.0
            };
            self.out.push(OverlayDraw {
                texture: Some(font.atlas.clone()),
                tris: glyphs(font, &seg.text, seg.x as f32 + dx, seg.top as f32 + dy),
                color: rgba(shade),
                additive: false,
            });
        }
    }

    /// A vertical scroll bar (`WMiScrollbar_Paint`): its arrows at the ends,
    /// the track between, the thumb where the first row showing puts it.
    fn scrollbar(&mut self, r: [f32; 4], start: usize, rows: usize, visible: usize) {
        let look = self.look;
        let [x, y, w, h] = r;
        let (up, dn) = (look.part("up_arrow"), look.part("dn_arrow"));
        let ah = up.as_ref().map_or(0.0, |p| p.corner()[1]);
        self.part("sb_v_track", [x, y + ah], w, (h - 2.0 * ah).max(0.0));
        if let Some(p) = up {
            self.out.extend(p.draw_corner([x, y], w, ah));
        }
        if let Some(p) = dn {
            self.out.extend(p.draw_corner([x, y + h - ah], w, ah));
        }
        if rows > visible {
            if let Some(p) = look.part("sb_thumb") {
                let th = p.corner()[1].max(1.0);
                let span = (h - 2.0 * ah - th).max(0.0);
                let t = y + ah + (start as f32 / (rows - visible) as f32 * span).floor();
                self.out.extend(p.draw([x, t], w, th));
            }
        }
    }

    /// A picture: its texture's texels from the top left, as many as show
    /// (or stretched over the control, if it scales).
    fn picture(&mut self, c: &Control, r: [f32; 4]) {
        let (path, size) = self.look.texture(&c.def.title);
        let Some([tw, th]) = size else { return };
        let [_, _, rw, rh] = r;
        let (dw, dh) = if c.def.style & PICTURE_SCALE != 0 {
            (rw, rh)
        } else {
            (rw.min(tw), rh.min(th))
        };
        let (u, v) = (dw / tw, dh / th);
        let mut d = rect(Some(path), [r[0], r[1], r[0] + dw, r[1] + dh], [1.0; 4]);
        for t in &mut d.tris {
            t[2] *= u;
            t[3] *= v;
        }
        self.out.push(d);
    }

    /// A group box: its outline, and its title over the outline's top edge.
    fn group_box(&mut self, c: &Control, r: [f32; 4], shade: u32) {
        let look = self.look;
        let [_, _, rw, rh] = r;
        let lh = look.line_height(c.def.font);
        let titled = c.def.style & BOX_TITLE != 0;
        let dy = if titled { (lh / 2.0).floor() } else { 0.0 };
        self.part("outline", [r[0], r[1] + dy], rw, rh - dy);
        if titled {
            let tw = look.width(c.def.font, &c.def.title);
            if let Some(p) = look.part("background") {
                self.out.extend(p.draw_middle([r[0] + 5.0, r[1]], tw, lh));
            }
            let area = [r[0] + 5.0, r[1], tw + 1.0, lh];
            self.string(c.def.font, shade, &c.def.title, area, Halign::Left, true);
        }
    }

    /// A text label, aligned as its style says.
    fn text(&mut self, c: &Control, r: [f32; 4], shade: u32) {
        let h = if c.def.style & TEXT_HCENTER != 0 {
            Halign::Center
        } else if c.def.style & TEXT_HRIGHT != 0 {
            Halign::Right
        } else {
            Halign::Left
        };
        let vcenter = c.def.style & TEXT_VCENTER != 0;
        self.string(c.def.font, shade, &c.def.title, r, h, vcenter);
    }

    /// A button: lit while pressed, else the default's or the plain frame;
    /// its title centred.
    fn button(&mut self, c: &Control, r: [f32; 4], shade: u32, hilite: bool) {
        let key = if hilite {
            "button_on"
        } else if c.def.style & BUTTON_DEFAULT != 0 {
            "default_button"
        } else {
            "button_off"
        };
        self.part(key, [r[0], r[1]], r[2], r[3]);
        self.string(c.def.font, shade, &c.def.title, r, Halign::Center, true);
    }

    /// A check box: the box centred top to bottom, its title after it.
    fn checkbox(&mut self, c: &Control, r: [f32; 4], shade: u32, on: bool) {
        let [_, _, rw, rh] = r;
        let p = self
            .look
            .part(if on { "checkbox_on" } else { "checkbox_off" });
        let [pw, ph] = p.as_ref().map_or([0.0; 2], |p| p.corner());
        if let Some(p) = p {
            self.out
                .extend(p.draw_corner([r[0], r[1] + ((rh - ph) / 2.0).floor()], pw, ph));
        }
        if c.def.style & CHECKBOX_TITLE != 0 {
            let x = r[0] + pw + CHECKBOX_GAP;
            let area = [x, r[1], (rw - pw - CHECKBOX_GAP).max(0.0), rh];
            self.string(c.def.font, shade, &c.def.title, area, Halign::Left, true);
        }
    }

    /// A slider: its track, and the thumb where the value puts it.
    fn slider(&mut self, r: [f32; 4], min: i32, max: i32, value: i32) {
        let look = self.look;
        let [_, _, rw, rh] = r;
        let (track, thumb_w) = slider_track(look, rw);
        if let Some(p) = look.part("sl_track") {
            let th = p.corner()[1];
            self.out
                .extend(p.draw_top_row([r[0], r[1] + ((rh - th) / 2.0).floor()], rw, th));
        }
        if let Some(p) = look.part("sl_thumb") {
            let [tw, th] = p.corner();
            let span = (track[1] - track[0] - thumb_w).max(1.0);
            let x =
                r[0] + track[0] + ((value - min) as f32 * span / (max - min).max(1) as f32).floor();
            self.out
                .extend(p.draw_corner([x, r[1] + ((rh - th) / 2.0).floor()], tw, th));
        }
    }

    /// A progress bar (`WMiProgressBar_Paint`): the track over the whole;
    /// the fill inside its edges, as wide as the percent, at least its two
    /// ends' width (none while disabled).
    fn progress(&mut self, r: [f32; 4], percent: u32, enabled: bool) {
        let look = self.look;
        let [_, _, rw, rh] = r;
        let Some(p) = look.part("progressbar_track") else {
            return;
        };
        self.out.extend(p.draw([r[0], r[1]], rw, rh));
        if enabled && percent > 0 {
            let ([lw, lh], [bw, bh]) = (p.corner(), p.bottom_right());
            let (iw, ih) = (rw - (lw + bw) + 2.0, rh - (lh + bh) + 2.0);
            let fw = (percent as f32 * iw / 100.0).floor().max(lw + bw);
            self.part(
                "progressbar_fill",
                [r[0] + lw - 1.0, r[1] + lh - 1.0],
                fw,
                ih,
            );
        }
    }

    /// A popup's button: its frame and the item picked, on one line, cut
    /// before the arrow (the original wraps a title too long for it).
    fn popup(&mut self, c: &Control, r: [f32; 4], shade: u32, title: &str) {
        let look = self.look;
        let [_, _, rw, rh] = r;
        let p = look.part("popup_menu");
        let lw = p.as_ref().map_or(0.0, |p| p.corner()[0]);
        if let Some(p) = p {
            self.out.extend(p.draw([r[0], r[1]], rw, rh));
        }
        let room =
            (rw - 2.0 - lw - look.part("popup_menu").map_or(0.0, |p| p.right_width())).max(0.0);
        let title = fit(look, c.def.font, title, room);
        let area = [r[0] + 2.0 + lw, r[1], room + 1000.0, rh];
        self.string(c.def.font, shade, &title, area, Halign::Left, true);
    }
}

/// As much of `s` as fits `width` in a font (whole characters).
fn fit(look: &Look, f: FontDef, s: &str, width: f32) -> String {
    let mut out = s.to_string();
    while !out.is_empty() && look.width(f, &out) > width {
        out.pop();
    }
    out.trim_end().to_string()
}

impl Window {
    /// The dialog over a `w` × `h` screen: its controls back to front
    /// (`WMiWindow_Draw`), an open popup menu over all.
    pub fn draw(&self, look: &Look, w: f32, h: f32) -> Vec<OverlayDraw> {
        let at = self.at(w, h);
        let mut cv = Canvas {
            look,
            out: Vec::new(),
        };
        for (k, c) in self.controls.iter().enumerate().rev() {
            if !c.visible {
                continue;
            }
            let [rx, ry, rw, rh] = c.def.rect;
            let r = [at[0] + rx, at[1] + ry, rw, rh];
            let shade = if c.enabled { c.def.font.shade } else { GRAY50 };
            match (&c.ctl, c.def.kind) {
                (_, PICTURE) => cv.picture(c, r),
                (_, BOX) => cv.group_box(c, r, shade),
                (_, TEXT) => cv.text(c, r, shade),
                (Ctl::Button { hilite, .. }, _) => cv.button(c, r, shade, *hilite),
                (Ctl::Check(on), _) => cv.checkbox(c, r, shade, *on),
                (
                    Ctl::Slider {
                        min, max, value, ..
                    },
                    _,
                ) => cv.slider(r, *min, *max, *value),
                (Ctl::Progress(percent), _) => cv.progress(r, *percent, c.enabled),
                (
                    Ctl::Popup {
                        items, selected, ..
                    },
                    _,
                ) => {
                    let title = items.get(*selected).map_or("", |(_, s)| s.as_str());
                    cv.popup(c, r, shade, title);
                }
                (Ctl::List { .. }, _) => self.draw_list(&mut cv, k, r, shade),
                _ => {}
            }
        }
        self.draw_open_menu(&mut cv, at);
        cv.out
    }

    /// List box `k`: the rows showing (the selected one lit, brighter while
    /// the list has the focus), and its scroll bar.
    fn draw_list(&self, cv: &mut Canvas, k: usize, r: [f32; 4], shade: u32) {
        let c = &self.controls[k];
        let Ctl::List {
            rows,
            selected,
            start,
        } = &c.ctl
        else {
            return;
        };
        let look = cv.look;
        let [_, _, rw, rh] = r;
        let lh = self.line.get(&k).copied().unwrap_or(14.0);
        let scroll = c.def.style & LIST_SCROLLBAR != 0;
        let sw = if scroll {
            look.part("up_arrow").map_or(0.0, |p| p.corner()[0])
        } else {
            0.0
        };
        let item_w = if scroll { rw - (sw - 1.0) } else { rw };
        let visible = self.visible_rows(k);
        let focused = self.focus == Some(k);
        for (n, (text, _)) in rows.iter().enumerate().skip(*start).take(visible) {
            let y = r[1] + (n - start) as f32 * lh;
            if *selected == Some(n) && c.enabled {
                cv.part(
                    if focused { "hilite" } else { "background" },
                    [r[0], y],
                    item_w,
                    lh,
                );
            }
            let area = [r[0] + LIST_TEXT_X, y, item_w - LIST_TEXT_X, lh];
            cv.string(c.def.font, shade, text, area, Halign::Left, false);
        }
        if scroll {
            let bar = [r[0] + rw - sw + 1.0, r[1] - 1.0, sw, rh + 2.0];
            cv.scrollbar(bar, *start, rows.len(), visible);
        }
    }

    /// An open popup menu (`WMiMenu_Paint`): the background, the item under
    /// the mouse lit, the items' strings.
    fn draw_open_menu(&self, cv: &mut Canvas, at: [f32; 2]) {
        let look = cv.look;
        let Some((k, rows)) = self.open_menu(look, at) else {
            return;
        };
        let c = &self.controls[k];
        let (Ctl::Popup { items, hover, .. }, Some(first)) = (&c.ctl, rows.first()) else {
            return;
        };
        let [bw, bh] = look.part("background").map_or([0.0; 2], |p| p.corner());
        let total = rows.len() as f32 * first[3] + 2.0 * bh;
        cv.part("background", [first[0], first[1] - bh], first[2], total);
        for (i, row) in rows.iter().enumerate() {
            if *hover == Some(i) {
                cv.part("hilite", [row[0] + bw, row[1]], row[2] - 2.0 * bw, row[3]);
            }
            let area = [row[0] + bw + MENU_LEFT, row[1], row[2], row[3]];
            cv.string(
                c.def.font,
                c.def.font.shade,
                &items[i].1,
                area,
                Halign::Left,
                false,
            );
        }
    }
}
