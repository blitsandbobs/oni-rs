//! Her own hand-to-hand fighting, in place of the melee AI (`bot_brawl`):
//! each tick she
//!
//! 0. takes the gun from an armed foe when a standing punch or kick of
//!    hers would become a disarm throw now (stopping a run for it);
//! 1. defends against the first foe's blow that would land on her (blocks
//!    it, crouching for a low one; rolls back from one that can't be
//!    blocked), unless a blow of hers lands first;
//! 2. else strikes with the best of her attacks that would land on her foe
//!    now — any move she has from where she stands, a combo's next blow, a
//!    low one at a foe on the floor — the most damage a tick;
//! 3. else, running at it from the right distance, jumps in (a jump kick
//!    or punch in the air, judged as any blow; with none that lands, she
//!    flips over a foe set to block her, to come down behind its guard,
//!    where her back blows land);
//! 4. else closes in, facing it (standing, she blocks by herself); on a
//!    gunman, rolling aside when his gun is ready and aimed at her.
//!
//! Her tactics (`tactics.rs`) choose the foe — among a group, not one on
//! the floor while another stands near her (hitting it there, the rest
//! hit her: measured, `Knobs::leave`); a loose gun she picks up, and one
//! going for it is the foe (`guns.rs`).
//!
//! Her tunables are `Knobs` (`bot_knob`), for trying variants side by side
//! in the arenas. Footwork among a group (`manoeuvre.rs`, off) and
//! charging blows for their recovery did worse there.
//!
//! What lands is judged as the melee AI judges its own (`strikes.rs`).

mod manoeuvre;
mod strikes;

use crate::ai::melee::brain::{view, Output, View};
use crate::ai::melee::tables::MeleeState;
use crate::ai::perception::Relation;
use crate::ai::yaw_toward;
use crate::anim::input::key as k;
use crate::anim::throw;
use crate::anim::types::{st, ty, var};
use crate::world::chrphys::Env;
use crate::world::{World, PLAYER};

use strikes::{blows, incoming, Incoming};

/// Ticks before a clip ends that her next attack may be pressed (the melee
/// AI's queue window).
const QUEUE: u16 = 8;
/// Foes this near are watched for blows.
const WATCH: f32 = 40.0;
/// Nearer than this she stands her ground rather than run in.
const STAND: f32 = 12.0;
/// A gunman aimed this near at her (radians), his gun ready, she rolls
/// aside.
const AIMED: f32 = 0.2;
/// An armed foe this near she sets about disarming.
const DISARM_NEAR: f32 = 24.0;
/// A disarm is worth starting with a foe's blow this many ticks off.
const DISARM_FIRST: u16 = 3;
/// Running at a foe this far off (and squarely), she jumps in.
const JUMP_NEAR: f32 = 20.0;
const JUMP_FAR: f32 = 32.0;
/// How square she must face it to jump (radians).
const JUMP_AIM: f32 = 0.35;
/// In the air with no blow to land, she flips over a foe this far ahead
/// (along her flight), after this many ticks aloft.
const FLIP_AHEAD: (f32, f32) = (4.0, 26.0);
const FLIP_AFTER: u16 = 10;

/// Her brawl's tunables (`bot_knob`), for trying variants side by side.
#[derive(Clone, Copy, Debug)]
pub struct Knobs {
    /// Footwork among a group (`manoeuvre.rs`): 0 none, 1 back off, 2 line
    /// them up.
    pub mode: f32,
    /// Footwork gives way to a blow of hers landing within this many ticks.
    pub quick: f32,
    /// Foes this near count toward a group.
    pub group: f32,
    /// Lined up: all within this of the nearest's bearing (radians).
    pub lined: f32,
    /// Footwork only while the nearest is this far off or more.
    pub near: f32,
    /// She fights by her own judgement (not the paths) from this near.
    pub hand: f32,
    /// Among a group, a blow's recovery counts this many times over against
    /// it (its worth: damage over ticks to land plus recovery).
    pub recover: f32,
    /// Among a group (another on its feet near her), she leaves a foe on
    /// the floor for one standing (1; 0: she keeps hitting it).
    pub leave: f32,
}

impl Default for Knobs {
    fn default() -> Knobs {
        Knobs {
            mode: 0.0,
            quick: 6.0,
            group: 50.0,
            lined: 0.5,
            near: 0.0,
            hand: 30.0,
            recover: 0.0,
            leave: 1.0,
        }
    }
}

impl Knobs {
    /// Sets knob `name`; false if there is none so named.
    pub fn set(&mut self, name: &str, v: f32) -> bool {
        let knob = match name {
            "mode" => &mut self.mode,
            "quick" => &mut self.quick,
            "group" => &mut self.group,
            "lined" => &mut self.lined,
            "near" => &mut self.near,
            "hand" => &mut self.hand,
            "recover" => &mut self.recover,
            "leave" => &mut self.leave,
            _ => return false,
        };
        *knob = v;
        true
    }
}

/// Her decision this tick, fighting `foe`.
pub(super) fn decide(w: &World, foe: usize, knobs: &Knobs) -> Output {
    let env = Env::new(&w.quads, &w.doors.boxes);
    let nav = w.nav.as_deref();
    let me = view(&w.fighters, nav, &env, PLAYER, foe);
    let them = view(&w.fighters, nav, &env, foe, PLAYER);
    let mo = me.motion;
    let left = mo.length().saturating_sub(mo.frame);
    let free = !mo.current().is_atomic(mo.frame) || left <= QUEUE;
    // (Among several, a blow's recovery is her back turned to the rest.)
    let recover = if crowd(w, &me, knobs.group) >= 2 {
        knobs.recover
    } else {
        0.0
    };
    let best = if free {
        blows(&me, &them)
            .into_iter()
            .max_by(|a, b| a.worth(recover).total_cmp(&b.worth(recover)))
    } else {
        None
    };
    let face = Some(yaw_toward(me.feet, them.feet));
    let take = if free { disarm(w, &me, foe) } else { None };
    let threat = threat(w, &me, &env);
    if let Some((held, pressed)) = take {
        if threat.is_none_or(|(_, b)| b.ticks >= DISARM_FIRST) {
            return Output {
                held,
                pressed,
                face,
                fresh_attack: pressed != 0,
                ..Default::default()
            };
        }
    }
    if let Some((at, blow)) = threat {
        if free && best.is_none_or(|b| b.ticks >= blow.ticks) {
            return defend(&me, at, blow);
        }
    }
    let mut out = Output {
        face,
        ..Default::default()
    };
    let quick = best.is_some_and(|b| f32::from(b.ticks) <= knobs.quick);
    let footwork = if knobs.mode > 0.0 && free && mo.air.frames == 0 && !quick {
        manoeuvre::manoeuvre(w, &me, knobs)
    } else {
        None
    };
    if let Some((yaw, held)) = footwork {
        out.face = Some(yaw);
        out.held = held;
    } else if let Some(b) = best {
        out.held = b.rule.hold;
        out.pressed = b.rule.press;
        out.fresh_attack = b.rule.after == ty::NONE;
        if !b.aimed {
            out.face = None;
        }
    } else if !free {
        out.face = None;
    } else if mo.air.frames > 0 {
        out.face = None;
        if flip_over(&me, &them) {
            out.pressed = k::CROUCH;
        }
    } else if jump_in(&me, &them) {
        out.held = k::FORWARD;
        out.pressed = k::JUMP;
    } else if MeleeState::from_anim_state(mo.state) == MeleeState::Prone {
        out.pressed = k::FORWARD; // up
    } else if super::fight::armed(w, foe) && me.feet.distance(them.feet) > JUMP_FAR {
        (out.held, out.pressed) = dodge(w, foe);
    } else if me.feet.distance(them.feet) > STAND {
        out.held = k::FORWARD;
    }
    out
}

/// Taking an armed foe's gun: a standing punch or kick of hers that would
/// become a disarm throw now (the game's own throw choice,
/// `anim::throw::attempt`, with what she could throw last tick) → its keys;
/// running, in reach of one, she stops to stand (a running throw takes no
/// gun).
fn disarm(w: &World, me: &View, foe: usize) -> Option<(u32, u32)> {
    const GUN: u16 = var::RIGHTY_PISTOL | var::LEFTY_PISTOL | var::RIGHTY_RIFLE | var::LEFTY_RIFLE;
    let f = &w.fighters[foe];
    f.hand?;
    if f.motion.varient & GUN == 0 || f.feet().distance(me.feet) > DISARM_NEAR {
        return None;
    }
    let mo = me.motion;
    let sense = mo.throw_sense.as_ref()?;
    let takes = [(ty::PUNCH_FORWARD, k::PUNCH), (ty::KICK_FORWARD, k::KICK)]
        .into_iter()
        .find_map(|(strike, key)| {
            let (_, s) = throw::attempt(&mo.coll, strike, st::STANDING, mo.varient, sense)?;
            (s.target == foe && mo.coll.entries[s.target_clip].clip.varient & GUN != 0)
                .then_some(key)
        });
    let standing = MeleeState::from_anim_state(mo.state) == MeleeState::Standing;
    match takes {
        Some(key) if standing => Some((k::FORWARD, key)),
        Some(_) => Some((0, 0)),
        None => None,
    }
}

/// Her keys running at a gunman: on, and aside in a roll when his gun is
/// ready and aimed at her (the side changing every second).
fn dodge(w: &World, foe: usize) -> (u32, u32) {
    let g = &w.fighters[foe];
    let ready = g.hand.is_some_and(|i| w.armory.weapons[i].chamber == 0);
    let to_her = yaw_toward(g.feet(), w.fighters[PLAYER].feet());
    let aimed = crate::angle::wrap_pi(to_her - g.facing.aim()).abs() < AIMED;
    if ready && aimed {
        let side = if (w.now / 60) % 2 == 0 {
            k::STEP_LEFT
        } else {
            k::STEP_RIGHT
        };
        (side, k::CROUCH)
    } else {
        (k::FORWARD, 0)
    }
}

/// Whether she jumps at `them`: running at it, squarely, from the jumping
/// distance.
fn jump_in(me: &View, them: &View) -> bool {
    let d = me.feet.distance(them.feet);
    let off = crate::angle::wrap_pi(yaw_toward(me.feet, them.feet) - me.facing).abs();
    MeleeState::from_anim_state(me.motion.state) == MeleeState::Running
        && (JUMP_NEAR..=JUMP_FAR).contains(&d)
        && off <= JUMP_AIM
}

/// Whether, aloft, she flips over `them` (to come down behind its guard):
/// it is ahead along her flight, set to block her.
fn flip_over(me: &View, them: &View) -> bool {
    let rel = glam::Quat::from_rotation_y(-me.facing) * (them.feet - me.feet);
    let blocking = them.could_block.high || them.could_block.low;
    blocking
        && me.motion.air.frames >= FLIP_AFTER
        && (FLIP_AHEAD.0..=FLIP_AHEAD.1).contains(&rel.z)
        && rel.x.abs() <= 10.0
}

/// How many foes on their feet stand within `near` of her.
fn crowd(w: &World, me: &View, near: f32) -> usize {
    let team = w.fighters[PLAYER].team();
    w.fighters
        .iter()
        .enumerate()
        .filter(|&(j, f)| {
            j != PLAYER
                && f.alive()
                && f.team().regards(team) != Relation::Friend
                && MeleeState::from_anim_state(f.motion.state) != MeleeState::Prone
                && f.feet().distance(me.feet) <= near
        })
        .count()
}

/// The first blow of a foe's that would land on her, and where it comes
/// from.
fn threat(w: &World, me: &View, env: &Env) -> Option<(glam::Vec3, Incoming)> {
    let nav = w.nav.as_deref();
    let team = w.fighters[PLAYER].team();
    (0..w.fighters.len())
        .filter(|&j| j != PLAYER)
        .filter(|&j| {
            let f = &w.fighters[j];
            f.alive()
                && f.team().regards(team) != Relation::Friend
                && f.feet().distance(me.feet) <= WATCH
        })
        .filter_map(|j| {
            let them = view(&w.fighters, nav, env, j, PLAYER);
            incoming(me, &them).map(|b| (them.feet, b))
        })
        .min_by_key(|(_, b)| b.ticks)
}

/// Meets a blow from `at`: blocks it facing it (crouched for a low one), or
/// rolls back from one that can't be blocked.
fn defend(me: &View, at: glam::Vec3, blow: Incoming) -> Output {
    let face = Some(yaw_toward(me.feet, at));
    let (held, pressed) = if !blow.blockable() {
        (k::BACKWARD, k::CROUCH)
    } else if blow.low() {
        (k::CROUCH, 0)
    } else {
        (0, 0)
    };
    Output {
        held,
        pressed,
        face,
        ..Default::default()
    }
}
