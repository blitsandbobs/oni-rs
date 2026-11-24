//! A non-combatant's panic (`AI2_Panic`).

use std::f32::consts::PI;

use super::scan::Times;
use super::{Agent, Ctx, Goal, Look, MoveMode};
use crate::ai::perception::{Contact, Priority, Stimulus, Strength};
use crate::ai::Span;
use crate::ai::{relative, yaw_toward};
use crate::anim::input::key;
use crate::world::vocal;

/// Panic: dangers further than this don't scare it (the neutral-interaction
/// abort range; the default without a neutral profile).
const PANIC_ENEMY_RANGE: f32 = 100.0;

/// It kneels when the danger is this close.
const PANIC_KNEEL: f32 = 20.0;

/// The danger gone, it calms down this long after last perceiving it.
const PANIC_AFTER_CAUSE_GONE: u64 = 180;

/// A non-combatant's panic.
#[derive(Clone, Debug, Default)]
pub struct Panic {
    /// What scares it most (a contact serial).
    cause: Option<u32>,
    /// It calms down at this tick.
    pub until: u64,
    pub(super) kneeling: bool,
    dazed: Option<u32>,
    done_daze: bool,
    by_hostile: bool,
    /// When it next whimpers (ticks).
    say_timer: u32,
}

impl Agent {
    /// A non-combatant's reaction to news: a danger panics it; anything
    /// else it glances at.
    pub(super) fn noncombatant_knowledge(
        &mut self,
        id: u32,
        degrade: bool,
        event: Option<(Stimulus, i32)>,
        cx: &mut Ctx,
    ) {
        let Some(mut c) = cx.perception.contact(id).cloned() else {
            return;
        };
        // (What this news was, not what the contact last heard.)
        if let Some((stimulus, _)) = event {
            c.stimulus = stimulus;
        }
        if degrade {
            let Goal::Panic(p) = &self.goal else { return };
            if p.cause == Some(id)
                && (c.strength <= Strength::Forgotten || c.priority < Priority::HostileThreat)
            {
                let by_hostile = p.by_hostile;
                let other = cx
                    .perception
                    .contacts
                    .iter()
                    .find(|o| self.dangerous(o, by_hostile, cx))
                    .map(|o| o.id);
                let Goal::Panic(p) = &mut self.goal else {
                    return;
                };
                match other {
                    Some(o) => p.cause = Some(o),
                    None => {
                        p.cause = None;
                        p.until = c.time + PANIC_AFTER_CAUSE_GONE;
                    }
                }
            }
            return;
        }
        if c.priority == Priority::HostileThreat || c.stimulus.combat_sound() {
            let only_hostiles = matches!(&self.goal, Goal::Panic(p) if p.by_hostile);
            if self.dangerous(&c, only_hostiles, cx) {
                self.panic(&c, cx);
            }
        }
        if !self.panicking() {
            self.glance_at(c.location, c.stimulus.glance(), cx);
        }
    }

    /// Whether a contact is a danger to it.
    fn dangerous(&self, c: &Contact, only_hostiles: bool, cx: &Ctx) -> bool {
        if c.strength <= Strength::Forgotten {
            return false;
        }
        if matches!(c.stimulus, Stimulus::HitWeapon | Stimulus::HitMelee) {
            return true;
        }
        if !matches!(
            c.stimulus,
            Stimulus::SoundMelee | Stimulus::SoundGunshot | Stimulus::SightDefinite
        ) {
            return false;
        }
        if c.who.is_none_or(|w| w == cx.me) {
            return false;
        }
        let hostile =
            c.priority >= Priority::HostileThreat || (!only_hostiles && c.stimulus.combat_sound());
        hostile && cx.feet.distance(c.location) <= PANIC_ENEMY_RANGE
    }

    /// Panics (or panics longer) because of `c`.
    fn panic(&mut self, c: &Contact, cx: &mut Ctx) {
        let [melee, gunfire, sight, hurt] = self.profile.panic;
        let time = match c.stimulus {
            Stimulus::SoundMelee => melee,
            Stimulus::SoundGunshot => gunfire,
            Stimulus::SightDefinite => sight,
            Stimulus::HitWeapon | Stimulus::HitMelee => hurt,
            _ => return,
        };
        if !self.panicking() {
            // (A neutral interaction is broken off by the danger.)
            if matches!(self.goal, Goal::Neutral) {
                self.neutral_exit = Some(true);
            }
            self.exit(cx);
            self.halt();
            self.mode = MoveMode::RunNoAim;
            self.goal = Goal::Panic(Box::new(Panic {
                say_timer: 45,
                ..Default::default()
            }));
            eprintln!("ai: {} → panic", self.name);
        }
        let extra = self.rng.range(Times::new(0, time / 2));
        let now = cx.now;
        // Now and then it whimpers.
        let next = 1500 + self.rng.next() % 500;
        if let Goal::Panic(p) = &mut self.goal {
            p.say_timer = p.say_timer.saturating_sub(1);
            if p.say_timer == 0 {
                p.say_timer = next;
                cx.perception.vocals.push(vocal::COWER);
            }
        }
        let cause = match &self.goal {
            Goal::Panic(p) => p.cause.and_then(|id| cx.perception.contact(id)).cloned(),
            _ => None,
        };
        let Goal::Panic(p) = &mut self.goal else {
            return;
        };
        if c.priority >= Priority::HostileNoThreat {
            p.by_hostile = true;
        }
        p.until = p.until.max(now + u64::from(time + extra));
        if c.who.is_some() && cause.as_ref().is_none_or(|k| c.strength > k.strength) {
            if cause.as_ref().is_some_and(|k| k.priority > c.priority) {
                return; // a more important cause
            }
            p.cause = Some(c.id);
        }
    }

    pub(super) fn panic_update(&mut self, cx: &mut Ctx) {
        let until = match &self.goal {
            Goal::Panic(p) => p.until,
            _ => return,
        };
        if cx.now > until {
            eprintln!("ai: {}: calms down", self.name);
            self.return_to_job(true, true, cx);
            return;
        }
        let cause = match &self.goal {
            Goal::Panic(p) => p.cause.and_then(|id| cx.perception.contact(id)).cloned(),
            _ => None,
        };
        let enemy = cause
            .as_ref()
            .and_then(|c| c.who)
            .and_then(|w| cx.others.get(w))
            .map(|o| o.feet);
        let daze_roll = {
            let Span { min: lo, max: hi } = cx.daze;
            lo + self.rng.next() % hi.saturating_sub(lo).max(1)
        };
        let Goal::Panic(p) = &mut self.goal else {
            return;
        };
        let mut stop_looking = false;
        if !p.kneeling {
            let close = cause
                .as_ref()
                .is_some_and(|c| cx.feet.distance(c.location) < PANIC_KNEEL);
            if cx.crouching || close {
                p.kneeling = true;
                stop_looking = true;
            }
        } else if cx.fallen {
            if let Some(n) = p.dazed {
                p.dazed = (n > 0).then(|| n - 1);
            } else if p.done_daze {
                // Get up: away from the enemy if it is in front, crouched.
                let behind = enemy
                    .is_some_and(|e| relative(yaw_toward(cx.feet, e) - cx.facing).abs() > PI / 2.0);
                self.press |= if behind { key::FORWARD } else { key::BACKWARD } | key::CROUCH;
            } else {
                p.dazed = Some(daze_roll);
                p.done_daze = true;
                p.kneeling = true;
                stop_looking = true;
            }
        }
        // A knockdown (before it kneels) also makes it kneel when it is up.
        if cx.fallen && !p.done_daze && p.dazed.is_none() {
            p.dazed = Some(daze_roll);
            p.done_daze = true;
            p.kneeling = true;
            stop_looking = true;
        }
        let (kneeling, dazed) = (p.kneeling, p.dazed.is_some());
        if kneeling {
            self.mode = MoveMode::Creep;
        }
        self.halt();
        if stop_looking || dazed || kneeling {
            self.look = Look::None;
        } else if let Some(e) = enemy {
            self.look = Look::At(e);
        }
    }
}
