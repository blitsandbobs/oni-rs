//! Guns: a gun lying loose is taken by whoever reaches it first. She
//! punishes a foe going for one and picks one up herself when it lies in
//! reach. Her own gun she aims at her foe (the pitch, as a player's mouse;
//! the yaw is her facing) and fires as her brawl says (`Action::Shoot`).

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

/// Her hands free and a loose gun in reach that can shoot (loaded, or a
/// reload with her — not one she dropped empty): she picks it up (Swap).
pub(super) fn grab(w: &mut World) {
    let p = &w.fighters[PLAYER];
    let shoots = |i: usize| w.armory.weapons[i].ammo > 0 || w.has_reload(PLAYER, i);
    if p.hand.is_none() && w.weapon_in_reach(PLAYER).is_some_and(shoots) {
        super::press(w, key::SWAP);
    }
}

/// Where on a foe she aims: its chest (the game's auto-aim's mark).
const CHEST: f32 = 4.0;
/// Her gun's height above her feet (about her hand's).
const HAND: f32 = 15.0;
/// How far off a foe's chest her barrel may point and she fire.
const ON_TARGET: f32 = 3.0;

/// Her gun in hand, she pitches her aim at `foe`'s chest (as a player's
/// mouse would: by how far her gun's barrel points off it); the yaw is
/// her facing.
pub(super) fn aim(w: &mut World, foe: usize) {
    let Some((barrel, to)) = sights(w, foe) else {
        return;
    };
    let me = &mut w.fighters[PLAYER];
    let pitch = |v: Vec3| v.y.clamp(-1.0, 1.0).asin();
    me.aim.ud += pitch(to) - pitch(barrel);
}

/// Her gun's line of shot (its first shooter's: muzzle and way, as the
/// game's auto-aim takes it), and the way from the muzzle to `foe`'s chest
/// (both unit).
fn sights(w: &World, foe: usize) -> Option<(Vec3, Vec3)> {
    let gun = &w.armory.weapons[w.fighters[PLAYER].hand?];
    let shooter = gun
        .class
        .attachments
        .iter()
        .find(|a| a.ammo_used > 0 && a.shooter == 0)?;
    let m = gun.matrix.get();
    let muzzle = m.transform_point3(shooter.matrix.w_axis.truncate());
    let line = m.transform_vector3(shooter.matrix.y_axis.truncate());
    let t = &w.fighters[foe];
    let chest = t.feet() + Vec3::Y * (t.pelvis_height() + CHEST);
    Some((
        line.normalize_or_zero(),
        (chest - muzzle).normalize_or_zero(),
    ))
}

/// Her facing to put her gun's line of shot on `foe` (as a player turns
/// with the mouse): the way to it, less how far the line points off it.
pub(super) fn facing(w: &World, foe: usize) -> Option<f32> {
    let (line, to) = sights(w, foe)?;
    let yaw = crate::angle::yaw_of;
    let off = crate::angle::wrap_pi(yaw(to) - yaw(line));
    Some(w.fighters[PLAYER].facing.facing + off)
}

/// Whether her gun points at `foe`: its barrel within `ON_TARGET` of its
/// chest, across the distance.
pub(super) fn on_target(w: &World, foe: usize) -> bool {
    let t = &w.fighters[foe];
    let d = t.feet().distance(w.fighters[PLAYER].feet()).max(1.0);
    sights(w, foe).is_some_and(|(b, to)| b.angle_between(to) <= (ON_TARGET / d).atan())
}

/// Whether her gun can fire now: in hand, loaded, not chambering or
/// reloading.
pub(super) fn ready(w: &World) -> bool {
    let f = &w.fighters[PLAYER];
    f.hand.is_some_and(|i| {
        let g = &w.armory.weapons[i];
        g.ammo > 0 && g.chamber == 0 && g.reload_time == 0 && !f.reloading()
    })
}

/// Whether her gun wants her now: ready to fire, or empty and not yet
/// reloading.
pub(super) fn wants(w: &World) -> bool {
    let f = &w.fighters[PLAYER];
    ready(w)
        || f.hand
            .is_some_and(|i| w.armory.weapons[i].ammo == 0 && !f.reloading())
}

/// Her keys shooting `foe` (held, pressed): the trigger pulled whenever
/// her gun is ready and points at it, let go between (each shot a fresh press: one-shot guns fire
/// too); empty, a reload.
pub(super) fn trigger(w: &World, foe: usize) -> (u32, u32) {
    let f = &w.fighters[PLAYER];
    let Some(i) = f.hand else {
        return (0, 0);
    };
    if ready(w) && on_target(w, foe) {
        (key::FIRE1, 0)
    } else if w.armory.weapons[i].ammo == 0 && !f.reloading() {
        (0, key::RELOAD)
    } else {
        (0, 0)
    }
}

/// Whether `foe` is in her line of fire: nothing between her hand and its
/// chest.
pub(super) fn clear(w: &World, foe: usize) -> bool {
    let t = &w.fighters[foe];
    let me = w.fighters[PLAYER].feet() + Vec3::Y * HAND;
    w.quads
        .shoots(me, t.feet() + Vec3::Y * (t.pelvis_height() + CHEST))
}

/// Her holstered gun, if it can shoot (loaded, or a reload with her).
pub(super) fn stowed_loaded(w: &World) -> bool {
    w.fighters[PLAYER]
        .holster
        .is_some_and(|i| w.armory.weapons[i].ammo > 0 || w.has_reload(PLAYER, i))
}

/// Her keys stowing her gun (`stow`) or drawing the holstered one: Swap,
/// pressed every other tick (a fresh press) while it can be done — her
/// hand full to stow, empty with one holstered to draw — and nothing lies
/// in reach (Swap would take it instead).
pub(super) fn swap_keys(w: &World, stow: bool) -> u32 {
    let f = &w.fighters[PLAYER];
    let can = if stow {
        f.hand.is_some()
    } else {
        f.hand.is_none() && f.holster.is_some()
    };
    let reach = w.weapon_in_reach(PLAYER).is_some() || w.powerup_in_reach(PLAYER).is_some();
    if can && !reach && w.now % 2 == 0 {
        key::SWAP
    } else {
        0
    }
}
