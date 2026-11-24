//! Actions on a particle's life and its action list: fading out, its
//! lifetime, dying past a plane, chopping; switching its update actions on
//! and off; running its explode and stop lists, and stopping the list
//! early; its texture animation's time.

use super::{Act, Done, Event, GO_ON};
use crate::particles::class::{cflag, event, Kind};
use crate::particles::{pflag, Host, Outcome, Particle, System, HZ};

/// Update action `idx` switched on or off (only the first 31 can be).
fn enable_action(p: &mut Particle, idx: u32, on: bool) {
    if idx < 31 {
        if on {
            p.action_mask &= !(1 << idx);
        } else {
            p.action_mask |= 1 << idx;
        }
    }
}

/// An update action switched on (`EnableNow`) or off (`DisableNow`).
pub(super) fn enable_now(p: &mut Particle, x: &Act) -> Done {
    enable_action(p, x.raw(0)?, x.a.kind == Kind::EnableNow);
    GO_ON
}

/// Stops the list when the collision was with a breakable surface.
pub(super) fn stop_if_breakable(x: &Act, host: &mut dyn Host) -> Done {
    if x.hit.is_some_and(|k| k.env && host.breakable(k.id)) {
        return Some(Outcome::STOP);
    }
    GO_ON
}

impl System {
    /// Starts fading out over the time given (once): its lifetime set to
    /// that, the fade from its alpha now. Dies at once if it shows nothing.
    pub(super) fn fade_out(&mut self, p: &mut Particle, x: &Act) -> Done {
        if p.flags & pflag::FADE_OUT != 0 {
            return None;
        }
        let time = self.f(x, 0)?;
        let alpha = self.eval_f(&x.c.alpha, x.vars)?;
        if alpha <= 0.0 {
            return Some(Outcome::DEAD);
        }
        p.lifetime = time;
        p.fadeout_time = time / alpha;
        p.flags |= pflag::FADE_OUT;
        GO_ON
    }

    /// An update action on (`EnableAtTime`) while the lifetime left is under
    /// the time, else off; or (`DisableAtTime`) the other way round.
    pub(super) fn enable_at_time(&mut self, p: &mut Particle, x: &Act) -> Done {
        let idx = x.raw(0)?;
        let target = self.f(x, 1)?;
        let on = if x.a.kind == Kind::EnableAtTime {
            p.lifetime < target
        } else {
            p.lifetime > target
        };
        enable_action(p, idx, on);
        GO_ON
    }

    /// An update action on while a value is above (`EnableAbove`) or below
    /// (`EnableBelow`) a threshold, else off.
    pub(super) fn enable_by_value(&mut self, p: &mut Particle, x: &Act) -> Done {
        let idx = x.raw(0)?;
        let (value, threshold) = (self.f(x, 1)?, self.f(x, 2)?);
        let on = if x.a.kind == Kind::EnableAbove {
            value > threshold
        } else {
            value < threshold
        };
        enable_action(p, idx, on);
        GO_ON
    }

    pub(super) fn set_lifetime(&mut self, p: &mut Particle, x: &Act) -> Done {
        p.lifetime = self.f(x, 0)?.max(0.0);
        GO_ON
    }

    /// Cut short (once, while moving): it lives and fades for as long as it
    /// takes to travel twice its size.
    pub(super) fn chop(&mut self, p: &mut Particle, x: &Act) -> Done {
        if p.flags & (pflag::FADE_OUT | pflag::CHOP) != 0 {
            return None;
        }
        let speed = p.velocity.length();
        if speed < 0.01 {
            return None;
        }
        let scale = self.eval_f(&x.c.scale, x.vars).unwrap_or(1.0);
        p.lifetime = 2.0 * scale / speed;
        p.fadeout_time = p.lifetime;
        p.flags |= pflag::CHOP;
        GO_ON
    }

    /// Dies past a plane along an axis (`P3iAction_KillBeyondPoint`): ±X,
    /// ±Y, ±Z (0–5), going beyond the value.
    pub(super) fn kill_beyond_point(&mut self, p: &mut Particle, x: &Act) -> Done {
        let axis = x.raw(0)?;
        let threshold = self.f(x, 1)?;
        let at = self.world_position(p);
        let beyond = match axis {
            0 => threshold - at.x,
            1 => at.x - threshold,
            2 => threshold - at.y,
            3 => at.y - threshold,
            4 => threshold - at.z,
            5 => at.z - threshold,
            _ => return None,
        };
        if beyond < 0.0 {
            return Some(Outcome::DEAD);
        }
        GO_ON
    }

    /// Its texture animation set to show a tick now
    /// (`P3iAction_SetTextureTick`).
    pub(super) fn set_texture_tick(&mut self, p: &mut Particle, x: &Act) -> Done {
        if x.c.has(cflag::TEXTURE_TIME) {
            let tick = self.f(x, 0)?.max(0.0).round() as u32;
            let now = (x.t * HZ).max(0.0).round() as u32;
            p.texture_time = now.wrapping_sub(tick);
        }
        GO_ON
    }

    /// Its texture animation set to a random time
    /// (`P3iAction_RandomTextureFrame`).
    pub(super) fn random_texture_frame(&mut self, p: &mut Particle, x: &Act) -> Done {
        if x.c.has(cflag::TEXTURE_TIME) {
            p.texture_time = u32::from(self.rand16()) | (u32::from(self.rand16()) << 16);
        }
        GO_ON
    }

    /// Runs its explode list (a collision expected).
    pub(super) fn explode(&mut self, p: &mut Particle, x: &Act, host: &mut dyn Host) -> Done {
        let e = Event {
            hit: x.hit,
            expect_collision: true,
            ..Event::at(event::EXPLODE, x.t)
        };
        if self.run(p, x.h, e, host).dead {
            return Some(Outcome::DEAD);
        }
        GO_ON
    }

    /// Runs its stop list.
    pub(super) fn stop(&mut self, p: &mut Particle, x: &Act, host: &mut dyn Host) -> Done {
        let e = Event {
            hit: x.hit,
            ..Event::at(event::STOP, x.t)
        };
        if self.run(p, x.h, e, host).dead {
            return Some(Outcome::DEAD);
        }
        GO_ON
    }

    /// Stops the list while it moves slower than the speed given.
    pub(super) fn stop_if_slow(&mut self, p: &mut Particle, x: &Act) -> Done {
        let s = self.f(x, 0)?;
        if x.has_v() && p.velocity.length() < s {
            return Some(Outcome::STOP);
        }
        GO_ON
    }
}
