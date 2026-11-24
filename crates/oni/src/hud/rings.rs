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

/// The first `draw` of an arc's `segments` (`ONiInGameUI_MakeArc`,
/// `_DrawArc`): a band between two radii from one angle to another (screen
/// angles, y down), textured by where it lies on a ring texture `tex_w`
/// wide.
#[allow(clippy::too_many_arguments)]
pub(super) fn arc(
    texture: Option<PathBuf>,
    c: [f32; 2],
    outer: f32,
    inner: f32,
    tex_w: f32,
    start: f32,
    end: f32,
    segments: u32,
    draw: u32,
    color: [f32; 4],
) -> OverlayDraw {
    let half = (tex_w as i32 >> 1).max(1) as f32;
    let (uo, ui) = (outer / half, inner / half);
    let step = (end - start) / segments as f32;
    let point = |k: u32, r: f32, ur: f32| {
        let th = start + k as f32 * step;
        let (s, co) = th.sin_cos();
        [
            co * r + c[0],
            s * r + c[1],
            co * 0.5 * ur + 0.5,
            s * 0.5 * ur + 0.5,
        ]
    };
    let mut tris = Vec::new();
    for k in 0..draw.min(segments) {
        let (i0, o0, o1, i1) = (
            point(k, inner, ui),
            point(k, outer, uo),
            point(k + 1, outer, uo),
            point(k + 1, inner, ui),
        );
        tris.extend_from_slice(&[i0, o0, o1, i0, o1, i1]);
    }
    OverlayDraw {
        texture,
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

    /// The two rings (`ONrInGameUI_Display`).
    pub(super) fn rings(&mut self, out: &mut Vec<OverlayDraw>, p: &Player, w: f32, h: f32) {
        let flash = self.flash_alpha();
        let fl = |m: u32, s: &Self| if s.flashing & m != 0 { flash } else { 1.0 };
        let filled = self.filled;
        let left = self.size_of("left");
        let right = self.size_of("right");
        let (lc, rc) = self.centres(w, h);
        let white = [1.0, 1.0, 1.0, 1.0];
        let lring = Some(self.texture("leftRing"));
        let rring = Some(self.texture("rightRing"));
        let ring_w = self.size_of("leftRing")[0];
        let rring_w = self.size_of("rightRing")[0];
        if self.show[0] {
            out.push(sprite(Some(self.texture("left")), lc, left, false, white));
            // Ballistic clips and energy cells.
            let clips = if filled & el::BALLISTIC != 0 {
                MAX_AMMO
            } else {
                p.ammo.min(MAX_AMMO)
            };
            if clips > 0 {
                out.push(arc(
                    lring.clone(),
                    lc,
                    64.0,
                    51.5,
                    ring_w,
                    180.0 * DEG,
                    270.0 * DEG,
                    u32::from(MAX_AMMO),
                    u32::from(clips),
                    [1.0, 1.0, 1.0, fl(el::BALLISTIC, self)],
                ));
            }
            let cells = if filled & el::ENERGY != 0 {
                MAX_CELLS
            } else {
                p.cells.min(MAX_CELLS)
            };
            if cells > 0 {
                out.push(arc(
                    lring.clone(),
                    lc,
                    64.0,
                    51.5,
                    ring_w,
                    180.0 * DEG,
                    90.0 * DEG,
                    u32::from(MAX_CELLS),
                    u32::from(cells),
                    [1.0, 1.0, 1.0, fl(el::ENERGY, self)],
                ));
            }
            self.compass(out, p, lc, lring.clone(), ring_w, flash);
            // The gun's rounds: its empty ring, the full one by the share left.
            if let Some(g) = &p.gun {
                if let Some(empty) = &g.empty {
                    out.push(sprite(Some(self.texture(empty)), lc, left, false, white));
                    let rounds = if filled & el::AMMO != 0 {
                        g.max
                    } else {
                        g.rounds
                    };
                    if let (true, Some(fill)) = (rounds > 0 && g.max > 0, &g.fill) {
                        let share = f32::from(rounds) / f32::from(g.max);
                        let (s, e) = (15.0 * DEG, 345.0 * DEG);
                        let fw = self.size_of(fill)[0];
                        out.push(arc(
                            Some(self.texture(fill)),
                            lc,
                            44.0,
                            30.0,
                            fw,
                            s,
                            s + (e - s) * share,
                            24,
                            24,
                            [1.0, 1.0, 1.0, fl(el::AMMO, self)],
                        ));
                    }
                }
                if let (true, Some(icon)) = (g.in_hand, &g.icon) {
                    out.push(sprite(
                        Some(self.texture(icon)),
                        lc,
                        [54.0, 54.0],
                        false,
                        [1.0, 1.0, 1.0, fl(el::WEAPON, self)],
                    ));
                }
            }
        }
        if self.show[1] {
            out.push(sprite(Some(self.texture("right")), rc, right, false, white));
            self.health_rings(out, p, rc, rring.clone(), rring_w, flash);
            // The phase cloak's time.
            let invis = if filled & el::INVIS != 0 {
                MAX_INVISIBILITY
            } else {
                p.invisibility
            };
            if invis > 0 {
                let (s, e) = (-2.0 * DEG, -89.0 * DEG);
                let share = (f32::from(invis) / f32::from(MAX_INVISIBILITY)).min(1.0);
                out.push(arc(
                    rring.clone(),
                    rc,
                    63.0,
                    51.0,
                    rring_w,
                    s,
                    s + (e - s) * share,
                    8,
                    8,
                    [1.0, 1.0, 1.0, fl(el::INVIS, self)],
                ));
            }
            // The shield, with its shadow.
            let (s, e) = (2.0 * DEG, 89.0 * DEG);
            let m = self.shield;
            if filled & el::SHIELD != 0 {
                out.push(arc(
                    rring.clone(),
                    rc,
                    63.0,
                    51.0,
                    rring_w,
                    s,
                    e,
                    8,
                    8,
                    [1.0, 1.0, 1.0, fl(el::SHIELD, self)],
                ));
            } else {
                let share = m.value as f32 / f32::from(MAX_SHIELD);
                if m.value > 0 {
                    out.push(arc(
                        rring.clone(),
                        rc,
                        63.0,
                        51.0,
                        rring_w,
                        s,
                        s + (e - s) * share.min(1.0),
                        8,
                        8,
                        [1.0, 1.0, 1.0, fl(el::SHIELD, self)],
                    ));
                }
                if m.fore || m.after {
                    let to = (m.shadow / f32::from(MAX_SHIELD)).min(1.0);
                    // (As shipped, a flashing shield's shadow takes a
                    // garbled opacity: the flash over its own alpha.)
                    let a = if self.flashing & el::SHIELD != 0 {
                        (((flash * 255.0).powi(2) / 127.0) as u32 & 0xFF) as f32 / 255.0
                    } else {
                        127.0 / 255.0
                    };
                    out.push(arc(
                        rring.clone(),
                        rc,
                        63.0,
                        51.0,
                        rring_w,
                        s + (e - s) * share,
                        s + (e - s) * to,
                        8,
                        8,
                        [1.0, 1.0, 1.0, a],
                    ));
                }
            }
            // Hypos, one segment each.
            let hypos = if filled & el::HYPO != 0 {
                MAX_HYPOS
            } else {
                p.hypos.min(MAX_HYPOS)
            };
            const HYPO_ARCS: [(f32, f32); 6] = [
                (92.0, 103.0),
                (107.0, 118.0),
                (123.0, 133.0),
                (137.0, 148.0),
                (152.0, 163.0),
                (167.0, 179.0),
            ];
            for &(s, e) in HYPO_ARCS.iter().take(usize::from(hypos)) {
                out.push(arc(
                    rring.clone(),
                    rc,
                    63.0,
                    51.0,
                    rring_w,
                    s * DEG,
                    e * DEG,
                    1,
                    1,
                    [1.0, 1.0, 1.0, fl(el::HYPO, self)],
                ));
            }
            // The hit ring: where the last hits came from.
            const HIT_ARCS: [(f32, f32); 4] =
                [(-45.0, 45.0), (45.0, 135.0), (135.0, 225.0), (225.0, 315.0)];
            for (k, &(s, e)) in HIT_ARCS.iter().enumerate() {
                let a = if filled & el::DAMAGE != 0 {
                    255
                } else {
                    p.hits[k]
                };
                if a > 0 {
                    out.push(arc(
                        rring.clone(),
                        rc,
                        37.0,
                        30.0,
                        rring_w,
                        s * DEG,
                        e * DEG,
                        4,
                        4,
                        [1.0, 1.0, 1.0, f32::from(a) / 255.0 * fl(el::DAMAGE, self)],
                    ));
                }
            }
            if p.lsi {
                // (A third as bright while a countdown runs.)
                let dim = if p.timer_on { 1.0 / 3.0 } else { 1.0 };
                out.push(sprite(
                    Some(self.texture("lsi_icon")),
                    rc,
                    [54.0, 54.0],
                    false,
                    [1.0, 1.0, 1.0, fl(el::LSI, self) * dim],
                ));
            }
            // The countdown (`ONrGameState_Timer_Display`): the default
            // font, bold, white, centred on the ring's middle.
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
    }

    /// The health ring (`ONiInGameUI_DisplayHealth`): the health in its
    /// colour along 270°, past full (a hypo's boost) on an inner ring, the
    /// shadow of where it was, and a throb below 30 %.
    fn health_rings(
        &mut self,
        out: &mut Vec<OverlayDraw>,
        p: &Player,
        rc: [f32; 2],
        tex: Option<PathBuf>,
        tw: f32,
        flash: f32,
    ) {
        let (hs, he) = (180.0 * DEG, -90.0 * DEG);
        let (ss, se) = (-90.0 * DEG, -170.0 * DEG);
        let m = self.health;
        let max = p.max_hp.max(1) as f32;
        let mut arcs: Vec<(f32, f32, f32, f32, bool)> = Vec::new(); // start, end, outer, inner, main
        if self.filled & el::HEALTH != 0 {
            arcs.push((hs, he, 50.0, 40.0, true));
            arcs.push((ss, se, 55.0, 40.0, true));
        } else {
            let share = m.value as f32 / max;
            let mut boost = 0.0;
            if m.value > 0 {
                arcs.push((hs, hs + (he - hs) * share.min(1.0), 50.0, 40.0, true));
                if share > 1.0 {
                    boost = share.min(p.boosted) - 1.0;
                    arcs.push((ss, ss + (se - ss) * boost, 55.0, 40.0, true));
                }
            }
            if m.fore || m.after {
                let shadow = m.shadow / max;
                if share <= 1.0 {
                    arcs.push((
                        hs + share * (he - hs),
                        hs + shadow.min(1.0) * (he - hs),
                        50.0,
                        40.0,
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
                        55.0,
                        40.0,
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
        for (s, e, o, i, is_main) in arcs {
            out.push(arc(
                tex.clone(),
                rc,
                o,
                i,
                tw,
                s,
                e,
                24,
                24,
                [rgb[0], rgb[1], rgb[2], if is_main { main } else { shadow }],
            ));
        }
    }

    /// The compass (`ONiInGameUI_DisplayRadar`): an arc toward the target,
    /// wide near it and narrow far off, and an arrow if it is well above or
    /// below; the whole ring flashing for an unread objective with none.
    fn compass(
        &mut self,
        out: &mut Vec<OverlayDraw>,
        p: &Player,
        lc: [f32; 2],
        tex: Option<PathBuf>,
        tw: f32,
        flash: f32,
    ) {
        let alpha = if self.new_objective || self.flashing & el::COMPASS != 0 {
            flash
        } else {
            1.0
        };
        let mut to = Vec3::ZERO;
        let ring = if self.filled & el::COMPASS != 0 {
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
        if let Some((s, e)) = ring {
            out.push(arc(
                tex,
                lc,
                50.0,
                46.0,
                tw,
                s,
                e,
                32,
                32,
                [1.0, 1.0, 1.0, alpha],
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
