//! Guns out of play: a gun lying loose is taken by whoever reaches it
//! first. She punishes a foe going for one and picks one up herself when it
//! lies in reach (holding it, she keeps it from them; she can't shoot yet).

use glam::Vec3;

use crate::anim::input::key;
use crate::world::{World, PLAYER};

/// A foe this near a loose gun is going for it.
const GUARD: f32 = 25.0;

/// Where the loose guns lie (where a hand reaches for each).
fn loose(w: &World) -> Vec<Vec3> {
    w.armory
        .weapons
        .iter()
        .filter(|g| g.owner.is_none() && !g.gone)
        .map(|g| g.pickup_position())
        .collect()
}

/// The nearest of `foes` (with how far each is from her) near a loose gun.
pub(super) fn reaching(w: &World, foes: &[(usize, f32)]) -> Option<usize> {
    let guns = loose(w);
    foes.iter()
        .filter(|&&(j, _)| {
            let at = w.fighters[j].feet();
            guns.iter().any(|g| g.distance(at) <= GUARD)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|&(j, _)| j)
}

/// Her hands free and a loose gun in reach: she picks it up (Swap).
pub(super) fn grab(w: &mut World) {
    let p = &w.fighters[PLAYER];
    if p.hand.is_none() && w.weapon_in_reach(PLAYER).is_some() {
        super::press(w, key::SWAP);
    }
}
