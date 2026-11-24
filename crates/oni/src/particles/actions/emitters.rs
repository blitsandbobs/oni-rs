//! Actions on a particle's emitters: switching one on or off, emitting a
//! burst, killing or exploding what one emitted last, a superball's fuse.

use super::{Act, Done, GO_ON};
use crate::particles::class::{eflag, event, Kind, Value};
use crate::particles::{pflag, Host, Particle, System, DISABLED, NEVER};

/// The emitter parameter `k` names, if the particle has it.
fn emitter(p: &Particle, x: &Act, k: usize) -> Option<usize> {
    x.raw(k)
        .map(|e| e as usize)
        .filter(|e| *e < p.emitters.len())
}

/// An emitter started afresh.
pub(super) fn emit_activate(p: &mut Particle, x: &Act) -> Done {
    let e = emitter(p, x, 0)?;
    let st = &mut p.emitters[e];
    st.count = 0;
    st.last_time = NEVER;
    st.last = None;
    GO_ON
}

/// An emitter switched off.
pub(super) fn emit_deactivate(p: &mut Particle, x: &Act) -> Done {
    if let Some(st) = x.raw(0).and_then(|e| p.emitters.get_mut(e as usize)) {
        st.count = DISABLED;
    }
    GO_ON
}

impl System {
    /// A burst from an emitter, now.
    pub(super) fn emit_particles(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let e = emitter(p, x, 0)?;
        // (The fraction of the count never counts: always floored. A random
        // count isn't drawn: the action reads the value as a constant, which
        // the union overlays on a range's low end and a bell curve's mean —
        // `env_rat_e01` emits 1, `m_block` 10.)
        let n = match x.a.param(1) {
            Value::Float(v) | Value::Range(v, _) | Value::Bell(v, _) => v.max(0.0).floor() as u32,
            _ => 0,
        };
        self.emit(p, x.h, e, x.t, n, host);
        let def = &x.c.emitters[e];
        let st = &mut p.emitters[e];
        if st.count != DISABLED && def.flags & eflag::INCREASE_COUNT != 0 {
            let total = u32::from(st.count) + n;
            st.count =
                if total >= u32::from(def.limit) && def.flags & eflag::DEACTIVATE_AT_LIMIT != 0 {
                    DISABLED
                } else {
                    (total % u32::from(DISABLED)) as u16
                };
        }
        st.last_time = x.t;
        GO_ON
    }

    /// What an emitter emitted last killed (`KillLastEmitted`) or exploded
    /// (`ExplodeLastEmitted`).
    pub(super) fn kill_last_emitted(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let last = x
            .raw(0)
            .and_then(|e| p.emitters.get(e as usize))
            .and_then(|s| s.last)?;
        if x.a.kind == Kind::KillLastEmitted {
            self.kill(last, host);
        } else {
            self.send(last, event::EXPLODE, x.t, host);
        }
        GO_ON
    }

    /// The superball an emitter threw last: exploded once its fuse is out,
    /// else set to explode at its next contact.
    pub(super) fn superball_trigger(
        &mut self,
        p: &mut Particle,
        x: &Act,
        host: &mut dyn Host,
    ) -> Done {
        let e = emitter(p, x, 0)?;
        let fuse = self.f(x, 1)?;
        let st = &p.emitters[e];
        let ball = st.last.filter(|b| self.alive(*b))?;
        if x.t >= st.last_time + f64::from(fuse) {
            self.send(ball, event::EXPLODE, x.t, host);
        } else if let Some(b) = self.get_mut(ball) {
            b.flags |= pflag::EXPLODE_ON_CONTACT;
        }
        GO_ON
    }
}
