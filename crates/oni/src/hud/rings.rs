//! The rings: the health ring and its meters (shield, invisibility,
//! hypos), the weapon ring and its ammunition, the compass, and the arcs
//! they are drawn with.

use std::path::PathBuf;

use glam::Vec3;

use super::sprite;
use super::timer_draw;
use super::{
    el, Hud, Player, DEG, HEALTH_WARN, MAX_AMMO, MAX_CELLS, MAX_HYPOS, MAX_INVISIBILITY, MAX_SHIELD,
};
use crate::angle;
use crate::render::draw::OverlayDraw;

/// A ring texture drawn round a centre: the texture, the centre, and the
/// texture's width (its radius in texels is half that).
#[derive(Clone)]
pub(super) struct Ring {
    pub(super) texture: Option<PathBuf>,
    pub(super) centre: [f32; 2],
    pub(super) width: f32,
}

/// A band of a ring: between two radii, from one angle to another (screen
/// angles, y down), cut into `segments` of which the first `draw` show.
#[derive(Clone, Copy)]
pub(super) struct Band {
    pub(super) outer: f32,
    pub(super) inner: f32,
    pub(super) start: f32,
    pub(super) end: f32,
    pub(super) segments: u32,
    pub(super) draw: u32,
}

impl Band {
    /// The band between two radii (its sweep and pieces still to set).
    pub(super) const fn between(outer: f32, inner: f32) -> Band {
        Band {
            outer,
            inner,
            start: 0.0,
            end: 0.0,
            segments: 1,
            draw: 1,
        }
    }

    /// From angle `start` to `end`.
    pub(super) fn sweep(self, start: f32, end: f32) -> Band {
        Band { start, end, ..self }
    }

    /// Cut into `segments`, the first `draw` of them showing.
    pub(super) fn pieces(self, segments: u32, draw: u32) -> Band {
        Band {
            segments,
            draw,
            ..self
        }
    }
}

/// The weapon ring's outer band (clips, cells), the gun's rounds, and the
/// compass.
const AMMO_BAND: Band = Band::between(64.0, 51.5);
const ROUNDS_BAND: Band = Band::between(44.0, 30.0);
const COMPASS_BAND: Band = Band::between(50.0, 46.0);
/// The health ring's outer band (invisibility, shield, hypos), the hit
/// ring, the health and its boost past full.
const OUTER_BAND: Band = Band::between(63.0, 51.0);
const HIT_BAND: Band = Band::between(37.0, 30.0);
const HEALTH_BAND: Band = Band::between(50.0, 40.0);
const BOOST_BAND: Band = Band::between(55.0, 40.0);

/// A colour of white at alpha `a`.
fn white(a: f32) -> [f32; 4] {
    [1.0, 1.0, 1.0, a]
}

/// The first `draw` of a band's `segments` (`ONiInGameUI_MakeArc`,
/// `_DrawArc`), textured by where it lies on the ring's texture.
pub(super) fn arc(ring: &Ring, b: Band, color: [f32; 4]) -> OverlayDraw {
    let c = ring.centre;
    let half = (ring.width as i32 >> 1).max(1) as f32;
    let (uo, ui) = (b.outer / half, b.inner / half);
    let step = (b.end - b.start) / b.segments as f32;
    let point = |k: u32, r: f32, ur: f32| {
        let th = b.start + k as f32 * step;
        let (s, co) = th.sin_cos();
        [
            co * r + c[0],
            s * r + c[1],
            co * 0.5 * ur + 0.5,
            s * 0.5 * ur + 0.5,
        ]
    };
    let mut tris = Vec::new();
    for k in 0..b.draw.min(b.segments) {
        let (i0, o0, o1, i1) = (
            point(k, b.inner, ui),
            point(k, b.outer, uo),
            point(k + 1, b.outer, uo),
            point(k + 1, b.inner, ui),
        );
        tris.extend_from_slice(&[i0, o0, o1, i0, o1, i1]);
    }
    OverlayDraw {
        texture: ring.texture.clone(),
        tris,
        color,
        additive: false,
    }
}

impl Hud {
    /// The flashing elements' opacity now (`gFlashAlpha`): a pulse each
    /// second that fades fast.
    fn flash_alpha(&mut self) -> f32 {
        if self.new_objective || self.flashing != 0 {
            (-0.03 * ((self.now - self.flash_start) % 60) as f32).exp()
        } else {
            self.flash_start = self.now;
            1.0
        }
    }

    /// An element's opacity: the flash's while it flashes, else full.
    fn flash_of(&self, element: u32, flash: f32) -> f32 {
        if self.flashing & element != 0 {
            flash
        } else {
            1.0
        }
    }

    /// The two rings' centres (`gLeftCenter`, `gRightCenter`): each ring 10
    /// in from its side, on the bottom edge.
    pub(super) fn centres(&mut self, w: f32, h: f32) -> ([f32; 2], [f32; 2]) {
        let left = self.size_of("left");
        let right = self.size_of("right");
        (
            [
                10.0 + (left[0] as i32 / 2) as f32,
                h - (left[1] as i32 / 2) as f32,
            ],
            [
                w - 10.0 - (right[0] as i32 / 2) as f32,
                h - (right[1] as i32 / 2) as f32,
            ],
        )
    }

    /// A ring texture round `centre`.
    fn ring(&mut self, name: &str, centre: [f32; 2]) -> Ring {
        Ring {
            texture: Some(self.texture(name)),
            centre,
            width: self.size_of(name)[0],
        }
    }

    /// The two rings (`ONrInGameUI_Display`).
    pub(super) fn rings(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, w: f32, h: f32) {
        let flash = self.flash_alpha();
        let (lc, rc) = self.centres(w, h);
        if self.show[0] {
            self.weapon_ring(out, p, lc, flash);
        }
        if self.show[1] {
            self.health_ring(out, p, rc, flash);
        }
    }

    /// The left ring: ballistic clips and energy cells, the compass, the
    /// gun's rounds and its icon.
    fn weapon_ring(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, lc: [f32; 2], flash: f32) {
        let filled = self.filled;
        let left = self.size_of("left");
        out.push(sprite(
            Some(self.texture("left")),
            lc,
            left,
            false,
            white(1.0),
        ));
        let ring = self.ring("leftRing", lc);
        let clips = if filled & el::BALLISTIC != 0 {
            MAX_AMMO
        } else {
            p.ammo.min(MAX_AMMO)
        };
        if clips > 0 {
            let b = AMMO_BAND
                .sweep(180.0 * DEG, 270.0 * DEG)
                .pieces(u32::from(MAX_AMMO), u32::from(clips));
            out.push(arc(&ring, b, white(self.flash_of(el::BALLISTIC, flash))));
        }
        let cells = if filled & el::ENERGY != 0 {
            MAX_CELLS
        } else {
            p.cells.min(MAX_CELLS)
        };
        if cells > 0 {
            let b = AMMO_BAND
                .sweep(180.0 * DEG, 90.0 * DEG)
                .pieces(u32::from(MAX_CELLS), u32::from(cells));
            out.push(arc(&ring, b, white(self.flash_of(el::ENERGY, flash))));
        }
        self.compass(out, p, &ring, flash);
        if let Some(g) = &p.gun {
            self.gun_rounds(out, g, lc, flash);
            if let (true, Some(icon)) = (g.in_hand, &g.icon) {
                let a = self.flash_of(el::WEAPON, flash);
                out.push(sprite(
                    Some(self.texture(icon)),
                    lc,
                    [54.0, 54.0],
                    false,
                    white(a),
                ));
            }
        }
    }

    /// The gun's rounds: its empty ring, the full one by the share left.
    fn gun_rounds(&mut self, out: &mut Vec<OverlayDraw>, g: &super::Gun, lc: [f32; 2], flash: f32) {
        let Some(empty) = &g.empty else { return };
        let left = self.size_of("left");
        out.push(sprite(
            Some(self.texture(empty)),
            lc,
            left,
            false,
            white(1.0),
        ));
        let rounds = if self.filled & el::AMMO != 0 {
            g.max
        } else {
            g.rounds
        };
        if let (true, Some(fill)) = (rounds > 0 && g.max > 0, &g.fill) {
            let share = f32::from(rounds) / f32::from(g.max);
            let (s, e) = (15.0 * DEG, 345.0 * DEG);
            let ring = self.ring(fill, lc);
            let b = ROUNDS_BAND.sweep(s, s + (e - s) * share).pieces(24, 24);
            out.push(arc(&ring, b, white(self.flash_of(el::AMMO, flash))));
        }
    }

    /// The right ring: the health, the phase cloak's time, the shield,
    /// hypos, the hit ring, the LSI and the countdown.
    fn health_ring(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, rc: [f32; 2], flash: f32) {
        let filled = self.filled;
        let right = self.size_of("right");
        out.push(sprite(
            Some(self.texture("right")),
            rc,
            right,
            false,
            white(1.0),
        ));
        let ring = self.ring("rightRing", rc);
        self.health_rings(out, p, &ring, flash);
        let invis = if filled & el::INVIS != 0 {
            MAX_INVISIBILITY
        } else {
            p.invisibility
        };
        if invis > 0 {
            let (s, e) = (-2.0 * DEG, -89.0 * DEG);
            let share = (f32::from(invis) / f32::from(MAX_INVISIBILITY)).min(1.0);
            let b = OUTER_BAND.sweep(s, s + (e - s) * share).pieces(8, 8);
            out.push(arc(&ring, b, white(self.flash_of(el::INVIS, flash))));
        }
        self.shield_arcs(out, &ring, flash);
        let hypos = if filled & el::HYPO != 0 {
            MAX_HYPOS
        } else {
            p.hypos.min(MAX_HYPOS)
        };
        // Hypos, one segment each.
        const HYPO_ARCS: [(f32, f32); 6] = [
            (92.0, 103.0),
            (107.0, 118.0),
            (123.0, 133.0),
            (137.0, 148.0),
            (152.0, 163.0),
            (167.0, 179.0),
        ];
        for &(s, e) in HYPO_ARCS.iter().take(usize::from(hypos)) {
            let b = OUTER_BAND.sweep(s * DEG, e * DEG).pieces(1, 1);
            out.push(arc(&ring, b, white(self.flash_of(el::HYPO, flash))));
        }
        self.hit_ring(out, p, &ring, flash);
        if p.lsi {
            // (A third as bright while a countdown runs.)
            let dim = if p.timer_on { 1.0 / 3.0 } else { 1.0 };
            let a = self.flash_of(el::LSI, flash) * dim;
            out.push(sprite(
                Some(self.texture("lsi_icon")),
                rc,
                [54.0, 54.0],
                false,
                white(a),
            ));
        }
        // The countdown (`ONrGameState_Timer_Display`): the default font,
        // bold, white, centred on the ring's middle.
        if let Some(t) = p.timer.as_deref() {
            if let Some(font) = self
                .fonts
                .fonts
                .iter()
                .find(|f| f.size == 7 && f.style == "bold")
                .cloned()
            {
                out.push(timer_draw(&font, t, rc));
            }
        }
    }

    /// The shield, with its shadow.
    fn shield_arcs(&mut self, out: &mut Vec<OverlayDraw>, ring: &Ring, flash: f32) {
        let (s, e) = (2.0 * DEG, 89.0 * DEG);
        let m = self.shield;
        let alpha = white(self.flash_of(el::SHIELD, flash));
        if self.filled & el::SHIELD != 0 {
            out.push(arc(ring, OUTER_BAND.sweep(s, e).pieces(8, 8), alpha));
            return;
        }
        let share = m.value as f32 / f32::from(MAX_SHIELD);
        if m.value > 0 {
            let b = OUTER_BAND
                .sweep(s, s + (e - s) * share.min(1.0))
                .pieces(8, 8);
            out.push(arc(ring, b, alpha));
        }
        if m.fore || m.after {
            let to = (m.shadow / f32::from(MAX_SHIELD)).min(1.0);
            // (As shipped, a flashing shield's shadow takes a garbled
            // opacity: the flash over its own alpha.)
            let a = if self.flashing & el::SHIELD != 0 {
                (((flash * 255.0).powi(2) / 127.0) as u32 & 0xFF) as f32 / 255.0
            } else {
                127.0 / 255.0
            };
            let b = OUTER_BAND
                .sweep(s + (e - s) * share, s + (e - s) * to)
                .pieces(8, 8);
            out.push(arc(ring, b, white(a)));
        }
    }

    /// The hit ring: where the last hits came from.
    fn hit_ring(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, ring: &Ring, flash: f32) {
        const HIT_ARCS: [(f32, f32); 4] =
            [(-45.0, 45.0), (45.0, 135.0), (135.0, 225.0), (225.0, 315.0)];
        for (k, &(s, e)) in HIT_ARCS.iter().enumerate() {
            let a = if self.filled & el::DAMAGE != 0 {
                255
            } else {
                p.hits[k]
            };
            if a > 0 {
                let b = HIT_BAND.sweep(s * DEG, e * DEG).pieces(4, 4);
                let alpha = f32::from(a) / 255.0 * self.flash_of(el::DAMAGE, flash);
                out.push(arc(ring, b, white(alpha)));
            }
        }
    }

    /// The health ring (`ONiInGameUI_DisplayHealth`): the health in its
    /// colour along 270°, past full (a hypo's boost) on an inner ring, the
    /// shadow of where it was, and a throb below 30 %.
    fn health_rings(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, ring: &Ring, flash: f32) {
        let (hs, he) = (180.0 * DEG, -90.0 * DEG);
        let (ss, se) = (-90.0 * DEG, -170.0 * DEG);
        let m = self.health;
        let max = p.max_hp.max(1) as f32;
        // (Start, end, band, and whether it is the health itself or its shadow.)
        let mut arcs: Vec<(f32, f32, Band, bool)> = Vec::new();
        if self.filled & el::HEALTH != 0 {
            arcs.push((hs, he, HEALTH_BAND, true));
            arcs.push((ss, se, BOOST_BAND, true));
        } else {
            let share = m.value as f32 / max;
            let mut boost = 0.0;
            if m.value > 0 {
                arcs.push((hs, hs + (he - hs) * share.min(1.0), HEALTH_BAND, true));
                if share > 1.0 {
                    boost = share.min(p.boosted) - 1.0;
                    arcs.push((ss, ss + (se - ss) * boost, BOOST_BAND, true));
                }
            }
            if m.fore || m.after {
                let shadow = m.shadow / max;
                if share <= 1.0 {
                    arcs.push((
                        hs + share * (he - hs),
                        hs + shadow.min(1.0) * (he - hs),
                        HEALTH_BAND,
                        false,
                    ));
                }
                if shadow > 1.0 {
                    let start = if boost > 0.0 {
                        ss + boost * (se - ss)
                    } else {
                        ss
                    };
                    arcs.push((
                        start,
                        ss + (se - ss) * (shadow.min(p.boosted) - 1.0),
                        BOOST_BAND,
                        false,
                    ));
                }
            }
        }
        let shade = if m.after {
            p.shadow_shade
        } else {
            p.health_shade
        };
        let rgb = [
            ((shade >> 16) & 0xFF) as f32 / 255.0,
            ((shade >> 8) & 0xFF) as f32 / 255.0,
            (shade & 0xFF) as f32 / 255.0,
        ];
        let mut main = 1.0;
        let mut shadow = if m.after { 127.0 / 255.0 } else { 80.0 / 255.0 };
        if self.flashing & el::HEALTH != 0 {
            main *= flash;
            shadow *= flash;
        }
        if !m.fore {
            let low = (p.hp as f32 / max) / (HEALTH_WARN as f32 / 100.0);
            if low < 1.0 {
                let period = 40.0 + low * (140.0 - 40.0);
                let flash_period = 40.0 + low * (75.0 - 40.0);
                let t = (self.now as f32) % period;
                if t < flash_period {
                    let amount =
                        (0.5 + low * (0.3 - 0.5)) * (std::f32::consts::PI * t / flash_period).sin();
                    main *= 1.0 - amount;
                }
            }
        }
        for (s, e, band, is_main) in arcs {
            let color = [rgb[0], rgb[1], rgb[2], if is_main { main } else { shadow }];
            out.push(arc(ring, band.sweep(s, e).pieces(24, 24), color));
        }
    }

    /// The compass (`ONiInGameUI_DisplayRadar`): an arc toward the target,
    /// wide near it and narrow far off, and an arrow if it is well above or
    /// below; the whole ring flashing for an unread objective with none.
    fn compass(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, ring: &Ring, flash: f32) {
        let lc = ring.centre;
        let alpha = if self.new_objective || self.flashing & el::COMPASS != 0 {
            flash
        } else {
            1.0
        };
        let mut to = Vec3::ZERO;
        let sweep = if self.filled & el::COMPASS != 0 {
            Some((0.0, std::f32::consts::TAU))
        } else if let Some(t) = self.target {
            to = t.at - p.feet;
            let d2 = to.length_squared();
            let len = if d2 < t.min_d2 {
                std::f32::consts::PI
            } else if d2 > t.max_d2 {
                20.0 * DEG
            } else {
                std::f32::consts::FRAC_PI_2
                    - std::f32::consts::FRAC_PI_2 * (d2 / t.max_d2.max(1e-6))
            }
            .clamp(20.0 * DEG, std::f32::consts::PI);
            let toward = angle::yaw_of(to);
            let mut a = p.facing - toward;
            a = angle::wrap_pi(a);
            Some((
                a - len + std::f32::consts::FRAC_PI_2 * 3.0,
                a + len + std::f32::consts::FRAC_PI_2 * 3.0,
            ))
        } else if self.new_objective {
            Some((0.0, std::f32::consts::TAU))
        } else {
            None
        };
        if let Some((s, e)) = sweep {
            out.push(arc(
                ring,
                COMPASS_BAND.sweep(s, e).pieces(32, 32),
                white(alpha),
            ));
        }
        let alpha = if self.flashing & el::ARROW != 0 {
            flash
        } else {
            1.0
        };
        let (mut up, down) = match self.target {
            Some(_) => (to.y > 10.0, to.y < -10.0),
            None => (false, false),
        };
        if !down && self.filled & el::ARROW != 0 {
            up = true;
        }
        if up || down {
            let c = [lc[0] + 36.5, lc[1]];
            out.push(sprite(
                Some(self.texture("updn_arrow")),
                c,
                [12.0, 12.0],
                down,
                [1.0, 1.0, 1.0, alpha],
            ));
        }
    }
}
