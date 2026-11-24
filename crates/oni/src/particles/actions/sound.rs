//! Sounds and impact effects, listed for the world to play (heard where the
//! particle really is).

use super::{Act, Done, GO_ON};
use crate::particles::class::Value;
use crate::particles::{pflag, ImpactSound, Particle, SoundEvent, System};

impl System {
    pub(super) fn impulse_sound(&mut self, p: &mut Particle, x: &Act) -> Done {
        let Value::Str(name) = x.a.param(0) else {
            return None;
        };
        let at = self.world_position(p);
        self.sounds.push(SoundEvent::Impulse {
            name: name.clone(),
            at,
        });
        GO_ON
    }

    /// Its ambient sound started (the one playing stopped first).
    pub(super) fn sound_start(&mut self, p: &mut Particle, x: &Act) -> Done {
        let Value::Str(name) = x.a.param(0) else {
            return None;
        };
        if p.flags & pflag::PLAYING_SOUND != 0 {
            self.sounds.push(SoundEvent::AmbientStop { particle: x.h });
        }
        let at = self.world_position(p);
        self.sounds.push(SoundEvent::AmbientStart {
            particle: x.h,
            name: name.clone(),
            at,
        });
        p.flags |= pflag::PLAYING_SOUND;
        GO_ON
    }

    pub(super) fn sound_end(&mut self, p: &mut Particle, x: &Act) -> Done {
        if p.flags & pflag::PLAYING_SOUND != 0 {
            self.sounds.push(SoundEvent::AmbientStop { particle: x.h });
        }
        p.flags &= !pflag::PLAYING_SOUND;
        GO_ON
    }

    /// An impact effect (its sound and particles, by impact type and
    /// modifier) at the hit, a little off the surface, else where it is.
    pub(super) fn impact_effect(&mut self, p: &mut Particle, x: &Act) -> Done {
        let Value::Str(impact) = x.a.param(0) else {
            return None;
        };
        let modifier = match x.a.param(1) {
            Value::Enum(e) => *e,
            _ => 0,
        };
        let at = match x.hit {
            Some(k) => k.point + k.normal * 0.2,
            None => self.world_position(p),
        };
        let velocity = x.has_v().then_some(p.velocity);
        let orientation = x.has_o().then(|| self.world_orientation(p));
        self.sounds.push(SoundEvent::Impact(ImpactSound {
            impact: impact.clone(),
            modifier,
            at,
            velocity,
            orientation,
            hit: x.hit,
            owner: p.owner,
            flags: p.flags,
        }));
        GO_ON
    }
}
