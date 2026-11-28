//! Engine commands: the playthrough bot (`src/bot/`), for a route run with `--exec`.

use super::*;
use crate::anim::input::key;
use crate::bot::{self as robot, key_named, reached, Bot};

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
        // `bot_tactics [0|1]`: her tactics choose whom she fights among
        // several (default on; `bot/tactics.rs`): the foe about to hit her,
        // a standing one while hers is down; else she keeps to one foe.
        "bot_tactics" => {
            let on = float(a(0)).is_none_or(|x| x != 0.0);
            if let Some(b) = host.world().bot.as_mut() {
                b.tactics = on;
            }
            nil()
        }
        // `bot_brawl [0|1]`: she fights hand to hand by her own judgement
        // (default on; `bot/brawl/`): blocks the blow about to land, else
        // strikes with the best blow of hers that would land — at a foe on
        // the floor too — else closes in. Her tactics choose the foe.
        "bot_brawl" => {
            let on = float(a(0)).is_none_or(|x| x != 0.0);
            if let Some(b) = host.world().bot.as_mut() {
                b.brawl = on;
                b.tactics |= on;
            }
            nil()
        }
        // `bot_knob name value`: sets a tunable of her brawl (`bot/brawl/`
        // `Knobs`), for trying variants side by side: `mode` (footwork
        // among a group: 0 none, 1 back off, 2 line them up), `quick`,
        // `group`, `lined`.
        "bot_knob" => {
            let name = a(0).and_then(text).unwrap_or_default();
            let v = float(a(1)).unwrap_or(0.0);
            if let Some(b) = host.world().bot.as_mut() {
                if !b.knobs.set(&name, v) {
                    eprintln!("bot_knob: no knob {name:?}");
                }
            }
            nil()
        }
        // `bot_record path`: writes her brawl's choices to `path` (made
        // afresh), a line each time she may act: the number of the action
        // her rules take (`bot/brawl/actions.rs` `ALL`; with a net playing,
        // the one they would) and what she saw (`bot/brawl/observe.rs`) —
        // the examples a net learns from.
        "bot_record" => {
            let path = a(0).and_then(text).unwrap_or_default();
            let file = std::fs::File::create(&path);
            match (file, host.world().bot.as_mut()) {
                (Ok(f), Some(b)) => {
                    b.record = Some(std::cell::RefCell::new(std::io::LineWriter::new(f)));
                }
                (Err(e), _) => state.warn(format!("bot_record: {path}: {e}")),
                _ => state.warn("bot_record: no bot (bot_on first)".into()),
            }
            nil()
        }
        // `bot_net path`: a net (`oni-net`, trained on `bot_record`s) picks
        // her brawl's actions from what she sees, in place of its rules.
        "bot_net" => {
            let path = a(0).and_then(text).unwrap_or_default();
            match (
                oni_net::Net::load(std::path::Path::new(&path)),
                host.world().bot.as_mut(),
            ) {
                (Ok(net), Some(b)) => b.net = Some(std::rc::Rc::new(net)),
                (Err(e), _) => state.warn(format!("bot_net: {e}")),
                _ => state.warn("bot_net: no bot (bot_on first)".into()),
            }
            nil()
        }
        // `bot_teacher path`: a net (`oni-net`) whose choices her brawl
        // takes and records in place of its rules' — but for her rules' gun
        // actions (Shoot, Stow, Draw, Drop). A net that learns from these
        // learns the teacher's fighting and the rules' gun handling.
        "bot_teacher" => {
            let path = a(0).and_then(text).unwrap_or_default();
            match (
                oni_net::Net::load(std::path::Path::new(&path)),
                host.world().bot.as_mut(),
            ) {
                (Ok(net), Some(b)) => b.teacher = Some(std::rc::Rc::new(net)),
                (Err(e), _) => state.warn(format!("bot_teacher: {e}")),
                _ => state.warn("bot_teacher: no bot (bot_on first)".into()),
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
        // `bot_start x y z`: where a route's stage begins (its save point's
        // place): she is put there if she is more than 50 from it (no save
        // was restored).
        "bot_start" => {
            let (Some(x), Some(y), Some(z)) = (float(a(0)), float(a(1)), float(a(2))) else {
                state.warn("bot_start: x y z".into());
                return nil();
            };
            let at = Vec3::new(x, y, z);
            let world = host.world();
            if world.player().is_some_and(|p| p.feet().distance(at) > 50.0) {
                eprintln!("bot: starts at ({x:.0} {y:.0} {z:.0})");
                world.teleport(PLAYER, at, None);
            }
            nil()
        }
        // `bot_goto x y z [near]` / `bot_goto flag [near]`: waits while the bot
        // takes her to the point or flag (within `near`, default 8), fighting
        // on the way.
        "bot_goto" => {
            let world = host.world();
            let (at, near) = match (float(a(0)), float(a(1)), float(a(2))) {
                (Some(x), Some(y), Some(z)) => (Vec3::new(x, y, z), float(a(3))),
                (Some(flag), _, None) => {
                    let Some(f) = world.level_ai.flags.get(&(flag as i16)) else {
                        state.warn(format!("bot_goto: no flag {flag}"));
                        return nil();
                    };
                    (f.at, float(a(1)))
                }
                _ => {
                    state.warn("bot_goto: x y z, or a flag".into());
                    return nil();
                }
            };
            let near = near.unwrap_or(8.0);
            let (x, y, z) = (at.x, at.y, at.z);
            let there = world.player().is_some_and(|p| reached(p.feet(), at, near));
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_goto: no bot (bot_on first)".into());
                return nil();
            };
            if there && !bot.fighting() {
                bot.go(None);
                eprintln!("bot: at ({x:.0} {y:.0} {z:.0})");
                return nil();
            }
            bot.go(Some((at, near)));
            Ok(Reply::again())
        }
        // `bot_drop x y z`: waits while the bot runs her straight toward
        // the point, by no path: off a ledge to the floor below (the
        // level's paths don't drop). Done when she stands within 8 of it.
        "bot_drop" => {
            let (Some(x), Some(y), Some(z)) = (float(a(0)), float(a(1)), float(a(2))) else {
                state.warn("bot_drop: x y z".into());
                return nil();
            };
            let at = Vec3::new(x, y, z);
            let world = host.world();
            let there = world.player().is_some_and(|p| reached(p.feet(), at, 8.0));
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_drop: no bot (bot_on first)".into());
                return nil();
            };
            if there {
                bot.go(None);
                eprintln!("bot: dropped to ({x:.0} {y:.0} {z:.0})");
                return nil();
            }
            bot.run_straight(at);
            Ok(Reply::again())
        }
        // `bot_fight [radius]`: waits while any foe of hers lives within
        // `radius` (default 150), the bot going after each.
        "bot_fight" => {
            let radius = float(a(0)).unwrap_or(150.0);
            let world = host.world();
            let left = robot::foes_within(world, radius);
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
        // `bot_use console`: the bot takes her to the console and presses
        // Action; waits until it is used (or, on from the start, switched
        // off). One off from the start she waits by until it comes on.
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
                    b.go(None);
                }
                return nil();
            };
            let near = reach.clamp(8.0, 30.0);
            let there = world.player().is_some_and(|p| reached(p.feet(), at, near));
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_follow: no bot (bot_on first)".into());
                return nil();
            };
            if there && !bot.fighting() {
                bot.go(None);
                eprintln!("bot: at the arrow ({:.0} {:.0} {:.0})", at.x, at.y, at.z);
                return nil();
            }
            bot.go(Some((at, near)));
            Ok(Reply::again())
        }
        // `bot_pickup [kind] [radius]`: waits while the bot picks up each
        // powerup (of `kind`: "lsi", "hypo", "ammo", "cell", …) within
        // `radius` (default 30) that she can carry, walking to it and
        // pressing Swap.
        "bot_pickup" => {
            let kind = match a(0) {
                Some(Value::String(s)) => Some(s.to_string_lossy()),
                _ => None,
            };
            let radius = float(a(if kind.is_some() { 1 } else { 0 })).unwrap_or(30.0);
            let world = host.world();
            let Some(bot) = world.bot.as_mut() else {
                state.warn("bot_pickup: no bot (bot_on first)".into());
                return nil();
            };
            bot.send_for(kind, radius);
            if robot::errand_done(world) {
                eprintln!("bot: picked up what there was");
                return nil();
            }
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
            robot::press(host.world(), bits);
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

/// One tick of the bot using console `id`: to where one stands at it,
/// then Action (it waits there while the console is off).
/// Some(true): used; Some(false): not yet; None: no such console.
fn use_console(world: &mut crate::world::World, id: i64) -> Option<bool> {
    let k = world.consoles.iter().find(|k| k.id as i64 == id)?;
    let (stand, facing, used, on) = (k.stand(), k.facing, k.triggered, k.active);
    // (One on from the start and now off was seen to otherwise: done.
    // One off from the start waits for the level to turn it on.)
    let off = k.initial_active && !on;
    if used || off {
        eprintln!(
            "bot: console {id} {}",
            if used { "used" } else { "switched off" }
        );
        if let Some(b) = world.bot.as_mut() {
            b.go(None);
        }
        return Some(true);
    }
    let close = world
        .player()
        .is_some_and(|p| reached(p.feet(), stand, 4.0));
    let busy = world.player().is_some_and(|p| p.console.is_some());
    // (Action pressed afresh, every other tick: held, it is no new press.)
    let fresh = world.now % 2 == 0;
    if close && on && !busy && fresh && !world.bot.as_ref().is_some_and(|b| b.fighting()) {
        world.teleport(PLAYER, world.fighters[PLAYER].feet(), Some(facing));
        robot::press(world, key::ACTION);
    }
    if let Some(b) = world.bot.as_mut() {
        b.go((!close).then_some((stand, 3.0)));
    }
    Some(false)
}
