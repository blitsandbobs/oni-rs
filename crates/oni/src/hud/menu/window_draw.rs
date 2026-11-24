//! Drawing a menu dialog: each control in its skin, sliders, scroll bars,
//! strings fitted to their area.

use std::collections::BTreeSet;

use super::{
    Command, Ctl, FontDef, ItemDef, Look, Notify, Window, BOX, BOX_TITLE, BUTTON_DEFAULT,
    CHECKBOX_GAP, CHECKBOX_TITLE, GRAY50, LIST_SCROLLBAR, LIST_TEXT_X, MENU_LEFT, PICTURE,
    PICTURE_SCALE, TEXT, TEXT_HCENTER, TEXT_HRIGHT, TEXT_VCENTER,
};
use crate::hud::console::{glyphs, rgba};
use crate::hud::rect;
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

/// A vertical scroll bar (`WMiScrollbar_Paint`): its arrows at the ends,
/// the track between, the thumb where the first row showing puts it.
fn scrollbar(
    out: &mut Vec<OverlayDraw>,
    look: &Look,
    r: [f32; 4],
    start: usize,
    rows: usize,
    visible: usize,
) {
    let [x, y, w, h] = r;
    let (up, dn) = (look.part("up_arrow"), look.part("dn_arrow"));
    let ah = up.as_ref().map_or(0.0, |p| p.corner()[1]);
    if let Some(p) = look.part("sb_v_track") {
        out.extend(p.draw([x, y + ah], w, (h - 2.0 * ah).max(0.0)));
    }
    if let Some(p) = up {
        out.extend(p.draw_corner([x, y], w, ah));
    }
    if let Some(p) = dn {
        out.extend(p.draw_corner([x, y + h - ah], w, ah));
    }
    if rows > visible {
        if let Some(p) = look.part("sb_thumb") {
            let th = p.corner()[1].max(1.0);
            let span = (h - 2.0 * ah - th).max(0.0);
            let t = y + ah + (start as f32 / (rows - visible) as f32 * span).floor();
            out.extend(p.draw([x, t], w, th));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Halign {
    Left,
    Center,
    Right,
}

/// A string in an area (`DCrDraw_String`): wrapped to its width, placed as
/// asked, centred top to bottom if `vcenter`.
#[allow(clippy::too_many_arguments)]
fn string(
    out: &mut Vec<OverlayDraw>,
    look: &Look,
    f: FontDef,
    shade: u32,
    s: &str,
    area: [f32; 4],
    h: Halign,
    vcenter: bool,
) {
    let Some(font) = look.font(f) else { return };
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
        &look.fonts.breaking,
        s,
        bounds,
        x as i32,
        y as i32,
        align,
        false,
        shade & 0xFF_FFFF,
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
        out.push(OverlayDraw {
            texture: Some(font.atlas.clone()),
            tris: glyphs(font, &seg.text, seg.x as f32 + dx, seg.top as f32 + dy),
            color: rgba(shade),
            additive: false,
        });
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
        let mut out = Vec::new();
        for (k, c) in self.controls.iter().enumerate().rev() {
            if !c.visible {
                continue;
            }
            let [rx, ry, rw, rh] = c.def.rect;
            let r = [at[0] + rx, at[1] + ry, rw, rh];
            let shade = if c.enabled { c.def.font.shade } else { GRAY50 };
            match (&c.ctl, c.def.kind) {
                (_, PICTURE) => {
                    let (path, size) = look.texture(&c.def.title);
                    if let Some([tw, th]) = size {
                        let (dw, dh) = if c.def.style & PICTURE_SCALE != 0 {
                            (rw, rh)
                        } else {
                            (rw.min(tw), rh.min(th))
                        };
                        // (Its texels from the top left, as many as show.)
                        let (u, v) = (dw / tw, dh / th);
                        let mut d = rect(Some(path), [r[0], r[1], r[0] + dw, r[1] + dh], [1.0; 4]);
                        for t in &mut d.tris {
                            t[2] *= u;
                            t[3] *= v;
                        }
                        out.push(d);
                    }
                }
                (_, BOX) => {
                    let lh = look.line_height(c.def.font);
                    let titled = c.def.style & BOX_TITLE != 0;
                    let dy = if titled { (lh / 2.0).floor() } else { 0.0 };
                    if let Some(p) = look.part("outline") {
                        out.extend(p.draw([r[0], r[1] + dy], rw, rh - dy));
                    }
                    if titled {
                        let tw = look.width(c.def.font, &c.def.title);
                        if let Some(p) = look.part("background") {
                            out.extend(p.draw_middle([r[0] + 5.0, r[1]], tw, lh));
                        }
                        string(
                            &mut out,
                            look,
                            c.def.font,
                            shade,
                            &c.def.title,
                            [r[0] + 5.0, r[1], tw + 1.0, lh],
                            Halign::Left,
                            true,
                        );
                    }
                }
                (_, TEXT) => {
                    let h = if c.def.style & TEXT_HCENTER != 0 {
                        Halign::Center
                    } else if c.def.style & TEXT_HRIGHT != 0 {
                        Halign::Right
                    } else {
                        Halign::Left
                    };
                    string(
                        &mut out,
                        look,
                        c.def.font,
                        shade,
                        &c.def.title,
                        r,
                        h,
                        c.def.style & TEXT_VCENTER != 0,
                    );
                }
                (Ctl::Button { hilite, .. }, _) => {
                    let key = if *hilite {
                        "button_on"
                    } else if c.def.style & BUTTON_DEFAULT != 0 {
                        "default_button"
                    } else {
                        "button_off"
                    };
                    if let Some(p) = look.part(key) {
                        out.extend(p.draw([r[0], r[1]], rw, rh));
                    }
                    string(
                        &mut out,
                        look,
                        c.def.font,
                        shade,
                        &c.def.title,
                        r,
                        Halign::Center,
                        true,
                    );
                }
                (Ctl::Check(on), _) => {
                    let p = look.part(if *on { "checkbox_on" } else { "checkbox_off" });
                    let [pw, ph] = p.as_ref().map_or([0.0; 2], |p| p.corner());
                    if let Some(p) = p {
                        out.extend(p.draw_corner([r[0], r[1] + ((rh - ph) / 2.0).floor()], pw, ph));
                    }
                    if c.def.style & CHECKBOX_TITLE != 0 {
                        let x = r[0] + pw + CHECKBOX_GAP;
                        string(
                            &mut out,
                            look,
                            c.def.font,
                            shade,
                            &c.def.title,
                            [x, r[1], (rw - pw - CHECKBOX_GAP).max(0.0), rh],
                            Halign::Left,
                            true,
                        );
                    }
                }
                (
                    Ctl::Slider {
                        min, max, value, ..
                    },
                    _,
                ) => {
                    let (track, thumb_w) = slider_track(look, rw);
                    if let Some(p) = look.part("sl_track") {
                        let th = p.corner()[1];
                        out.extend(p.draw_top_row(
                            [r[0], r[1] + ((rh - th) / 2.0).floor()],
                            rw,
                            th,
                        ));
                    }
                    if let Some(p) = look.part("sl_thumb") {
                        let [tw, th] = p.corner();
                        let span = (track[1] - track[0] - thumb_w).max(1.0);
                        let x = r[0]
                            + track[0]
                            + ((*value - *min) as f32 * span / (*max - *min).max(1) as f32).floor();
                        out.extend(p.draw_corner([x, r[1] + ((rh - th) / 2.0).floor()], tw, th));
                    }
                }
                // (`WMiProgressBar_Paint`: the track over the whole; the
                // fill inside its edges, as wide as the percent, at least
                // its two ends' width.)
                (Ctl::Progress(percent), _) => {
                    if let Some(p) = look.part("progressbar_track") {
                        out.extend(p.draw([r[0], r[1]], rw, rh));
                        if c.enabled && *percent > 0 {
                            let ([lw, lh], [bw, bh]) = (p.corner(), p.bottom_right());
                            let (iw, ih) = (rw - (lw + bw) + 2.0, rh - (lh + bh) + 2.0);
                            let fw = (*percent as f32 * iw / 100.0).floor().max(lw + bw);
                            if let Some(f) = look.part("progressbar_fill") {
                                out.extend(f.draw([r[0] + lw - 1.0, r[1] + lh - 1.0], fw, ih));
                            }
                        }
                    }
                }
                (
                    Ctl::Popup {
                        items, selected, ..
                    },
                    _,
                ) => {
                    let p = look.part("popup_menu");
                    let lw = p.as_ref().map_or(0.0, |p| p.corner()[0]);
                    if let Some(p) = p {
                        out.extend(p.draw([r[0], r[1]], rw, rh));
                    }
                    let title = items.get(*selected).map_or("", |(_, s)| s.as_str());
                    // (On one line, cut before the arrow: the original
                    // wraps a title too long for it.)
                    let room =
                        (rw - 2.0 - lw - look.part("popup_menu").map_or(0.0, |p| p.right_width()))
                            .max(0.0);
                    let title = fit(look, c.def.font, title, room);
                    string(
                        &mut out,
                        look,
                        c.def.font,
                        shade,
                        &title,
                        [r[0] + 2.0 + lw, r[1], room + 1000.0, rh],
                        Halign::Left,
                        true,
                    );
                }
                (
                    Ctl::List {
                        rows,
                        selected,
                        start,
                    },
                    _,
                ) => {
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
                            if let Some(p) =
                                look.part(if focused { "hilite" } else { "background" })
                            {
                                out.extend(p.draw([r[0], y], item_w, lh));
                            }
                        }
                        string(
                            &mut out,
                            look,
                            c.def.font,
                            shade,
                            text,
                            [r[0] + LIST_TEXT_X, y, item_w - LIST_TEXT_X, lh],
                            Halign::Left,
                            false,
                        );
                    }
                    if scroll {
                        scrollbar(
                            &mut out,
                            look,
                            [r[0] + rw - sw + 1.0, r[1] - 1.0, sw, rh + 2.0],
                            *start,
                            rows.len(),
                            visible,
                        );
                    }
                }
                _ => {}
            }
        }
        // An open popup menu (`WMiMenu_Paint`): the background, the item
        // under the mouse lit, the items' strings.
        if let Some((k, rows)) = self.open_menu(look, at) {
            let c = &self.controls[k];
            if let (Ctl::Popup { items, hover, .. }, Some(first)) = (&c.ctl, rows.first()) {
                let [bw, bh] = look.part("background").map_or([0.0; 2], |p| p.corner());
                let total = rows.len() as f32 * first[3] + 2.0 * bh;
                if let Some(p) = look.part("background") {
                    out.extend(p.draw([first[0], first[1] - bh], first[2], total));
                }
                for (i, row) in rows.iter().enumerate() {
                    if *hover == Some(i) {
                        if let Some(p) = look.part("hilite") {
                            out.extend(p.draw([row[0] + bw, row[1]], row[2] - 2.0 * bw, row[3]));
                        }
                    }
                    string(
                        &mut out,
                        look,
                        c.def.font,
                        c.def.font.shade,
                        &items[i].1,
                        [row[0] + bw + MENU_LEFT, row[1], row[2], row[3]],
                        Halign::Left,
                        false,
                    );
                }
            }
        }
        out
    }
}
