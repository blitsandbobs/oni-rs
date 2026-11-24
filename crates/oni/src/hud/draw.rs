//! Drawing the HUD: the frame's overlay (messages, subtitles, the
//! objective, the console strip, the rings, the letterbox and fades), the
//! help overlay, and the pieces it is made of — part specs (nine-sliced
//! frames), sprites, the timer and text.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use oni_schema::files;

use super::text::Fonts;
use super::{console, help, text, Hud, Player};
use crate::render::draw::OverlayDraw;
use crate::render::frame;

/// A screen rectangle (left, top, right, bottom) of a texture's whole.
/// A part specification (`PSpc`, `PSrPartSpec_Draw`): a frame cut from a
/// texture into nine — corners kept their size, edges and middle stretched.
#[derive(Clone, Debug)]
pub struct PartSpec {
    texture: PathBuf,
    /// Each slice's texel corners, `[column][row]`: left, top, right, bottom.
    slices: [[[f32; 4]; 3]; 3],
    size: [f32; 2],
}

pub(super) fn rect(texture: Option<PathBuf>, r: [f32; 4], color: [f32; 4]) -> OverlayDraw {
    OverlayDraw {
        texture,
        tris: frame::quad(r),
        color,
        additive: false,
    }
}

/// A sprite `size` big centred on `c` (its top-left on whole pixels, as the
/// original's halving does), upside down if `flip`.
pub(super) fn sprite(
    texture: Option<PathBuf>,
    c: [f32; 2],
    size: [f32; 2],
    flip: bool,
    color: [f32; 4],
) -> OverlayDraw {
    let (l, t) = (
        c[0] - (size[0] * 0.5).floor(),
        c[1] - (size[1] * 0.5).floor(),
    );
    let mut d = rect(texture, [l, t, l + size[0], t + size[1]], color);
    if flip {
        for v in &mut d.tris {
            v[3] = 1.0 - v[3];
        }
    }
    d
}

/// Text segments as glyph cells: a drop shadow a pixel down and right
/// (25 % grey), then the text in its colour.
/// The countdown's text, centred across `center`, its baseline half the
/// plain font's ascent below it (as `ONrGameState_Timer_Display` places it).
pub(super) fn timer_draw(font: &text::Font, s: &str, center: [f32; 2]) -> OverlayDraw {
    let width: i32 = s.chars().filter_map(|c| font.glyph(c)).map(|g| g[3]).sum();
    let mut x = (center[0] - (width / 2) as f32).floor();
    let top = (center[1] + (font.ascending / 2) as f32 - font.ascending as f32).floor();
    let (aw, ah) = (font.atlas_size[0], font.atlas_size[1]);
    let mut tris = Vec::new();
    for ch in s.chars() {
        let Some([gx, gy, gw, adv]) = font.glyph(ch) else {
            continue;
        };
        let (cw, chh) = (gw as f32, font.cell_height() as f32);
        let (u0, v0, u1, v1) = (
            gx as f32 / aw,
            gy as f32 / ah,
            (gx as f32 + cw) / aw,
            (gy as f32 + chh) / ah,
        );
        tris.extend_from_slice(&[
            [x, top, u0, v0],
            [x + cw, top, u1, v0],
            [x + cw, top + chh, u1, v1],
            [x, top, u0, v0],
            [x + cw, top + chh, u1, v1],
            [x, top + chh, u0, v1],
        ]);
        x += adv as f32;
    }
    OverlayDraw {
        texture: Some(font.atlas.clone()),
        tris,
        color: [1.0, 1.0, 1.0, 1.0],
        additive: false,
    }
}

fn text_draws(fonts: &Fonts, laid: &[(text::Segment, f32, String)]) -> Vec<OverlayDraw> {
    let mut out = Vec::new();
    for (shadow, (dx, rgb)) in [(true, (1.0, 0x404040)), (false, (0.0, 0))] {
        for (s, alpha, atlas) in laid {
            let Some(font) = fonts
                .fonts
                .iter()
                .find(|f| f.atlas.display().to_string() == *atlas)
            else {
                continue;
            };
            let color = if shadow { rgb } else { s.color };
            let mut tris = Vec::new();
            let mut x = s.x as f32 + dx;
            let y = s.top as f32 + dx;
            let (aw, ah) = (font.atlas_size[0], font.atlas_size[1]);
            for ch in s.text.chars() {
                let Some([gx, gy, gw, adv]) = font.glyph(ch) else {
                    continue;
                };
                let (cw, chh) = (gw as f32, font.cell_height() as f32);
                let (u0, v0, u1, v1) = (
                    gx as f32 / aw,
                    gy as f32 / ah,
                    (gx as f32 + cw) / aw,
                    (gy as f32 + chh) / ah,
                );
                tris.extend_from_slice(&[
                    [x, y, u0, v0],
                    [x + cw, y, u1, v0],
                    [x + cw, y + chh, u1, v1],
                    [x, y, u0, v0],
                    [x + cw, y + chh, u1, v1],
                    [x, y + chh, u0, v1],
                ]);
                x += adv as f32;
            }
            let rgbf = [
                ((color >> 16) & 0xFF) as f32 / 255.0,
                ((color >> 8) & 0xFF) as f32 / 255.0,
                (color & 0xFF) as f32 / 255.0,
            ];
            out.push(OverlayDraw {
                texture: Some(font.atlas.clone()),
                tris,
                color: [rgbf[0], rgbf[1], rgbf[2], *alpha],
                additive: false,
            });
        }
    }
    out
}

impl PartSpec {
    pub(super) fn from_file(v: Option<&files::PartSpec>, textures: &Path) -> Option<PartSpec> {
        let v = v?;
        let texture = textures.join(format!("{}.png", v.texture));
        let f = File::open(&texture).ok()?;
        let r = png::Decoder::new(BufReader::new(f)).read_info().ok()?;
        let size = [r.info().width as f32, r.info().height as f32];
        let p = |k: &str, i: usize| -> [f32; 2] {
            let points = if k == "tl" { &v.tl } else { &v.br };
            points.get(i).map_or([0.0; 2], |p| p.map(|x| x as f32))
        };
        let mut slices = [[[0.0; 4]; 3]; 3];
        for (c, column) in slices.iter_mut().enumerate() {
            for (r, s) in column.iter_mut().enumerate() {
                let (tl, br) = (p("tl", c * 3 + r), p("br", c * 3 + r));
                *s = [tl[0], tl[1], br[0], br[1]];
            }
        }
        Some(PartSpec {
            texture,
            slices,
            size,
        })
    }

    /// Its top row's height.
    pub fn top_height(&self) -> f32 {
        (self.slices[0][0][3] - self.slices[0][0][1]).abs()
    }

    /// Its top-left part's size (`PSrPartSpec_GetSize(…, PScPart_LeftTop)`).
    pub fn corner(&self) -> [f32; 2] {
        let s = self.slices[0][0];
        [(s[2] - s[0]).abs(), (s[3] - s[1]).abs()]
    }

    /// Its bottom-right part's size (`PScPart_RightBottom`).
    pub fn bottom_right(&self) -> [f32; 2] {
        let s = self.slices[2][2];
        [(s[2] - s[0]).abs(), (s[3] - s[1]).abs()]
    }

    /// Its top-right part's width.
    pub fn right_width(&self) -> f32 {
        let s = self.slices[2][0];
        (s[2] - s[0]).abs()
    }

    /// One slice drawn stretched over `width` × `height` from `at`.
    fn slice(&self, c: usize, r: usize, at: [f32; 2], width: f32, height: f32) -> OverlayDraw {
        let [u0, v0, u1, v1] = self.slices[c][r];
        let [w, h] = self.size;
        OverlayDraw {
            texture: Some(self.texture.clone()),
            tris: frame::uv_quad(
                [at[0], at[1], at[0] + width, at[1] + height],
                [u0 / w, v0 / h, u1 / w, v1 / h],
            ),
            color: [1.0, 1.0, 1.0, 1.0],
            additive: false,
        }
    }

    /// Its top-left part alone (`PScPart_LeftTop`: checkboxes, slider
    /// thumbs, arrows).
    pub fn draw_corner(&self, at: [f32; 2], width: f32, height: f32) -> Vec<OverlayDraw> {
        vec![self.slice(0, 0, at, width, height)]
    }

    /// Its middle part alone (`PScPart_MiddleMiddle`).
    pub fn draw_middle(&self, at: [f32; 2], width: f32, height: f32) -> Vec<OverlayDraw> {
        vec![self.slice(1, 1, at, width, height)]
    }

    /// Its top row (`PScPart_TopRow`: the slider's track): the ends at
    /// their widths, the middle between.
    pub fn draw_top_row(&self, at: [f32; 2], width: f32, height: f32) -> Vec<OverlayDraw> {
        let (lw, rw) = (self.corner()[0], self.right_width());
        let mw = (width - lw - rw).max(0.0);
        vec![
            self.slice(0, 0, at, lw, height),
            self.slice(1, 0, [at[0] + lw, at[1]], mw, height),
            self.slice(2, 0, [at[0] + lw + mw, at[1]], rw, height),
        ]
    }

    /// The frame drawn `width` × `height` from `at`: the corners at their
    /// own size, the middles filling between (the corners' sizes cut down
    /// when the two don't fit, as the original reckons the middles — the
    /// corners themselves still drawn whole).
    pub fn draw(&self, at: [f32; 2], width: f32, height: f32) -> Vec<OverlayDraw> {
        let s = &self.slices;
        let (lw, rw) = (
            (s[0][0][2] - s[0][0][0]).abs(),
            (s[2][0][2] - s[2][0][0]).abs(),
        );
        let (th, bh) = (
            (s[0][0][3] - s[0][0][1]).abs(),
            (s[0][2][3] - s[0][2][1]).abs(),
        );
        let fit = |a: f32, b: f32, total: f32| {
            if a + b > total {
                ((a * a / total).trunc(), (b * b / total).trunc())
            } else {
                (a, b)
            }
        };
        let (l2, r2) = fit(lw, rw, width);
        let (t2, b2) = fit(th, bh, height);
        let (mw, mh) = ((width - (l2 + r2)).max(0.0), (height - (t2 + b2)).max(0.0));
        let xs = [(at[0], lw), (at[0] + lw, mw), (at[0] + lw + mw, rw)];
        let ys = [(at[1], th), (at[1] + th, mh), (at[1] + th + mh, bh)];
        let mut out = Vec::new();
        for (c, &(x, w)) in xs.iter().enumerate() {
            for (r, &(y, h)) in ys.iter().enumerate() {
                if w <= 0.0 || h <= 0.0 {
                    continue;
                }
                out.push(self.slice(c, r, [x, y], w, h));
            }
        }
        out
    }
}

impl Hud {
    /// The frame's overlay, for a screen `w` × `h` (in the HUD's pixels).
    pub fn draw(
        &mut self,
        p: Option<&Player>,
        w: f32,
        h: f32,
        letterboxed: bool,
    ) -> Vec<OverlayDraw> {
        let mut out = Vec::new();
        // The letterbox's bars.
        if self.letterbox > 0.0 {
            let d = self.letterbox * h / 480.0;
            out.push(rect(None, [0.0, 0.0, w, d], [0.0, 0.0, 0.0, 1.0]));
            out.push(rect(None, [0.0, h - d, w, h], [0.0, 0.0, 0.0, 1.0]));
        }
        if let (Some(p), false) = (p, letterboxed) {
            let from = out.len();
            self.rings(&mut out, p, w, h);
            self.help_overlay(&mut out, w, h);
            // (Textures flagged additive add to the frame.)
            for d in &mut out[from..] {
                let stem = d
                    .texture
                    .as_ref()
                    .and_then(|t| t.file_stem())
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                d.additive = self.additive.contains(stem);
            }
        }
        let fade = self.fade_now();
        if let Some(c) = fade.filter(|c| c[3] > 0.0) {
            out.push(rect(None, [0.0, 0.0, w, h], c));
        }
        // The messages (subtitles in their place while any are up), between
        // the rings; not while letterboxed or fading.
        if !letterboxed && self.fade.is_none() {
            let bounds = [148, 0, (w as i32 - 148).max(178), h as i32 - 2];
            let line = self.fonts.best(7).map_or(13, |f| f.line_height());
            let bounds = [
                bounds[0],
                (bounds[3] - line * 10).max(2),
                bounds[2],
                bounds[3],
            ];
            let fonts = self.fonts.clone();
            let area = if self.subtitles.entries.is_empty() {
                &mut self.messages
            } else {
                &mut self.subtitles
            };
            let laid = area.layout(&fonts, bounds, h);
            out.extend(text_draws(&fonts, &laid));
        }
        // The console strip, in the bottom letterbox band.
        let bounds = [2, h as i32 - (h as i32 * 60) / 480, w as i32 - 2, h as i32];
        let fonts = self.fonts.clone();
        let laid = self.console.layout(&fonts, bounds, h);
        out.extend(text_draws(&fonts, &laid));
        // The cutscene inserts, over everything (`OCrCinematic_Draw`): each
        // picture, then its frame 3 pixels out all round.
        for (c, r) in self.cinematics.rects(w, h, self.stretch_portraits) {
            let mut d = rect(Some(c.texture.clone()), r, [1.0, 1.0, 1.0, 1.0]);
            if c.mirror {
                for v in &mut d.tris {
                    v[2] = 1.0 - v[2];
                }
            }
            out.push(d);
            if let Some(b) = &self.border {
                out.extend(b.draw(
                    [r[0] - 3.0, r[1] - 3.0],
                    (r[2] - r[0]).round() + 6.0,
                    (r[3] - r[1]).round() + 6.0,
                ));
            }
        }
        // A data console's text, or the pause screen, over everything.
        let size = |p: &Path| -> Option<[f32; 2]> {
            let r = png::Decoder::new(BufReader::new(File::open(p).ok()?))
                .read_info()
                .ok()?;
            Some([r.info().width as f32, r.info().height as f32])
        };
        if let (Some(open), Some(d)) = (&self.text_console, &self.console_dialog) {
            out.extend(console::draw(
                open,
                d,
                &self.fonts,
                &|n| self.part(n),
                &self.textures,
                &size,
                w,
                h,
            ));
        }
        if let Some(p) = &self.pause {
            out.extend(p.draw(
                &self.pause_data,
                &self.fonts,
                &|n| self.part(n),
                &self.textures,
                &size,
                w,
                h,
            ));
        }
        out
    }

    /// The texture named `name` for a cutscene insert, and its size (None:
    /// no such texture — the original then shows nothing).
    pub fn cinematic_texture(&mut self, name: &str) -> Option<(PathBuf, [f32; 2])> {
        let path = self.texture(name);
        let path = if path.exists() {
            path
        } else {
            // (Names are looked up regardless of case.)
            let want = format!("{}.png", name.to_ascii_lowercase());
            std::fs::read_dir(&self.textures)
                .ok()?
                .flatten()
                .map(|e| e.path())
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.to_ascii_lowercase() == want)
                })?
        };
        let stem = path.file_stem()?.to_str()?.to_string();
        let size = self.size_of(&stem);
        Some((path, size))
    }

    /// The help overlay (`ONiInGameUI_DisplayHelp`), after the rings: each
    /// shown side's texture, then its labels (green, with the drop shadow).
    fn help_overlay(&mut self, out: &mut Vec<OverlayDraw>, w: f32, h: f32) {
        let Some(help) = self.help.clone().filter(|_| self.help_on) else {
            return;
        };
        let (lc, rc) = self.centres(w, h);
        let mut corners = [[0; 2]; 2];
        for (k, (side, c, ring)) in [(&help.left, lc, "left"), (&help.right, rc, "right")]
            .into_iter()
            .enumerate()
        {
            let size = self.size_of(side.texture.as_deref().unwrap_or(ring));
            corners[k] = help::corner(c, side.offset, size);
            if let (true, Some(t)) = (self.show[k], &side.texture) {
                let [l, t0] = corners[k].map(|v| v as f32);
                out.push(rect(
                    Some(self.texture(t)),
                    [l, t0, l + size[0], t0 + size[1]],
                    [1.0, 1.0, 1.0, 1.0],
                ));
            }
        }
        let Some(font) = self.fonts.best(help::TEXT_SIZE).cloned() else {
            return;
        };
        let atlas = font.atlas.display().to_string();
        let laid: Vec<(text::Segment, f32, String)> = help
            .labels
            .iter()
            .filter(|l| self.show[usize::from(l.right)])
            .map(|l| {
                let width = l
                    .text
                    .chars()
                    .filter_map(|c| font.glyph(c))
                    .map(|g| g[3])
                    .sum();
                let [x, top] =
                    help::place(l, corners[usize::from(l.right)], width, font.line_height());
                let seg = text::Segment {
                    text: l.text.clone(),
                    x,
                    top,
                    width,
                    color: help::TEXT_COLOR,
                };
                (seg, 1.0, atlas.clone())
            })
            .collect();
        out.extend(text_draws(&self.fonts, &laid));
    }
}
