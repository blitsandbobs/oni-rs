//! The bot's fights: whom she fights, closing in by the level's paths,
//! then hand to hand with her melee AI at its sharpest.

use std::rc::Rc;

use crate::ai::melee::brain::{fall_danger, floor_probe, view, Melee};
use crate::ai::melee::profile::Profile;
use crate::ai::perception::Relation;
use crate::ai::Brain;
use crate::world::chrphys::Env;
use crate::world::{World, PLAYER};

use super::{walk, Bot};

/// Fight those this near who know of her (the hostile, or those fighting
/// her) and are in sight.
const ENGAGE: f32 = 90.0;
/// A foe with a gun in hand is gone after from this far (in sight).
const SHOOTER: f32 = 200.0;
/// Close in on a foe by the level's paths until this near, then fight; back
/// to closing in beyond `APART`.
pub(super) const CLOSE: f32 = 30.0;
const APART: f32 = 45.0;
/// A foe this far above or below her is on another floor.
const FLOOR: f32 = 25.0;
/// The floor to a gunman need only run to within this of him.
const ARRIVE: f32 = 10.0;
/// Brawling (backing off among a group), she keeps to hand-to-hand this
/// far apart.
const BRAWL_APART: f32 = 70.0;

/// A melee profile at its sharpest: every attack noticed, dodged when it
/// can be, blocked when it can be.
fn sharpest(p: &Profile) -> Profile {
    let mut p = p.clone();
    p.notice_percent = 100.0;
    p.dodge_base = 100.0;
    p.dodge_additional = 100.0;
    p.dodge_damage_threshold = 0.0;
    p.block_skill = 100.0;
    p.block_group = 100.0;
    p
}

/// Those she may fight, with how far each is: hostile to her or fighting
/// her, not passive, noticed — within `CLOSE`, or within reach (or
/// `SHOOTER`, a gun in hand) and in sight (anywhere within reach when
/// hunting); not one unarmed on another floor, unless hunting.
pub(super) fn candidates(w: &World, bot: &Bot) -> Vec<(usize, f32)> {
    let Some(p) = w.player() else {
        return Vec::new();
    };
    let (me, team, eye) = (p.feet(), p.team(), p.sight_points().head);
    let reach = bot.hunt.unwrap_or(0.0).max(ENGAGE);
    (0..w.fighters.len())
        .filter(|&j| j != PLAYER)
        .filter(|&j| {
            let f = &w.fighters[j];
            let at_me =
                f.ai.brain
                    .as_ref()
                    .and_then(|b| b.melee())
                    .is_some_and(|m| m.target == PLAYER);
            f.alive()
                && !f.motion.dying
                && !f.passive
                && (f.team().regards(team) == Relation::Hostile || at_me)
        })
        .map(|j| (j, w.fighters[j].feet().distance(me)))
        .filter(|&(j, d)| {
            // (Unless hunting, one on another floor without a gun is left:
            // it can't reach her, and the way to it is no way of hers.)
            let other_floor = (w.fighters[j].feet().y - me.y).abs() > FLOOR;
            let left = other_floor && bot.hunt.is_none() && !armed(w, j);
            !left
                && (d <= CLOSE
                    || ((d <= reach || (d <= SHOOTER && armed(w, j)))
                        && (bot.hunt.is_some()
                            || w.quads.sees(eye, w.fighters[j].sight_points().head))))
        })
        .collect()
}

/// Whether the floor runs on, with no wall or drop, from her to foe `j`
/// (the melee AI's own look along the floor): a gunman seen across a gap
/// or past a rail is reached by the paths.
fn open_floor(w: &World, j: usize) -> bool {
    let env = Env::new(&w.quads, &w.doors.boxes);
    let me = view(&w.fighters, w.nav.as_deref(), &env, PLAYER, j);
    let to = (w.fighters[j].feet() - me.feet).with_y(0.0);
    let d = to.length();
    let p = floor_probe(&me, to.normalize_or_zero(), d, fall_danger(&me));
    p.free >= d - ARRIVE && p.ledge.is_none_or(|l| l >= d - ARRIVE)
}

/// Whether fighter `j` has a gun in hand it can shoot (one emptied, with
/// no clips to reload it, is no threat).
pub(super) fn armed(w: &World, j: usize) -> bool {
    w.can_shoot(j)
}

/// The foe she fights: with her tactics on, as they choose
/// (`tactics.rs`); else she keeps to the one she fights while it is
/// noticed, unless a shooter turns up; else the nearest, a shooter first.
pub(super) fn foe(w: &World, bot: &Bot) -> Option<usize> {
    let foes = candidates(w, bot);
    if bot.tactics {
        return super::tactics::choose(w, bot, &foes);
    }
    if let Some((cur, _)) = bot.fighting {
        let noticed = foes.iter().any(|&(j, _)| j == cur);
        let shooter = foes.iter().any(|&(j, _)| j != cur && armed(w, j)) && !armed(w, cur);
        if noticed && !shooter {
            return Some(cur);
        }
    }
    foes.into_iter()
        .min_by(|a, b| armed(w, b.0).cmp(&armed(w, a.0)).then(a.1.total_cmp(&b.1)))
        .map(|(j, _)| j)
}

/// Whether any foe of hers is alive within `radius` (seen or not).
pub fn foes_within(w: &World, radius: f32) -> bool {
    let probe = Bot {
        hunt: Some(radius),
        ..Bot::new()
    };
    foe(w, &probe)
        .is_some_and(|j| w.fighters[j].feet().distance(w.fighters[PLAYER].feet()) <= radius)
}

/// Fights `foe`: closing in by the level's paths, then hand to hand
/// with the sharpest melee AI.
pub(super) fn fight(w: &mut World, bot: &mut Bot, foe: usize) {
    let d = w.fighters[foe].feet().distance(w.fighters[PLAYER].feet());
    // (Brawling, she rushes a gunman in sight in the open, by her own
    // judgement: dodging.)
    let rush = bot.brawl
        && armed(w, foe)
        && w.quads.sees(
            w.fighters[PLAYER].sight_points().head,
            w.fighters[foe].sight_points().head,
        )
        && open_floor(w, foe);
    // (Her gun loaded — in hand or holstered — and it in her line of
    // fire, she fights it by her own judgement from afar: she may shoot.)
    let shoot = bot.brawl
        && (w.can_shoot(PLAYER) || super::guns::stowed_loaded(w))
        && super::guns::clear(w, foe);
    let hand = if bot.brawl { bot.knobs.hand } else { CLOSE };
    let hand = rush
        || shoot
        || match bot.fighting {
            Some((f, true)) if f == foe => d <= APART.max(hand) || (bot.brawl && d <= BRAWL_APART),
            _ => d <= hand,
        };
    if bot.fighting.map(|(f, _)| f) != Some(foe) {
        bot.switched = w.now;
    }
    if bot.fighting != Some((foe, hand)) {
        eprintln!(
            "bot: {} {foe} ({}) at {d:.0}",
            if hand { "fights" } else { "closes in on" },
            w.fighters[foe].class.name
        );
    }
    bot.fighting = Some((foe, hand));
    if !hand {
        let at = w.fighters[foe].feet();
        walk::head_for(w, at, 3.0);
    } else if bot.brawl {
        // (Her own judgement: `brawl/`, asked by the world's step; her gun
        // aimed at her foe.)
        w.fighters[PLAYER].ai.brain = None;
        super::guns::aim(w, foe);
    } else if let Some(profile) = profile(w, bot) {
        let f = &mut w.fighters[PLAYER];
        if !matches!(f.ai.brain.as_ref().and_then(|b| b.melee()), Some(m) if m.target == foe) {
            f.ai.brain = Some(Brain::Melee(Box::new(Melee::new(
                profile,
                foe,
                f.class.daze,
                1,
            ))));
        }
    }
    // (A fight is headway.)
    bot.progress.hold();
}

/// Her fight over (no foe left): her brain let go.
pub(super) fn stop(w: &mut World, bot: &mut Bot) {
    if bot.fighting.take().is_some() {
        walk::release(w);
    }
}

/// Her melee profile at its sharpest (made once).
fn profile(w: &World, bot: &mut Bot) -> Option<Rc<Profile>> {
    if bot.profile.is_none() {
        let p = w.fighters[PLAYER].ai.melee_profile.as_deref()?;
        bot.profile = Some(Rc::new(sharpest(p)));
    }
    bot.profile.clone()
}
