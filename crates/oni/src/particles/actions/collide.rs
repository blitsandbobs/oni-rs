//! Collisions: an effect where it hit, bouncing off, sticking to the wall.

use glam::Vec3;

use super::{Act, Done, GO_ON};
use crate::particles::class::Value;
use crate::particles::effect::CollisionEffect;
use crate::particles::{pflag, Host, Particle, System};

/// Stuck where it hit, stopped.
pub(super) fn stick_to_wall(p: &mut Particle, x: &Act) -> Done {
    let k = x.hit?;
    p.position = k.point;
    p.velocity = Vec3::ZERO;
    p.flags |= pflag::STOPPED;
    GO_ON
}

impl System {
    /// A particle of the class named where it hit (see `collision_effect`).
    pub(super) fn collision_effect_action(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let Value::Str(name) = x.a.param(0) else {
            return None;
        };
        let class = x.classes.get(name)?;
        let offset = self.eval_f(x.a.param(1), x.vars).unwrap_or(0.0);
        let orient = match x.a.param(2) {
            Value::Enum(e) => Some(*e),
            _ => None,
        };
        let attach = matches!(x.a.param(3), Value::Enum(e) if *e != 0);
        let quad = x
            .hit
            .filter(|k| k.env)
            .and_then(|k| host.struck_quad(k.point, k.normal));
        let e = CollisionEffect {
            class,
            offset,
            orient,
            attach,
            quad,
        };
        self.collision_effect(p, e, x.hit, x.t, host);
        GO_ON
    }

    /// Bounces off what it hit, keeping this much of its speed; on the
    /// level, too slow a bounce stops it.
    pub(super) fn bounce(&mut self, p: &mut Particle, x: &Act) -> Done {
        let k = x.hit?;
        let direct = self.f(x, 0)?;
        p.position = k.point + k.normal * 0.01;
        let vn = p.velocity.dot(k.normal);
        if vn > 0.0 {
            return None;
        }
        // (The glancing elasticity is read but never used.)
        p.velocity = (p.velocity - 2.0 * vn * k.normal) * direct;
        if k.env && p.velocity.length() < 1.0 {
            p.velocity = Vec3::ZERO;
            p.flags |= pflag::STOPPED;
            p.flags &= !pflag::ORIENT_TO_VELOCITY;
        }
        p.time = k.t;
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }
}
