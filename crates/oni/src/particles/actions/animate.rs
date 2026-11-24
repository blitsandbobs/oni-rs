//! Actions that animate a particle's variables: linearly, accelerating, at
//! random, back and forth, round a loop, toward a value; set outright,
//! recomputed, from the owner's super amount, or a colour blended.

use super::{getf, Act, Done, GO_ON};
use crate::particles::class::Value;
use crate::particles::{Host, Particle, System, Val};
use crate::world::decal;

impl System {
    pub(super) fn animate_linear(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        let rate = self.f(x, 0)?;
        p.vars[v] = Val::F(getf(p, v) + rate * x.dt);
        GO_ON
    }

    pub(super) fn animate_accel(&mut self, p: &mut Particle, x: &Act) -> Done {
        let (v, vel) = (x.var(p, 0)?, x.var(p, 1)?);
        let acc = self.f(x, 0)?;
        let speed = getf(p, vel) + acc * x.dt;
        p.vars[vel] = Val::F(speed);
        p.vars[v] = Val::F(getf(p, v) + speed * x.dt);
        GO_ON
    }

    pub(super) fn animate_random(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        let (lo, hi, rate) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let now = getf(p, v);
        let bias = ((now - lo) / (hi - lo)).clamp(0.0, 1.0);
        let r = self.random();
        let d = if bias < 0.5 {
            rate * (1.0 - 4.0 * bias * r)
        } else {
            rate * (-1.0 + 4.0 * (1.0 - bias) * r)
        };
        p.vars[v] = Val::F(now + x.dt * d);
        GO_ON
    }

    pub(super) fn animate_pingpong(&mut self, p: &mut Particle, x: &Act) -> Done {
        let (v, dir) = (x.var(p, 0)?, x.var(p, 1)?);
        let (lo, hi, rate) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let up = matches!(p.vars[dir], Val::U(0)) || matches!(p.vars[dir], Val::F(x) if x == 0.0);
        let mut now = getf(p, v);
        if up {
            now += x.dt * rate;
            if now > hi {
                now = hi;
                p.vars[dir] = Val::U(1);
            }
        } else {
            now -= x.dt * rate;
            if now < lo {
                now = lo;
                p.vars[dir] = Val::U(0);
            }
        }
        p.vars[v] = Val::F(now);
        GO_ON
    }

    pub(super) fn animate_loop(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        let (lo, hi, rate) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let mut now = getf(p, v) + x.dt * rate;
        if rate > 0.0 && now > hi {
            now = lo;
        } else if rate < 0.0 && now < lo {
            now = hi;
        }
        p.vars[v] = Val::F(now);
        GO_ON
    }

    pub(super) fn animate_to_value(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        let (rate, end) = (self.f(x, 0)?, self.f(x, 1)?);
        let mut now = getf(p, v) + x.dt * rate;
        if (rate > 0.0 && now > end) || (rate < 0.0 && now < end) {
            now = end;
        }
        p.vars[v] = Val::F(now);
        GO_ON
    }

    pub(super) fn set_variable(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        if let Some(value) = self.eval(x.a.param(0), x.vars) {
            p.vars[v] = value;
        }
        GO_ON
    }

    /// Every variable back to its starting value.
    pub(super) fn recalculate_all(&mut self, p: &mut Particle, x: &Act) -> Done {
        for (k, def) in x.c.vars.iter().enumerate() {
            if let Some(value) = self.eval(&def.init, &[]) {
                p.vars[k] = value;
            }
        }
        GO_ON
    }

    /// A variable from its owner's super amount (`P3iAction_SuperParticle`):
    /// base + delta × super, held to [min, max].
    pub(super) fn super_particle(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let v = x.var(p, 0)?;
        let (base, delta, lo, hi) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?, self.f(x, 3)?);
        let amount =
            crate::particles::owner::character(p.owner).map_or(0.0, |who| host.super_amount(who));
        p.vars[v] = Val::F((base + delta * amount).clamp(lo.min(hi), hi.max(lo)));
        GO_ON
    }

    /// A colour between two by a blend (`P3iAction_ColorInterpolate`,
    /// `IMrShade_Interpolate`): the lock lights' red and green.
    pub(super) fn color_interpolate(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        let shade = |k: usize| match x.a.param(k) {
            Value::Shade(s) | Value::ShadeRange(s, _) | Value::ShadeBell(s, _) => Some(*s),
            Value::Var(i) => match x.vars.get(*i) {
                Some(Val::U(u)) => Some(*u),
                _ => None,
            },
            _ => None,
        };
        let (c0, c1) = (shade(0)?, shade(1)?);
        let t = self.f(x, 2)?;
        p.vars[v] = Val::U(decal::shade_lerp(c0, c1, t));
        GO_ON
    }
}
