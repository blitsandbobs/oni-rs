//! Damage: a direct hit on a character, a blast, a level surface struck,
//! a glass charge.

use glam::Vec3;

use super::{Act, Done, GO_ON};
use crate::particles::class::{cflag, Value};
use crate::particles::{
    glass, pflag, Damage, DirectHit, Explosion, Host, Outcome, Particle, System, OBJECT_HIT,
};

/// A damage type parameter (0–6; anything else: 0).
fn damage_kind(v: &Value) -> u32 {
    match v {
        Value::Enum(e) if *e < 7 => *e,
        _ => 0,
    }
}

impl System {
    /// Damages the character it hit (`WPrHitChar`); stops the list when the
    /// hit was rejected (once per particle, and this one already hit).
    pub(super) fn damage_hit_char(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let k = x.hit.filter(|k| !k.env && k.id & OBJECT_HIT == 0)?;
        if p.flags & pflag::CUTSCENE_KILLED != 0 {
            return None;
        }
        let (damage, stun, knockback) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let kind = damage_kind(x.a.param(3));
        let self_immune = x.raw(4).is_some_and(|v| v != 0);
        let many = match x.a.param(5) {
            Value::Enum(e) => *e != 0,
            _ => true,
        };
        let hit = DirectHit {
            who: k.id as usize,
            point: k.point,
            dir: k.dir,
            damage: Damage {
                kind,
                amount: damage,
                stun,
                knockback,
                owner: self.owner_word(p, x.c),
                self_immune,
            },
            stamp: (!many).then(|| x.h.id()),
        };
        if host.hit_char(hit) {
            return Some(Outcome::STOP);
        }
        GO_ON
    }

    /// A blast (`WPrBlast`) at the collision (a little off the surface) or
    /// where it is; breaking glass too, unless told not to.
    pub(super) fn damage_blast(&mut self, p: &mut Particle, x: &Act, host: &mut dyn Host) -> Done {
        let (damage, stun, knockback, radius) =
            (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?, self.f(x, 3)?);
        let falloff = x.raw(4).unwrap_or(0);
        let kind = damage_kind(x.a.param(5));
        let self_immune = x.raw(6).is_some_and(|v| v != 0);
        let centre = match x.hit {
            Some(k) => k.point + k.normal * 0.5,
            None => self.world_position(p),
        };
        // (The glass blown out along its flight when it was moving.)
        if !matches!(x.a.param(7), Value::Enum(0)) {
            let dir =
                x.c.has(cflag::VELOCITY)
                    .then_some(p.velocity)
                    .filter(|v| v.length() > 4.0)
                    .map(Vec3::normalize);
            let blast = glass::Blast {
                centre,
                dir,
                radius,
            };
            host.damage_surfaces_near(centre, radius, damage, Some(blast));
        }
        if p.flags & pflag::CUTSCENE_KILLED == 0 {
            host.blast(Explosion {
                centre,
                radius,
                falloff,
                damage: Damage {
                    kind,
                    amount: damage,
                    stun,
                    knockback,
                    owner: self.owner_word(p, x.c),
                    self_immune,
                },
                stamp: x.h.id(),
            });
        }
        GO_ON
    }

    /// Damages the level surface it hit.
    pub(super) fn damage_environment(&mut self, x: &Act, host: &mut dyn Host) -> Done {
        if let Some(k) = x.hit.filter(|k| k.env) {
            let d = self.f(x, 0)?;
            host.damage_surface(k.id, d);
        }
        GO_ON
    }

    /// Bursts like a glass charge (`P3iAction_GlassCharge`): every breakable
    /// pane within the radius shatters — blown out along its Y at this
    /// speed, or (none) as if shot.
    pub(super) fn glass_charge(&mut self, p: &mut Particle, x: &Act, host: &mut dyn Host) -> Done {
        let (speed, radius) = (self.f(x, 0)?, self.f(x, 1)?);
        let centre = self.world_position(p);
        let blast = (speed != 0.0).then(|| glass::Blast {
            centre,
            dir: x
                .c
                .has(cflag::ORIENTATION)
                .then(|| self.world_orientation(p).y_axis),
            radius,
        });
        host.damage_surfaces_near(centre, radius, speed, blast);
        GO_ON
    }
}
