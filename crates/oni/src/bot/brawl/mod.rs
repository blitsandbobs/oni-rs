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
//! 4. else drops a gun with nothing left to shoot; stows hers with a foe
//!    close (`Knobs::stow`), draws it again with none;
//! 5. else, her gun ready (or empty, to reload) and her foe in her line
//!    of fire, shoots it (`Knobs::shoot`: from this far) — between shots
//!    (a slow gun's chambering) she moves on as below;
//! 6. else closes in, facing it (standing, she blocks by herself); on a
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

pub mod actions;
pub mod observe;
mod strikes;

use crate::ai::melee::brain::{movement_safety, view, Output, View};
use crate::ai::melee::tables::MeleeState;
use crate::ai::perception::Relation;
use crate::ai::yaw_toward;
use crate::anim::throw;
use crate::anim::types::{st, ty, var};
use crate::world::chrphys::Env;
use crate::world::{World, PLAYER};

use std::io::Write;

use super::Bot;
use actions::Action;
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
    /// Foes this near count toward a group.
    pub group: f32,
    /// She fights by her own judgement (not the paths) from this near.
    pub hand: f32,
    /// Among a group, a blow's recovery counts this many times over against
    /// it (its worth: damage over ticks to land plus recovery).
    pub recover: f32,
    /// Among a group (another on its feet near her), she leaves a foe on
    /// the floor for one standing (1; 0: she keeps hitting it).
    pub leave: f32,
    /// Ticks before a clip ends that her next attack may be pressed.
    pub queue: f32,
    /// Her gun loaded and her foe in her line of fire this far off or more
    /// (and no blow of hers landing), she shoots it.
    pub shoot: f32,
    /// A foe on its feet this near, she stows her gun (0: never); none
    /// within half as far again, she draws it. (Measured even with never,
    /// 12–20; worse at 30: kept for a net to learn a use for.)
    pub stow: f32,
}

impl Default for Knobs {
    fn default() -> Knobs {
        Knobs {
            group: 50.0,
            hand: 30.0,
            recover: 0.0,
            leave: 1.0,
            queue: f32::from(QUEUE),
            shoot: 0.0,
            stow: 12.0,
        }
    }
}

impl Knobs {
    /// Sets knob `name`; false if there is none so named.
    pub fn set(&mut self, name: &str, v: f32) -> bool {
        let knob = match name {
            "group" => &mut self.group,
            "hand" => &mut self.hand,
            "recover" => &mut self.recover,
            "leave" => &mut self.leave,
            "queue" => &mut self.queue,
            "shoot" => &mut self.shoot,
            "stow" => &mut self.stow,
            _ => return false,
        };
        *knob = v;
        true
    }
}

/// Her decision this tick, fighting `foe`: the action she takes, as keys —
/// by her rules (or a teacher net and her rules' gun actions,
/// `bot_teacher`), or by the bot's net if it has one (`bot_net`); and,
/// recording, what she saw and what she is taught, a line (`observe.rs`).
pub(super) fn decide(w: &World, foe: usize, bot: &Bot) -> Output {
    let env = Env::new(&w.quads, &w.doors.boxes);
    let nav = w.nav.as_deref();
    let me = view(&w.fighters, nav, &env, PLAYER, foe);
    let them = view(&w.fighters, nav, &env, foe, PLAYER);
    let threat = threat(w, &me, &env);
    let mo = me.motion;
    let left = mo.length().saturating_sub(mo.frame);
    let free = !mo.current().is_atomic(mo.frame) || f32::from(left) <= bot.knobs.queue;
    let blows = if free {
        let turn = turn(w);
        let mut out = blows(&me, &them, turn);
        for j in others_near(w, &me, foe) {
            out.extend(blows(&me, &view(&w.fighters, nav, &env, j, PLAYER), turn));
        }
        out
    } else {
        Vec::new()
    };
    let seen = (free && (bot.net.is_some() || bot.teacher.is_some() || bot.record.is_some()))
        .then(|| observe::observe(w, &me, &them, threat, &blows, free));
    let pick = |net: &oni_net::Net, seen: &[f32]| {
        net.choose(seen, |i| i < actions::ALL.len())
            .map_or(Action::Wait, |i| actions::ALL[i])
    };
    let rules = || choose(w, foe, &bot.knobs, &me, &them, threat, &blows, free);
    // What she is taught: her rules' action; or, with a teacher net
    // (`bot_teacher`), its — but her rules' where they take a gun action.
    let taught = || match (&bot.teacher, &seen) {
        (Some(t), Some(seen)) => Some(rules())
            .filter(|a| a.gun())
            .unwrap_or_else(|| pick(t, seen)),
        (Some(_), None) => Action::Wait,
        _ => rules(),
    };
    let action = match (&bot.net, &seen) {
        (Some(net), Some(seen)) => pick(net, seen),
        (Some(_), None) => Action::Wait,
        _ => taught(),
    };
    if let (Some(r), Some(seen)) = (&bot.record, &seen) {
        // (The label is what she is taught — the net playing or not: where
        // the net leads her, the teacher says what was right.)
        let label = match bot.net {
            Some(_) => taught(),
            None => action,
        };
        let mut line = label.index().to_string();
        for x in seen {
            line.push_str(&format!(" {x:.3}"));
        }
        let _ = writeln!(r.borrow_mut(), "{line}");
    }
    if free {
        bot.last.set(Some(action));
    }
    let foe_yaw = yaw_toward(me.feet, them.feet);
    // (A strike that lands, on whomever: facing as it was judged.)
    let aim = blows
        .iter()
        .filter(|b| Action::of_rule(&b.rule) == action)
        .min_by_key(|b| b.ticks)
        .map_or(foe_yaw, |b| b.aim);
    let mut out = action.output(actions::Aim {
        foe: aim,
        threat: threat.map(|(at, _)| yaw_toward(me.feet, at)),
        away: if action.evades() {
            away(w, &me)
        } else {
            foe_yaw
        },
    });
    match action {
        Action::Shoot => {
            (out.held, out.pressed) = super::guns::trigger(w, foe);
            out.face = super::guns::facing(w, foe).or(out.face);
        }
        Action::Stow | Action::Draw => {
            out.pressed = super::guns::swap_keys(w, action == Action::Stow);
        }
        _ => {}
    }
    out
}

/// The other foes on their feet within `WATCH` of her (besides her foe):
/// her blows may land on them too.
fn others_near(w: &World, me: &View, foe: usize) -> Vec<usize> {
    let team = w.fighters[PLAYER].team();
    (0..w.fighters.len())
        .filter(|&j| j != PLAYER && j != foe)
        .filter(|&j| {
            let f = &w.fighters[j];
            f.alive()
                && f.team().regards(team) == Relation::Hostile
                && MeleeState::from_anim_state(f.motion.state) != MeleeState::Prone
                && f.feet().distance(me.feet) <= WATCH
        })
        .collect()
}

/// How far she turns in a tick (her AI's turn, `Fighter::follow`): none
/// in a move she can't turn in.
fn turn(w: &World) -> f32 {
    let f = &w.fighters[PLAYER];
    if crate::anim::decide::cannot_turn(&f.motion, false) {
        0.0
    } else {
        crate::ai::MAX_TURN * f.class.class_combat.turning_nimbleness
    }
}

/// The way off from the foes near her (each pushing her the harder the
/// nearer), turned to open floor: of 16 ways, the one most that way whose
/// floor runs on clear.
fn away(w: &World, me: &View) -> f32 {
    const AHEAD: f32 = 30.0;
    let team = w.fighters[PLAYER].team();
    let push: glam::Vec3 = w
        .fighters
        .iter()
        .enumerate()
        .filter(|&(j, f)| j != PLAYER && f.alive() && f.team().regards(team) == Relation::Hostile)
        .map(|(_, f)| {
            let off = (me.feet - f.feet()) * glam::Vec3::new(1.0, 0.0, 1.0);
            off / off.length_squared().max(1.0)
        })
        .sum();
    let want = yaw_toward(me.feet, me.feet + push);
    (0..16)
        .map(|i| want + i as f32 * std::f32::consts::TAU / 16.0)
        .max_by(|&a, &b| {
            let score = |y: f32| {
                let dir = glam::Vec3::new(y.sin(), 0.0, y.cos());
                (y - want).cos() + 2.0 * movement_safety(me, dir, AHEAD)
            };
            score(a).total_cmp(&score(b))
        })
        .unwrap_or(want)
}

/// The action she takes, fighting `them`, with the first foe's blow coming
/// at her (and from where).
#[allow(clippy::too_many_arguments)]
fn choose(
    w: &World,
    foe: usize,
    knobs: &Knobs,
    me: &View,
    them: &View,
    threat: Option<(glam::Vec3, Incoming)>,
    blows: &[strikes::Blow],
    free: bool,
) -> Action {
    let mo = me.motion;
    if !free {
        return Action::Wait;
    }
    // (Among several, a blow's recovery is her back turned to the rest.)
    let recover = if crowd(w, me, knobs.group) >= 2 {
        knobs.recover
    } else {
        0.0
    };
    let best = blows
        .iter()
        .copied()
        .max_by(|a, b| a.worth(recover).total_cmp(&b.worth(recover)));
    if let Some(take) = disarm(w, me, foe) {
        if threat.is_none_or(|(_, b)| b.ticks >= DISARM_FIRST) {
            return take;
        }
    }
    if let Some((_, blow)) = threat {
        if best.is_none_or(|b| b.ticks >= blow.ticks) {
            return defend(blow);
        }
    }
    let d = me.feet.distance(them.feet);
    if let Some(b) = best {
        Action::of_rule(&b.rule)
    } else if mo.air.frames > 0 {
        if flip_over(me, them) {
            Action::Flip
        } else {
            Action::Wait
        }
    } else if let Some(a) = gun_in_hand(w, me, foe, knobs) {
        a
    } else if d >= knobs.shoot && shoots(w, foe) {
        Action::Shoot
    } else if jump_in(me, them) {
        Action::JumpIn
    } else if MeleeState::from_anim_state(mo.state) == MeleeState::Prone {
        Action::GetUp
    } else if super::fight::armed(w, foe) && d > JUMP_FAR {
        dodge(w, foe)
    } else if d > STAND {
        Action::StepIn
    } else {
        Action::Stand
    }
}

/// Taking an armed foe's gun: a standing punch or kick of hers that would
/// become a disarm throw now (the game's own throw choice,
/// `anim::throw::attempt`, with what she could throw last tick) → its keys;
/// running, in reach of one, she stops to stand (a running throw takes no
/// gun).
fn disarm(w: &World, me: &View, foe: usize) -> Option<Action> {
    const GUN: u16 = var::RIGHTY_PISTOL | var::LEFTY_PISTOL | var::RIGHTY_RIFLE | var::LEFTY_RIFLE;
    let f = &w.fighters[foe];
    f.hand?;
    if f.motion.varient & GUN == 0 || f.feet().distance(me.feet) > DISARM_NEAR {
        return None;
    }
    let mo = me.motion;
    let sense = mo.throw_sense.as_ref()?;
    let takes = [
        (ty::PUNCH_FORWARD, Action::PunchForward),
        (ty::KICK_FORWARD, Action::KickForward),
    ]
    .into_iter()
    .find_map(|(strike, action)| {
        let (_, s) = throw::attempt(&mo.coll, strike, st::STANDING, mo.varient, sense)?;
        (s.target == foe && mo.coll.entries[s.target_clip].clip.varient & GUN != 0)
            .then_some(action)
    });
    let standing = MeleeState::from_anim_state(mo.state) == MeleeState::Standing;
    match takes {
        Some(action) if standing => Some(action),
        Some(_) => Some(Action::Stand),
        None => None,
    }
}

/// Her keys running at a gunman: on, and aside in a roll when his gun is
/// ready and aimed at her (the side changing every second).
fn dodge(w: &World, foe: usize) -> Action {
    let g = &w.fighters[foe];
    let ready = g.hand.is_some_and(|i| w.armory.weapons[i].chamber == 0);
    let to_her = yaw_toward(g.feet(), w.fighters[PLAYER].feet());
    let aimed = crate::angle::wrap_pi(to_her - g.facing.aim()).abs() < AIMED;
    if !(ready && aimed) {
        Action::StepIn
    } else if (w.now / 60) % 2 == 0 {
        Action::RollLeft
    } else {
        Action::RollRight
    }
}

/// Her gun handled: one with nothing left to shoot dropped; a loaded one
/// stowed with a foe on its feet within `Knobs::stow`, drawn again with
/// none within half as far again and her foe in her line of fire.
fn gun_in_hand(w: &World, me: &View, foe: usize, knobs: &Knobs) -> Option<Action> {
    let f = &w.fighters[PLAYER];
    if f.hand.is_some() && !w.can_shoot(PLAYER) {
        return Some(Action::Drop);
    }
    if knobs.stow <= 0.0 {
        return None;
    }
    if f.hand.is_some() && crowd(w, me, knobs.stow) > 0 {
        Some(Action::Stow)
    } else if f.hand.is_none()
        && super::guns::stowed_loaded(w)
        && crowd(w, me, knobs.stow * 1.5) == 0
        && super::guns::clear(w, foe)
    {
        Some(Action::Draw)
    } else {
        None
    }
}

/// Whether she shoots `foe`: her gun ready to fire, or empty with a
/// reload (between shots she moves as she would unarmed), it in her line
/// of fire (`guns::clear`).
fn shoots(w: &World, foe: usize) -> bool {
    w.can_shoot(PLAYER) && super::guns::wants(w) && super::guns::clear(w, foe)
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

/// Meets a blow: blocks it facing it (crouched for a low one), or rolls
/// back from one that can't be blocked.
fn defend(blow: Incoming) -> Action {
    if !blow.blockable() {
        Action::RollBack
    } else if blow.low() {
        Action::CrouchBlock
    } else {
        Action::Block
    }
}
