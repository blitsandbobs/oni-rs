//! Attractors: finding one, and being drawn to it — homing in, on a
//! spring, by gravity.

use glam::{Quat, Vec3};

use super::{Act, Done, Event, GO_ON};
use crate::particles::class::event;
use crate::particles::{pflag, Host, Outcome, Particle, System, HZ};

impl System {
    /// Looks for an attractor (at most every so often); runs its
    /// new-attractor list on finding one.
    pub(super) fn seek_attractor(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let delay = (self.f(x, 0)? * HZ as f32).round().max(0.0) as u32;
        if self.find_attractor(p, delay, host)
            && self
                .run(p, x.h, Event::at(event::NEW_ATTRACTOR, x.t), host)
                .dead
        {
            return Some(Outcome::DEAD);
        }
        GO_ON
    }

    /// Turns its velocity toward the attractor (where it will be, if
    /// predicting), at most the turn rate; level, if horizontal only.
    pub(super) fn attract_homing(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        if p.flags & pflag::HAS_ATTRACTOR == 0 || !x.has_v() {
            return None;
        }
        let (turn, predict) = (self.f(x, 0)?, x.raw(1).is_some_and(|v| v != 0));
        let horizontal = x.raw(2).is_some_and(|v| v != 0);
        let tg = self.attractor_of(p, host)?;
        let at = self.world_position(p);
        let mut speed = p.velocity.length();
        if speed < 1e-6 {
            let seed = if x.has_o() {
                p.orientation.y_axis
            } else {
                tg.position - at
            };
            p.velocity = seed.normalize_or(Vec3::Y) * 1e-3;
            speed = 1e-3;
        }
        let mut aim = tg.position;
        if predict {
            let dist = (tg.position - at).length();
            aim += tg.velocity * (dist / speed).min(1.0);
        }
        let want = aim - at;
        let old_y = p.velocity.y;
        let (from, to) = (
            p.velocity.normalize(),
            want.normalize_or(p.velocity.normalize()),
        );
        let angle = from.angle_between(to);
        let max = (turn * x.dt).to_radians();
        let q = Quat::from_rotation_arc(from, to);
        let q = if angle > max && angle > 1e-6 {
            Quat::IDENTITY.slerp(q, max / angle)
        } else {
            q
        };
        // (The velocity only: the orientation follows it only if the
        // particle orients to its velocity.)
        p.velocity = q * p.velocity;
        if horizontal {
            p.velocity.y = old_y;
        }
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }

    /// Pulled toward a distance from the attractor, as on a spring (at most
    /// the acceleration given).
    pub(super) fn attract_spring(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        if p.flags & pflag::HAS_ATTRACTOR == 0 || !x.has_v() {
            return None;
        }
        let (ratio, max, desired) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let tg = self.attractor_of(p, host)?;
        let d = tg.position - self.world_position(p);
        let dist = d.length();
        let dir = if dist > 1e-6 {
            d / dist
        } else {
            self.random_unit_dir()
        };
        let acc = ((dist - desired) * ratio * x.dt).min(max);
        p.velocity += dir * acc;
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }

    /// Pulled toward the attractor by an inverse-square gravity (at most the
    /// pull given).
    pub(super) fn attract_gravity(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        if p.flags & pflag::HAS_ATTRACTOR == 0 || !x.has_v() {
            return None;
        }
        let (g, max_g) = (self.f(x, 0)?, self.f(x, 1)?);
        let tg = self.attractor_of(p, host)?;
        let d = tg.position - self.world_position(p);
        let l2 = d.length_squared().max(1e-6);
        p.velocity += d * (g * 100.0 / l2).min(max_g) * x.dt;
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }
}
