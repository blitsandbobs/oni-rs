//! Her footwork among several foes (`Knobs::mode`, off: in the arenas
//! each way did worse — backing off costs her blows, the AI groups close
//! round again, and near them stepping round one is walking into blows):
//! with two or more on their feet near her and not lined up in front, she
//! moves till they are.
//!
//! - **Back** (`Knobs::mode` 1): she backs away from them, facing them.
//!   Backing off is a guard (`Motion::defensive`: it blocks as standing
//!   does), and the foes, following, fall in before her.
//! - **Line up** (mode 2): she steps round the nearest, facing it, till
//!   the others stand behind it — it is in their way.
//!
//! Only while they are still coming (the nearest `Knobs::near` off or
//! more): among them, it is a blow from behind she steps into.
//!
//! Never into a wall or over a ledge (the melee AI's own floor probe).

use glam::{Quat, Vec3};

use crate::ai::melee::brain::{movement_safety, View};
use crate::ai::melee::tables::MeleeState;
use crate::ai::perception::Relation;
use crate::ai::yaw_toward;
use crate::angle::{wrap_pi, yaw_of};
use crate::anim::input::key as k;
use crate::world::{World, PLAYER};

use super::Knobs;

/// How far along the way she means to go must be clear.
const CLEAR: f32 = 20.0;
/// The ways she tries, from the one she wants (radians).
const TURNS: [f32; 7] = [0.0, 0.5, -0.5, 1.0, -1.0, 1.5, -1.5];

/// Her footwork now, if any: where she faces, the keys she holds.
pub(super) fn manoeuvre(w: &World, me: &View, knobs: &Knobs) -> Option<(f32, u32)> {
    let team = w.fighters[PLAYER].team();
    let foes: Vec<(Vec3, f32)> = (0..w.fighters.len())
        .filter(|&j| j != PLAYER)
        .filter_map(|j| {
            let f = &w.fighters[j];
            let d = f.feet().distance(me.feet);
            let up = MeleeState::from_anim_state(f.motion.state) != MeleeState::Prone;
            (f.alive() && up && f.team().regards(team) != Relation::Friend && d <= knobs.group)
                .then_some((f.feet(), d))
        })
        .collect();
    if foes.len() < 2 {
        return None;
    }
    let &(nearest, d0) = foes.iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    let ahead = yaw_toward(me.feet, nearest);
    let (outlier, spread) = foes
        .iter()
        .map(|&(p, _)| (p, wrap_pi(yaw_toward(me.feet, p) - ahead).abs()))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    if spread <= knobs.lined || d0 < knobs.near {
        return None;
    }
    if knobs.mode >= 2.0 {
        // (Where the outlier stands behind the nearest: beyond it from the
        // outlier, as far from it as she is.)
        let behind = (nearest - outlier).with_y(0.0).normalize_or_zero();
        let spot = nearest + behind * d0;
        let want = yaw_toward(me.feet, spot);
        let dir = clear(me, want)?;
        return Some((ahead, keys(ahead, dir)));
    }
    // (Their middle, the nearer ones counting more.)
    let (sum, weight) = foes.iter().fold((Vec3::ZERO, 0.0), |(s, n), &(p, d)| {
        let k = 1.0 / d.max(4.0);
        (s + p * k, n + k)
    });
    let away = yaw_toward(sum / weight, me.feet);
    let dir = clear(me, away)?;
    Some((yaw_of(-dir), k::BACKWARD))
}

/// The nearest clear way to `want` (a yaw), as a direction.
fn clear(me: &View, want: f32) -> Option<Vec3> {
    TURNS.iter().find_map(|&turn| {
        let a = want + turn;
        let dir = Vec3::new(a.sin(), 0.0, a.cos());
        (movement_safety(me, dir, CLEAR) >= 1.0).then_some(dir)
    })
}

/// The keys that move her along `dir` facing `face`.
fn keys(face: f32, dir: Vec3) -> u32 {
    let local = Quat::from_rotation_y(-face) * dir;
    let mut held = 0;
    if local.z > 0.38 {
        held |= k::FORWARD;
    } else if local.z < -0.38 {
        held |= k::BACKWARD;
    }
    // (Her left is +x, turned to her facing.)
    if local.x > 0.38 {
        held |= k::STEP_LEFT;
    } else if local.x < -0.38 {
        held |= k::STEP_RIGHT;
    }
    held
}
