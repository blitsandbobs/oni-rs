//! The bot's pickups and hypos. A powerup is taken with the Swap key, as
//! the player does (bending for it): she fetches those near her that she
//! can carry when no one is fighting her, and a route's `bot_pickup` sends
//! her for them farther. Hurt, she uses a hypo — between fights.

use glam::Vec3;

use crate::ai::perception::Relation;
use crate::anim::input::key;
use crate::world::weapons::POWERUPS;
use crate::world::{World, PLAYER};

use super::{reached, walk, Bot};

/// Powerups this near she fetches unasked.
const GRAB: f32 = 30.0;
/// Swap pressed at a powerup this often in vain: given up on.
const TRIES: u32 = 4;
/// Ticks between her tries (a pickup's bend takes about this).
const TRY_TICKS: u32 = 40;
/// In a fight, below this share of her health (counting a hypo still at
/// work) she uses a hypo.
const CRITICAL: f32 = 0.25;
/// A powerup she comes no nearer to in this long is given up on.
const REACH_TICKS: i64 = 600;
/// No foe this near: safe to heal.
const SAFE: f32 = 80.0;

/// Her pickups' state.
#[derive(Default)]
pub(super) struct Items {
    /// A route's errand: powerups of this kind (any: None) within this.
    pub(super) errand: Option<(Option<String>, f32)>,
    /// Powerups she couldn't take.
    skipped: Vec<Vec3>,
    /// Swap pressed at the one she is at, and ticks to the next try.
    tries: u32,
    wait: u32,
    /// The one she is going for, the nearest she has come to it, and when.
    going: Option<(Vec3, f32, i64)>,
}

/// The nearest powerup she can take within `radius` (of `kind` when
/// given), not given up on.
pub(super) fn nearest(w: &World, bot: &Bot, kind: Option<&str>, radius: f32) -> Option<Vec3> {
    let me = w.player()?.feet();
    w.powerups()
        .iter()
        .enumerate()
        .filter(|(_, p)| kind.is_none_or(|k| POWERUPS.get(p.kind) == Some(&k)))
        .filter(|&(k, p)| {
            p.position.distance(me) <= radius
                && w.can_take_powerup(PLAYER, k)
                && !bot
                    .items
                    .skipped
                    .iter()
                    .any(|s| s.distance(p.position) < 1.0)
        })
        .map(|(_, p)| p.position)
        .min_by(|a, b| a.distance(me).total_cmp(&b.distance(me)))
}

/// What she would fetch now: the route's errand, else what lies near.
pub(super) fn wanted(w: &World, bot: &Bot) -> Option<Vec3> {
    match &bot.items.errand {
        Some((kind, radius)) => nearest(w, bot, kind.as_deref(), *radius),
        None => nearest(w, bot, None, GRAB),
    }
}

/// One tick of her fetching the powerup at `at`: to it, then Swap.
pub(super) fn fetch(w: &mut World, bot: &mut Bot, at: Vec3) {
    let me = w.fighters[PLAYER].feet();
    let d = me.distance(at);
    let (best, since) = match bot.items.going {
        Some((g, best, t)) if g == at && d >= best - 1.0 => (best, t),
        _ => (d, w.now),
    };
    bot.items.going = Some((at, best, since));
    if !reached(me, at, 4.0) {
        // (One no path reaches, or come no nearer in a while — on a ledge
        // past a rail — is given up on.)
        if walk::no_path(w) || w.now - since > REACH_TICKS {
            eprintln!(
                "bot: no way to the powerup at ({:.0} {:.0} {:.0})",
                at.x, at.y, at.z
            );
            bot.items.skipped.push(at);
            walk::release(w);
            return;
        }
        walk::head_for(w, at, 2.0);
        return;
    }
    walk::release(w);
    if w.fighters[PLAYER].pickup.is_some() {
        return;
    }
    let items = &mut bot.items;
    items.wait = items.wait.saturating_sub(1);
    if items.wait > 0 {
        return;
    }
    if items.tries >= TRIES {
        eprintln!(
            "bot: can't take the powerup at ({:.0} {:.0} {:.0})",
            at.x, at.y, at.z
        );
        items.skipped.push(at);
        items.tries = 0;
        return;
    }
    items.tries += 1;
    items.wait = TRY_TICKS;
    bot.press |= key::SWAP;
}

/// A hypo when she is hurt (counting one still at work). A blow eats 2.5
/// times its damage of the healing to come, so she takes one when no foe
/// is near her — whenever the whole of it fits under her full health —
/// and in a fight only to stay alive.
pub(super) fn heal(w: &World, bot: &mut Bot) {
    let Some(p) = w.player() else {
        return;
    };
    let inv = &p.inventory;
    if inv.hypos == 0 || w.now % 8 != 0 {
        return;
    }
    let health = p.hp.max(0) as f32 + f32::from(inv.hypo_remaining);
    let max = p.max_hp as f32;
    let below = if safe(w) {
        max * (1.0 - w.hypo.amount)
    } else {
        max * CRITICAL
    };
    if health <= below {
        eprintln!("bot: a hypo (hp {})", p.hp);
        bot.press |= key::HYPO;
    }
}

/// No foe near her, and none with a gun it can shoot that sees her.
fn safe(w: &World) -> bool {
    let me = &w.fighters[PLAYER];
    let team = me.team();
    let head = me.sight_points().head;
    !w.fighters.iter().enumerate().any(|(j, f)| {
        j != PLAYER
            && f.alive()
            && f.team().regards(team) != Relation::Friend
            && (f.feet().distance(me.feet()) <= SAFE
                || (w.can_shoot(j) && w.quads.sees(f.sight_points().head, head)))
    })
}
