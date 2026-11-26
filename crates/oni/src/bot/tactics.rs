//! Her tactics: whom she fights among several. The melee AI fights one
//! foe at a time and waits while it lies on the floor; she turns instead
//! to the foe about to hit her, or to one still standing, and comes back
//! when it is up. Judged in the arenas (`arena/`).

use crate::ai::melee::tables::MeleeState;
use crate::ai::perception::forward;
use crate::world::fighter::Fighter;
use crate::world::{World, PLAYER};

use super::fight::{armed, CLOSE};
use super::Bot;

/// A foe this near, winding up or striking at her, is the one to answer.
const THREAT: f32 = 40.0;
/// While hers is down she turns to a standing foe this near.
const STANDING: f32 = 60.0;
/// Ticks she keeps to a foe she turned to, unless it goes down (no
/// flitting between two).
const KEEP: i64 = 20;
/// Brawling, with an unarmed foe this near she fights it before a gunman.
const PRESSED: f32 = 45.0;
/// How square a foe must face her to strike her (the cosine).
const FACING: f32 = 0.5;

/// The foe she fights among `foes` (with how far each is): a shooter
/// first (brawling, unless an unarmed foe is near her); then one about to hit her; then, hers down, one standing; else
/// hers, or the nearest standing.
pub(super) fn choose(w: &World, bot: &Bot, foes: &[(usize, f32)]) -> Option<usize> {
    let cur = bot
        .fighting
        .map(|(j, _)| j)
        .filter(|&j| foes.iter().any(|&(k, _)| k == j));
    let nearest = |keep: &dyn Fn(usize, f32) -> bool| {
        foes.iter()
            .filter(|&&(j, d)| keep(j, d))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|&(j, _)| j)
    };
    // (Brawling, not past a foe at her elbow: it would hit her running.)
    let pressed = bot.brawl && foes.iter().any(|&(j, d)| d <= PRESSED && !armed(w, j));
    if let Some(s) = nearest(&|j, _| armed(w, j)) {
        if cur.is_none_or(|c| !armed(w, c)) && !pressed {
            return Some(s);
        }
    }
    // (Brawling, one going for a loose gun gets her fist: `guns.rs`.)
    if bot.brawl {
        if let Some(j) = super::guns::reaching(w, foes) {
            return Some(j);
        }
    }
    let settled = w.now - bot.switched >= KEEP;
    // (Fighting by her own judgement she can hit a foe on the floor: only
    // one getting up, beyond harm, is down to her.)
    // (Unless another stands near her, with her `leave` knob: hitting the
    // one on the floor, the rest hit her — arena/results/.)
    let others_up = foes
        .iter()
        .filter(|&&(j, d)| d <= bot.knobs.group && !down(&w.fighters[j]))
        .count();
    let leave = bot.knobs.leave > 0.0 && others_up >= 1;
    let down = |j: usize| {
        let f = &w.fighters[j];
        if bot.brawl && !leave {
            f.motion.invulnerable()
        } else {
            down(f)
        }
    };
    let cur_down = cur.is_some_and(down);
    if settled || cur_down {
        let threat = |j: usize, d: f32| d <= THREAT && threatens(w, j);
        if cur.is_none_or(|c| !threat(c, 0.0)) {
            if let Some(t) = nearest(&threat) {
                return Some(t);
            }
        }
        if cur_down {
            if let Some(s) = nearest(&|j, d| d <= STANDING && !down(j)) {
                return Some(s);
            }
        }
    }
    cur.or_else(|| nearest(&|j, d| d <= CLOSE || !down(j)))
        .or_else(|| nearest(&|_, _| true))
}

/// Whether a fighter is down: on the floor or getting up (no harm to be
/// done to it, none from it).
fn down(f: &Fighter) -> bool {
    MeleeState::from_anim_state(f.motion.state) == MeleeState::Prone || f.motion.invulnerable()
}

/// Whether foe `j` is winding up or striking, facing her.
fn threatens(w: &World, j: usize) -> bool {
    let f = &w.fighters[j];
    let m = &f.motion;
    let striking = m
        .current()
        .attacks
        .iter()
        .any(|a| m.frame <= a.last_damage_frame);
    let to_her = (w.fighters[PLAYER].feet() - f.feet())
        .with_y(0.0)
        .normalize_or_zero();
    striking && forward(f.facing.facing).dot(to_her) >= FACING
}
