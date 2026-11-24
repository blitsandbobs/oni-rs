//! Dodging dangers: projectiles, explosions and the like.

use glam::Vec3;

use super::scan::Rng;
use super::{Agent, Ctx, Flat, Goal, COMBAT_PERIOD, SHOOT};
use crate::angle;
use crate::world::quads::flag;

/// Which way to dodge a danger (`AI2iManeuver_MakeDodgeFromDanger`): straight
/// away from it, or — within 10, a direct hit — square to its incoming path,
/// to the side with room (either at random when both or neither have).
/// `danger` runs from the body toward it. Also says whether it was direct.
fn dodge_heading(
    danger: Vec3,
    incoming: Vec3,
    pelvis: Vec3,
    rng: &mut Rng,
    cx: &Ctx,
) -> (Vec3, bool) {
    let danger = danger.with_y_zero();
    if danger.length() >= 10.0 {
        return (-danger.normalize_or(Vec3::X), false);
    }
    let Some(side) = Vec3::new(incoming.z, 0.0, -incoming.x).try_normalize() else {
        return (Vec3::X, true);
    };
    let clear = |d: Vec3| (cx.sight)(pelvis, pelvis + d * 20.0, flag::CHR_COL_SKIP);
    let heading = match (clear(side), clear(-side)) {
        (true, false) => side,
        (false, true) => -side,
        _ if rng.next() & 0x8000 == 0 => -side,
        _ => side,
    };
    (heading, true)
}

/// A dodge's way not to go (`AI2iManeuver_MakeDodgeFromDanger`): toward
/// the danger (`danger`: from the body toward it), or against its course
/// (`incoming`) on a direct hit.
fn avoid_angle(danger: Vec3, incoming: Vec3, direct: bool) -> f32 {
    if direct {
        angle::yaw_of(-incoming)
    } else {
        angle::yaw_of(danger)
    }
}

/// One danger it is dodging: which, how strongly, how long it lasts and has
/// lasted, and the way to go.
#[derive(Clone, Copy, Debug)]
pub(super) struct Dodge {
    key: u64,
    weight: f32,
    lifetime: u32,
    left: u32,
    age: u32,
    heading: Vec3,
    /// The way not to go (`avoid_angle`): toward the danger, or against its
    /// course on a direct hit.
    avoid: f32,
}

/// Dodging: a body's reach.
const BODY_RADIUS: f32 = 6.0;

impl Agent {
    /// The dangers it sees (each decision): guns
    /// firing toward it and projectiles about to reach it. Each lasts a
    /// while and fades; it reacts once one has lasted its class's reaction
    /// time. The way to go is the dodges' weighted sum.
    pub(super) fn find_dodges(&mut self, cx: &mut Ctx) {
        let class = self.class;
        let firing = cx.gun.is_some_and(|g| g.firing);
        let looking =
            class.dodge && (!firing || class.dodge_while_firing || class.dodge_stops_firing);
        let pelvis = cx.pelvis;
        let mut found: Vec<(Dodge, bool)> = Vec::new();
        if looking {
            for s in cx.spreads.iter().filter(|s| s.owner != cx.me) {
                let rel = pelvis - s.origin;
                let along = rel.dot(s.axis);
                if along <= 0.0 || along > s.length {
                    continue;
                }
                let radius = s.base + along * s.angle.tan() + BODY_RADIUS;
                let away = rel - s.axis * along;
                let off = away.length();
                let mut weight = if off < 0.6 * radius {
                    0.8
                } else if off < radius {
                    0.8 - 0.5 * (off - 0.6 * radius) / (0.4 * radius)
                } else if off < 1.2 * radius {
                    0.3
                } else {
                    continue;
                };
                if !(cx.sight)(s.origin, pelvis, SHOOT) {
                    continue;
                }
                weight -= 1.0 - class.dodge_weight_scale;
                if weight <= 0.0 {
                    continue;
                }
                let (heading, direct) = dodge_heading(-away, s.axis, pelvis, &mut self.rng, cx);
                let lifetime = (20.0 * class.dodge_time_scale).round() as u32;
                found.push((
                    Dodge {
                        key: s.owner as u64,
                        weight,
                        lifetime,
                        left: lifetime,
                        age: 0,
                        heading,
                        avoid: avoid_angle(-away, s.axis, direct),
                    },
                    direct,
                ));
            }
            for p in cx.projectiles {
                // Its next 50 ticks against the body.
                let path = p.velocity * (50.0 / 60.0);
                let reach = BODY_RADIUS + p.radius;
                let l2 = path.length_squared();
                let t = if l2 > 0.0 {
                    ((pelvis - p.at).dot(path) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let closest = p.at + path * t;
                if closest.distance(pelvis) > reach {
                    continue;
                }
                // The danger, from the body toward the trajectory
                // (`AI2rManeuver_NotifyNearbyProjectile`'s distance and
                // direction-to-trajectory). Shipped, both are the closest
                // point's own, from the world's origin, so the weight is almost
                // always far below zero and projectiles go undodged. The
                // Daodan DLL's `projaware` (on in the Anniversary Edition) means
                // to pass the body-relative point but, its stack offsets off,
                // passes memory that reads as (0, 0, 0): every projectile on
                // course is a direct hit at full weight, and the AI sidesteps
                // it. Q24 follows the Daodan.
                let danger = if cx.quirks.projectiles_from_origin() {
                    closest
                } else {
                    Vec3::ZERO
                };
                let mut weight = ((p.radius - danger.length()) / 10.0).min(0.8);
                if weight < -0.3 {
                    continue;
                }
                weight = weight.max(0.3) - (1.0 - class.dodge_weight_scale);
                if weight <= 0.0 || !(cx.sight)(p.at, pelvis, SHOOT) {
                    continue;
                }
                let lifetime = (45.0 * class.dodge_time_scale).round() as u32;
                let (heading, direct) = dodge_heading(danger, path, pelvis, &mut self.rng, cx);
                found.push((
                    Dodge {
                        key: p.id | (1 << 63),
                        weight,
                        lifetime,
                        left: lifetime,
                        age: 0,
                        heading,
                        avoid: avoid_angle(danger, path, direct),
                    },
                    direct,
                ));
            }
        }
        let k = self.combat();
        // Age what it knew; refresh or add what it found (at most eight).
        for d in &mut k.dodges {
            d.age += COMBAT_PERIOD as u32;
            d.left = d.left.saturating_sub(COMBAT_PERIOD as u32);
        }
        k.dodges.retain(|d| d.left > 0);
        for (f, direct) in found {
            if let Some(d) = k.dodges.iter_mut().find(|d| d.key == f.key) {
                // A dodge under way keeps its heading on a direct hit, or
                // while it still leads away (`AI2iManeuver_MakeDodgeFromDanger`).
                if !direct && d.heading.dot(f.heading) <= 0.0 {
                    d.heading = f.heading;
                }
                d.weight = f.weight;
                d.left = f.lifetime;
                d.lifetime = f.lifetime;
                d.avoid = f.avoid;
            } else if k.dodges.len() < 8 {
                k.dodges.push(f);
            }
        }
        let mut sum = Vec3::ZERO;
        let mut max = 0.0f32;
        let mut avoid = None;
        for d in k.dodges.iter().filter(|d| d.age >= class.dodge_react) {
            let w = d.weight * d.left as f32 / d.lifetime.max(1) as f32;
            sum += d.heading * w;
            if w > max {
                max = w;
                avoid = Some(d.avoid);
            }
        }
        k.dodge = (max > 0.0).then(|| (sum.normalize_or(Vec3::X), max));
        k.dodge_avoid = avoid.map(|a| (max, a));
    }

    /// The way it is dodging now and how strongly (none: not dodging).
    pub fn dodging(&self) -> Option<(Vec3, f32)> {
        match &self.goal {
            Goal::Combat(k) => k.dodge,
            _ => None,
        }
    }

    /// How many of the dangers it is dodging are projectiles (not guns'
    /// firing cones).
    pub fn projectile_dodges(&self) -> usize {
        match &self.goal {
            Goal::Combat(k) => k.dodges.iter().filter(|d| d.key >> 63 == 1).count(),
            _ => 0,
        }
    }
}
