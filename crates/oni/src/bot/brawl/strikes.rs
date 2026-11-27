//! What a blow would do: which of her attacks would land on a foe now (and
//! how soon, for how much), and which of a foe's would land on her — each
//! clip's strikes played forward against the other's body, as the melee AI
//! judges its own (`ai::melee::geometry`).

use glam::Quat;

use crate::ai::melee::brain::View;
use crate::ai::melee::geometry::{intersect, Air, Attacker, Target};
use crate::ai::yaw_toward;
use crate::angle::wrap_pi;
use crate::anim::rules::{self, Rule};
use crate::anim::skel::Clip;
use crate::anim::types::{strike, ty, var};

use super::actions::Action;

/// The player's body sphere (an AI's is 3).
const SPHERE: f32 = 4.0;

/// One of her attacks that would land.
#[derive(Clone, Copy, Debug)]
pub struct Blow {
    pub rule: Rule,
    /// The way she faces to land it.
    pub aim: f32,
    /// Ticks until it lands.
    pub ticks: u16,
    pub damage: u16,
    /// Ticks she is held in it after its last blow (till she may act).
    pub recovery: u16,
}

impl Blow {
    /// Damage a tick, its recovery counted `recover` times over: what she
    /// picks by.
    pub fn worth(&self, recover: f32) -> f32 {
        let ticks = f32::from(self.ticks) + 4.0 + recover * f32::from(self.recovery);
        f32::from(self.damage) / ticks
    }
}

/// Ticks a clip holds her after its last blow: till it stops being atomic,
/// or its queue window opens.
fn recovery(clip: &Clip, queue: u16) -> u16 {
    let last = clip
        .attacks
        .iter()
        .map(|a| a.last_damage_frame)
        .max()
        .unwrap_or(0);
    let open = clip.frames().saturating_sub(queue);
    let free = if clip.atomic_start > clip.atomic_end {
        last
    } else {
        clip.atomic_end.saturating_add(1).min(open)
    };
    free.saturating_sub(last)
}

/// A foe's attack that would land on her.
#[derive(Clone, Copy, Debug)]
pub struct Incoming {
    pub ticks: u16,
    pub flags: u32,
}

impl Incoming {
    pub fn blockable(&self) -> bool {
        self.flags & strike::UNBLOCKABLE == 0
    }
    pub fn low(&self) -> bool {
        self.flags & strike::LOW != 0
    }
}

/// `of` as a target from `from`'s place, `from` turned to `facing`.
fn target_of<'a>(from: &View, facing: f32, of: &View<'a>, body_of_planning: bool) -> Target<'a> {
    let q = Quat::from_rotation_y(-facing);
    let body = if body_of_planning {
        of.planning
    } else {
        of.full
    };
    Target {
        pos: q * (of.feet - from.feet),
        velocity: q * of.velocity,
        radius: body.radius,
        height: body.height,
        clip: Some(of.motion.current()),
        tick: of.motion.frame,
    }
}

/// Her attacks that would land on `foe` now: every fighting move whose
/// keys work from her state (a combo's follow-up after its opener), done
/// facing as she will: one aimed at her foe turned toward it by at most
/// `turn` (her turn in a tick: the move starts, and she can't turn in it),
/// a side or back one as she faces; in the air, along her flight.
pub fn blows(me: &View, foe: &View, turn: f32) -> Vec<Blow> {
    let mo = me.motion;
    let flying = mo.air.frames > 0;
    let air = flying.then_some(Air {
        velocity: mo.air.velocity,
        gravity: mo.tuning.jump_gravity,
        expected_ticks: 0,
    });
    // (No turning in the air.)
    let aimed = if flying {
        me.facing
    } else {
        let off = wrap_pi(yaw_toward(me.feet, foe.feet) - me.facing);
        me.facing + off.clamp(-turn, turn)
    };
    let mut out = Vec::new();
    for rule in rules::fighting() {
        if rule.after != ty::NONE && rule.after != mo.last_attack {
            continue;
        }
        let Some(c) = mo.coll.lookup(rule.anim, mo.state, mo.varient | var::FIGHT) else {
            continue;
        };
        let clip = &mo.coll.entries[c].clip;
        let damage: u16 = clip.attacks.iter().map(|a| a.damage).sum();
        if damage == 0 {
            continue;
        }
        let land = |facing: f32| {
            let attacker = Attacker {
                clip,
                tick: 0,
                air,
                sphere: SPHERE,
                quirks: Default::default(),
            };
            intersect(&attacker, &target_of(me, facing, foe, true)).ok()
        };
        let facing = if Action::of_rule(&rule).turns() {
            aimed
        } else {
            me.facing
        };
        let Some(ticks) = land(facing) else {
            continue;
        };
        out.push(Blow {
            rule,
            aim: facing,
            ticks,
            damage,
            recovery: recovery(clip, 8),
        });
    }
    out
}

/// The attack `foe` is in, if it would land on her: how soon, and how
/// (unblockable, low).
pub fn incoming(me: &View, foe: &View) -> Option<Incoming> {
    let mo = foe.motion;
    let clip: &Clip = mo.current();
    let next = clip
        .attacks
        .iter()
        .filter(|a| mo.frame <= a.last_damage_frame)
        .min_by_key(|a| a.first_damage_frame)?;
    let attacker = Attacker {
        clip,
        tick: mo.frame,
        air: None,
        sphere: 3.0,
        quirks: Default::default(),
    };
    let ticks = intersect(&attacker, &target_of(foe, foe.facing, me, false)).ok()?;
    Some(Incoming {
        ticks,
        flags: next.flags,
    })
}
