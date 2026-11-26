//! Her own hand-to-hand fighting, in place of the melee AI (`bot_brawl`):
//! each tick she
//!
//! 1. defends against the first foe's blow that would land on her (blocks
//!    it, crouching for a low one; rolls back from one that can't be
//!    blocked), unless a blow of hers lands first;
//! 2. else strikes with the best of her attacks that would land on her foe
//!    now — any move she has from where she stands, a combo's next blow, a
//!    low one at a foe on the floor — the most damage a tick;
//! 3. else closes in, facing it (standing, she blocks by herself).
//!
//! What lands is judged as the melee AI judges its own (`strikes.rs`).

mod strikes;

use crate::ai::melee::brain::{view, Output, View};
use crate::ai::melee::tables::MeleeState;
use crate::ai::perception::Relation;
use crate::ai::yaw_toward;
use crate::anim::input::key as k;
use crate::anim::types::ty;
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

/// Her decision this tick, fighting `foe`.
pub(super) fn decide(w: &World, foe: usize) -> Output {
    let env = Env::new(&w.quads, &w.doors.boxes);
    let nav = w.nav.as_deref();
    let me = view(&w.fighters, nav, &env, PLAYER, foe);
    let them = view(&w.fighters, nav, &env, foe, PLAYER);
    let mo = me.motion;
    let left = mo.length().saturating_sub(mo.frame);
    let free = !mo.current().is_atomic(mo.frame) || left <= QUEUE;
    let best = if free {
        blows(&me, &them)
            .into_iter()
            .max_by(|a, b| a.worth().total_cmp(&b.worth()))
    } else {
        None
    };
    let face = Some(yaw_toward(me.feet, them.feet));
    if let Some((at, blow)) = threat(w, &me, &env) {
        if free && best.is_none_or(|b| b.ticks >= blow.ticks) {
            return defend(&me, at, blow);
        }
    }
    let mut out = Output {
        face,
        ..Default::default()
    };
    if let Some(b) = best {
        out.held = b.rule.hold;
        out.pressed = b.rule.press;
        out.fresh_attack = b.rule.after == ty::NONE;
        if !b.aimed {
            out.face = None;
        }
    } else if !free {
        out.face = None;
    } else if MeleeState::from_anim_state(mo.state) == MeleeState::Prone {
        out.pressed = k::FORWARD; // up
    } else if me.feet.distance(them.feet) > STAND {
        out.held = k::FORWARD;
    }
    out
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
