//! What she sees of a fight, as numbers (most within -1..1): the inputs of
//! a net that picks her action (`actions.rs`), and what a recording of the
//! brawl's own choices writes (`bot_record`). From her point of view: other
//! places turned to her facing, and the hard part — which of her blows would
//! land, and when a foe's would — worked out as the brawl works it out.

use glam::{Quat, Vec3};

use crate::ai::melee::brain::{fall_danger, floor_probe, View};
use crate::ai::melee::tables::MeleeState;
use crate::ai::perception::Relation;
use crate::ai::yaw_toward;
use crate::angle::wrap_pi;
use crate::anim::reaction;
use crate::anim::types::{st, ty};
use crate::world::fighter::Fighter;
use crate::world::{World, PLAYER};

use super::actions::Action;
use super::strikes::{Blow, Incoming};

/// How many numbers.
pub const SIZE: usize = SELF + THREAT + OPTIONS + FOE + OTHERS * OTHER + WALLS + GUN;
const SELF: usize = 13;
const THREAT: usize = 4;
/// The actions that can be blows — the strikes, the slide, the flip — and
/// for each: how soon one lands, for how much.
const STRIKING: [Action; 17] = [
    Action::PunchCombo,
    Action::Punch,
    Action::KickCombo,
    Action::Kick,
    Action::PunchForward,
    Action::KickForward,
    Action::KickForwardCombo,
    Action::PunchBack,
    Action::KickBack,
    Action::PunchLeft,
    Action::KickLeft,
    Action::PunchRight,
    Action::KickRight,
    Action::PunchLow,
    Action::KickLow,
    Action::RollForward,
    Action::Flip,
];
const OPTIONS: usize = 2 * STRIKING.len();
const FOE: usize = 14;
/// The other foes seen (nearest first), and the numbers of each.
const OTHERS: usize = 2;
const OTHER: usize = 7;
const WALLS: usize = 8;
/// Her gun (last: a net from before it reads the numbers before them).
const GUN: usize = 8;

/// Distances are seen in these units.
const NEAR: f32 = 50.0;
const FAR: f32 = 100.0;
/// Ticks are seen in these.
const SOON: f32 = 30.0;
/// Others this far off are not seen.
const SEEN: f32 = 80.0;
/// Walls this far off are as none.
const WALL: f32 = 40.0;
/// A foe's distance, for shooting, is seen in these.
const RANGE: f32 = 300.0;

/// What she sees: `me` and `them` (her foe), the first foe blow coming at
/// her, her blows that would land now, and whether she is free to act.
pub fn observe(
    w: &World,
    me: &View,
    them: &View,
    threat: Option<(Vec3, Incoming)>,
    blows: &[Blow],
    free: bool,
) -> Vec<f32> {
    let mut o = Vec::with_capacity(SIZE);
    herself(&mut o, w, me, free);
    coming(&mut o, threat);
    options(&mut o, blows);
    foe(&mut o, w, me, them);
    others(&mut o, w, me, them.index);
    walls(&mut o, me);
    gun(&mut o, w, me, them);
    debug_assert_eq!(o.len(), SIZE);
    o
}

fn flag(b: bool) -> f32 {
    if b {
        1.0
    } else {
        0.0
    }
}

fn health(f: &Fighter) -> f32 {
    f.hp.max(0) as f32 / f.max_hp.max(1) as f32
}

/// Her health, a slot once her hypos (always 0 now: the brawl doesn't heal
/// her, and the arenas gave her none, so a net read an untrained weight
/// there when a level did — kept for the nets' layout), body state,
/// whether she can act and how soon.
fn herself(o: &mut Vec<f32>, w: &World, me: &View, free: bool) {
    let f = &w.fighters[PLAYER];
    let m = me.motion;
    let state = MeleeState::from_anim_state(m.state);
    use MeleeState::*;
    let running = matches!(
        state,
        Running
            | RunStart
            | RunningBack
            | RunBackStart
            | RunningLeft
            | RunLeftStart
            | RunningRight
            | RunRightStart
    );
    let left = m.length().saturating_sub(m.frame);
    o.extend([
        health(f),
        0.0,
        flag(m.air.frames > 0),
        flag(state == Standing),
        flag(matches!(state, Crouching | CrouchStart)),
        flag(running),
        flag(state == Prone),
        flag(reaction::is_victim(m.kind) || m.stun.hit > 0 || m.stun.stagger > 0),
        flag(free),
        (f32::from(left) / SOON).min(1.0),
        flag(m.last_attack != ty::NONE),
        flag(m.kind == ty::BLOCK),
        flag(m.invulnerable()),
    ]);
}

/// The first foe blow coming at her: how soon, low, unblockable.
fn coming(o: &mut Vec<f32>, threat: Option<(Vec3, Incoming)>) {
    match threat {
        Some((_, b)) => o.extend([
            1.0,
            1.0 - (f32::from(b.ticks) / SOON).min(1.0),
            flag(b.low()),
            flag(!b.blockable()),
        ]),
        None => o.extend([0.0; THREAT]),
    }
}

/// For each action that can be a blow: the soonest of hers that lands (1
/// now, 0 none), and its damage.
fn options(o: &mut Vec<f32>, blows: &[Blow]) {
    let mut best = [(0.0f32, 0.0f32); STRIKING.len()];
    for b in blows {
        let action = Action::of_rule(&b.rule);
        let Some(i) = STRIKING.iter().position(|&a| a == action) else {
            continue;
        };
        let soon = 1.0 - (f32::from(b.ticks) / SOON).min(1.0) * 0.9;
        if soon > best[i].0 {
            best[i] = (soon, (f32::from(b.damage) / SOON).min(1.0));
        }
    }
    o.extend(best.iter().flat_map(|&(s, d)| [s, d]));
}

/// `p` from her place, turned to her facing (x her left, z ahead).
fn relative(me: &View, p: Vec3) -> Vec3 {
    Quat::from_rotation_y(-me.facing) * (p - me.feet)
}

/// Whether `f` is in an attack, not yet past its last blow.
fn striking(f: &Fighter) -> bool {
    let m = &f.motion;
    m.current()
        .attacks
        .iter()
        .any(|a| m.frame <= a.last_damage_frame)
}

/// Whether `f` lies on the floor.
fn fallen(f: &Fighter) -> bool {
    matches!(f.motion.state, st::FALLEN_BACK | st::FALLEN_FRONT)
}

/// Her foe: where, which way it faces from her, what it does, its health
/// and gun.
fn foe(o: &mut Vec<f32>, w: &World, me: &View, them: &View) {
    let f = &w.fighters[them.index];
    let rel = relative(me, them.feet);
    // (Its facing, from the way to her: 0 facing her.)
    let turned = wrap_pi(them.facing - yaw_toward(them.feet, me.feet));
    let to_her = yaw_toward(f.feet(), me.feet);
    let aimed = wrap_pi(to_her - f.facing.aim()).abs() < 0.2;
    let ready = f.hand.is_some_and(|i| w.armory.weapons[i].chamber == 0);
    let state = MeleeState::from_anim_state(f.motion.state);
    o.extend([
        (rel.x / NEAR).clamp(-1.0, 1.0),
        (rel.z / NEAR).clamp(-1.0, 1.0),
        (me.feet.distance(them.feet) / FAR).min(1.0),
        turned.sin(),
        turned.cos(),
        flag(striking(f)),
        flag(them.could_block.high),
        flag(them.could_block.low),
        flag(fallen(f)),
        flag(f.motion.invulnerable()),
        flag(matches!(state, MeleeState::Running | MeleeState::RunStart)),
        health(f),
        flag(w.can_shoot(them.index)),
        flag(w.can_shoot(them.index) && ready && aimed),
    ]);
}

/// The nearest other foes (within `SEEN`): where, striking at her, on the
/// floor, armed.
fn others(o: &mut Vec<f32>, w: &World, me: &View, foe: usize) {
    let team = w.fighters[PLAYER].team();
    let mut near: Vec<(usize, f32)> = (0..w.fighters.len())
        .filter(|&j| j != PLAYER && j != foe)
        .filter(|&j| {
            let f = &w.fighters[j];
            f.alive() && !f.passive && f.team().regards(team) == Relation::Hostile
        })
        .map(|j| (j, w.fighters[j].feet().distance(me.feet)))
        .filter(|&(_, d)| d <= SEEN)
        .collect();
    near.sort_by(|a, b| a.1.total_cmp(&b.1));
    for k in 0..OTHERS {
        let Some(&(j, d)) = near.get(k) else {
            o.extend([0.0; OTHER]);
            continue;
        };
        let f = &w.fighters[j];
        let rel = relative(me, f.feet());
        let facing_her = wrap_pi(yaw_toward(f.feet(), me.feet) - f.facing.facing).abs() < 1.0;
        o.extend([
            1.0,
            (rel.x / NEAR).clamp(-1.0, 1.0),
            (rel.z / NEAR).clamp(-1.0, 1.0),
            (d / FAR).min(1.0),
            flag(striking(f) && facing_her),
            flag(fallen(f)),
            flag(w.can_shoot(j)),
        ]);
    }
}

/// How far the floor runs (to a wall or a drop) in 8 ways round her, from
/// ahead (1: `WALL` or more).
fn walls(o: &mut Vec<f32>, me: &View) {
    for i in 0..WALLS {
        let a = me.facing + i as f32 * std::f32::consts::TAU / WALLS as f32;
        let dir = Vec3::new(a.sin(), 0.0, a.cos());
        let p = floor_probe(me, dir, WALL, fall_danger(me));
        let d = p.ledge.map_or(p.free, |l| l.min(p.free));
        o.push((d / WALL).clamp(0.0, 1.0));
    }
}

/// Her gun: whether she can shoot (loaded, or a reload with her), the
/// rounds in it (a share of a full load), whether she has a reload,
/// whether it is ready to fire now, whether her foe is in her line of
/// fire, and how far off it is (in `RANGE`); whether one is holstered,
/// and whether that one can shoot.
fn gun(o: &mut Vec<f32>, w: &World, me: &View, them: &View) {
    let f = &w.fighters[PLAYER];
    let stowed = [
        flag(f.holster.is_some()),
        flag(super::super::guns::stowed_loaded(w)),
    ];
    let Some(i) = f.hand else {
        o.extend([0.0; GUN - 2]);
        o.extend(stowed);
        return;
    };
    let g = &w.armory.weapons[i];
    o.extend([
        flag(w.can_shoot(PLAYER)),
        f32::from(g.ammo) / f32::from(g.class.max_ammo.max(1)),
        flag(w.has_reload(PLAYER, i)),
        flag(super::super::guns::ready(w)),
        flag(super::super::guns::clear(w, them.index)),
        (me.feet.distance(them.feet) / RANGE).min(1.0),
    ]);
    o.extend(stowed);
}
