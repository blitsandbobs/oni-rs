//! Engine commands: the playthrough bot (`world/bot.rs`), for a route run with `--exec`.

use super::*;
use crate::anim::input::key;
use crate::world::bot::{key_named, Bot};

pub(super) fn dispatch(
    state: &mut State,
    host: &mut dyn Host,
    _lua: &Lua,
    name: &str,
    args: Variadic<Value>,
) -> mlua::Result<Reply> {
    let a = |k: usize| args.get(k);
    let done = |v: Value| Ok(Reply::done(v));
    let nil = || done(Value::Nil);
    match name {
        // `bot_on`: the bot plays her from now on: walks where the route says
        // and fights whoever comes at her (the melee AI, its reflexes at their
        // best).
        "bot_on" => {
            let world = host.world();
            if world.bot.is_none() {
                world.bot = Some(Bot::new());
                eprintln!("bot: on");
            }
            nil()
        }
        // `bot_off`: the bot lets her go.
        "bot_off" => {
            let world = host.world();
            if world.bot.take().is_some() {
                world.input.ai_control = false;
                if let Some(p) = world.player_mut() {
                    p.ai.brain = None;
                }
                eprintln!("bot: off");
            }
            nil()
        }
        // `bot_goto x y z [near]`: waits while the bot takes her to the point
        // (within `near`, default 8), fighting on the way.
        "bot_goto" => {
            let (Some(x), Some(y), Some(z)) = (float(a(0)), float(a(1)), float(a(2))) else {
                state.warn("bot_goto: x y z".into());
                return nil();
            };
            let near = float(a(3)).unwrap_or(8.0);
            let at = Vec3::new(x, y, z);
            let world = host.world();
            let there = world
                .player()
                .is_some_and(|p| p.feet().distance(at) <= near);
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_goto: no bot (bot_on first)".into());
                return nil();
            };
            if there && !bot.fighting() {
                bot.goal = None;
                eprintln!("bot: at ({x:.0} {y:.0} {z:.0})");
                return nil();
            }
            bot.goal = Some((at, near));
            Ok(Reply::again())
        }
        // `bot_fight [radius]`: waits while any foe of hers lives within
        // `radius` (default 150), the bot going after each.
        "bot_fight" => {
            let radius = float(a(0)).unwrap_or(150.0);
            let world = host.world();
            let left = world.bot_foes_within(radius);
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_fight: no bot (bot_on first)".into());
                return nil();
            };
            if left {
                bot.hunt = Some(radius);
                Ok(Reply::again())
            } else {
                bot.hunt = None;
                eprintln!("bot: none left within {radius:.0}");
                nil()
            }
        }
        // `bot_use console`: the bot takes her to the console's marker and
        // presses Action; waits until she has used it.
        "bot_use" => {
            let Some(id) = int(a(0)) else {
                state.warn("bot_use: console id".into());
                return nil();
            };
            match use_console(host.world(), id) {
                None => {
                    state.warn(format!("bot_use: no console {id}"));
                    nil()
                }
                Some(true) => nil(),
                Some(false) => Ok(Reply::again()),
            }
        }
        // `bot_use_near [radius]`: uses the nearest console within `radius`
        // (default 60) that is on and not yet used, as `bot_use`; nothing to
        // do without one.
        "bot_use_near" => {
            let radius = float(a(0)).unwrap_or(60.0);
            let world = host.world();
            let Some(me) = world.player().map(|p| p.feet()) else {
                return nil();
            };
            let near = world
                .consoles
                .iter()
                .filter(|k| k.active && !k.triggered && k.marker.distance(me) <= radius)
                .min_by(|a, b| a.marker.distance(me).total_cmp(&b.marker.distance(me)))
                .map(|k| k.id as i64);
            match near.and_then(|id| use_console(world, id)) {
                Some(false) => Ok(Reply::again()),
                _ => nil(),
            }
        }
        // `bot_follow`: waits while the bot takes her to the objective arrow's
        // point (`target_set`), fighting on the way; at once without one.
        "bot_follow" => {
            let world = host.world();
            let Some((at, reach)) = world.hud.target.map(|t| (t.at, t.reach())) else {
                if let Some(b) = world.bot.as_mut() {
                    b.goal = None;
                }
                return nil();
            };
            let near = reach.clamp(8.0, 30.0);
            let there = world
                .player()
                .is_some_and(|p| p.feet().distance(at) <= near);
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_follow: no bot (bot_on first)".into());
                return nil();
            };
            if there && !bot.fighting() {
                bot.goal = None;
                eprintln!("bot: at the arrow ({:.0} {:.0} {:.0})", at.x, at.y, at.z);
                return nil();
            }
            bot.goal = Some((at, near));
            Ok(Reply::again())
        }
        // `bot_explore [radius]`: with no arrow to follow, the bot takes her into
        // the nearest trigger volume within `radius` (default 600) that is on,
        // runs a script on entry, and she hasn't been in; waits until she is
        // in it. At once when there is none.
        "bot_explore" => {
            let radius = float(a(0)).unwrap_or(600.0);
            let inside = state
                .triggers
                .inside
                .get(&PLAYER)
                .cloned()
                .unwrap_or_default();
            let world = host.world();
            let Some(me) = world.player().map(|p| p.feet()) else {
                return nil();
            };
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_explore: no bot (bot_on first)".into());
                return nil();
            };
            bot.visited.extend(inside.iter().copied());
            let next = state
                .triggers
                .volumes
                .iter()
                .filter(|v| v.flags & (tv::DISABLED | tv::ENTRY_OFF) == 0)
                .filter(|v| !v.scripts[0].is_empty() && !bot.visited.contains(&v.id))
                .map(|v| {
                    let mid = v.corner
                        + v.axes[0] * v.size.x / 2.0
                        + v.axes[2] * v.size.z / 2.0
                        + v.axes[1] * (v.size.y / 2.0).min(12.0);
                    (v.id, v.name.clone(), mid)
                })
                .filter(|(_, _, mid)| mid.distance(me) <= radius)
                .min_by(|a, b| a.2.distance(me).total_cmp(&b.2.distance(me)));
            let Some((id, vname, mid)) = next else {
                bot.goal = None;
                eprintln!("bot: nothing left to explore within {radius:.0}");
                return nil();
            };
            if bot.goal.is_none_or(|(g, _)| g.distance(mid) > 1.0) {
                eprintln!(
                    "bot: explores volume {id} {vname} ({:.0} {:.0} {:.0})",
                    mid.x, mid.y, mid.z
                );
            }
            if inside.contains(&id) {
                bot.goal = None;
                return nil();
            }
            bot.goal = Some((mid, 4.0));
            Ok(Reply::again())
        }
        // `bot_press key [ticks]`: the bot presses a key ("action", "jump",
        // "punch", "kick", "crouch", "forward", "swap", "fire", …) for her
        // for `ticks` (default 1).
        "bot_press" => {
            let key_name = a(0).and_then(text).unwrap_or_default();
            let Some(bits) = key_named(&key_name) else {
                state.warn(format!("bot_press: no key {key_name:?}"));
                return nil();
            };
            host.world().bot_press(bits);
            let ticks = int(a(1)).unwrap_or(1).max(1);
            if ticks > 1 {
                return Ok(Reply::sleep(ticks - 1));
            }
            nil()
        }
        // `bot_log text`: a line in the bot's log.
        "bot_log" => {
            let t = a(0).and_then(text).unwrap_or_default();
            eprintln!("bot: {t}");
            nil()
        }

        // (Not this area's: the next's.)
        _ => super::stubbed(state, name),
    }
}

/// One tick of the bot using console `id`: to its marker, then Action.
/// Some(true): used; Some(false): not yet; None: no such console.
fn use_console(world: &mut crate::world::World, id: i64) -> Option<bool> {
    let k = world.consoles.iter().find(|k| k.id as i64 == id)?;
    let (marker, facing, used) = (k.marker, k.facing, k.triggered);
    if used {
        eprintln!("bot: console {id} used");
        if let Some(b) = world.bot.as_mut() {
            b.goal = None;
        }
        return Some(true);
    }
    let close = world
        .player()
        .is_some_and(|p| p.sight_points().pelvis.distance(marker) <= 6.0);
    let busy = world.player().is_some_and(|p| p.console.is_some());
    if close && !busy {
        world.teleport(PLAYER, world.fighters[PLAYER].feet(), Some(facing));
        world.bot_press(key::ACTION);
    }
    if let Some(b) = world.bot.as_mut() {
        b.goal = (!close).then_some((marker, 3.0));
    }
    Some(false)
}
