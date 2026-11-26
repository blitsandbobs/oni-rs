//! The bot's walk toward the route's point, by the level's paths, and its
//! watch for her getting nowhere.

use glam::Vec3;

use crate::ai::navigate::{Navigator, State};
use crate::ai::{Brain, Direction, Orders, Pace};
use crate::anim::input::key;
use crate::world::{World, PLAYER};

use super::{reached, Bot};

/// She hasn't moved `MOVED` in this long: stuck (against a wall, or
/// with no path).
const STILL_TICKS: u64 = 300;
const MOVED: f32 = 5.0;
/// She hasn't come `HEADWAY` nearer the point in this long: stuck (going
/// round in circles). Long: a path may lead away a while.
const ASTRAY_TICKS: u64 = 1800;
const HEADWAY: f32 = 5.0;
/// One who hails her she answers from this near (`MANUAL_TRIGGER_RANGE`
/// is 35).
const TALK: f32 = 30.0;

/// Her headway: where she last moved from, and the nearest she has come
/// to the point; and when.
#[derive(Default)]
pub(super) struct Progress {
    from: Option<(Vec3, u64)>,
    best: Option<(f32, u64)>,
}

impl Progress {
    /// Counts from now: what she does meanwhile is no lack of headway.
    pub(super) fn hold(&mut self) {
        *self = Progress::default();
    }

    /// Why she is stuck, if she is, `d` from the point at `feet`.
    fn stuck(&mut self, feet: Vec3, d: f32, now: u64) -> Option<&'static str> {
        match self.from {
            Some((at, _)) if at.distance(feet) > MOVED => self.from = Some((feet, now)),
            Some((_, since)) if now - since > STILL_TICKS => return Some("standing"),
            None => self.from = Some((feet, now)),
            _ => {}
        }
        match self.best {
            Some((best, _)) if d < best - HEADWAY => self.best = Some((d, now)),
            Some((_, since)) if now - since > ASTRAY_TICKS => return Some("astray"),
            None => self.best = Some((d, now)),
            _ => {}
        }
        None
    }
}

/// Walks toward the route's point; stands when there is none. Put there
/// when stuck.
pub(super) fn walk(w: &mut World, bot: &mut Bot) {
    if bot.fighting.take().is_some() {
        release(w);
        bot.progress.hold();
    }
    let Some((goal, near)) = bot.goal else {
        release(w);
        bot.progress.hold();
        return;
    };
    let feet = w.fighters[PLAYER].feet();
    if reached(feet, goal, near) {
        release(w);
        bot.progress.hold();
        return;
    }
    let d = feet.distance(goal);
    if let Some(why) = bot.progress.stuck(feet, d, w.now as u64) {
        let nav = match &w.fighters[PLAYER].ai.brain {
            Some(Brain::GoTo(n)) if n.plan_failed => "no path".to_string(),
            Some(Brain::GoTo(n)) => match &n.state {
                State::Failed(e) => format!("failed: {e}"),
                s => format!("{s:?}").to_lowercase(),
            },
            _ => "no walk".into(),
        };
        eprintln!(
            "bot: STUCK ({why}, {nav}) at ({:.0} {:.0} {:.0}), {d:.0} from ({:.0} {:.0} {:.0}): put there",
            feet.x, feet.y, feet.z, goal.x, goal.y, goal.z
        );
        bot.stuck += 1;
        w.teleport(PLAYER, goal, None);
        release(w);
        bot.progress.hold();
        return;
    }
    // (A manual door in her way opens with Action, as for the player.)
    if w.now % 4 == 0 && w.door_prompt(PLAYER) {
        bot.press |= key::ACTION;
    }
    if bot.straight {
        // (Off a ledge or across a gap: no path goes there.)
        let face = crate::ai::yaw_toward(feet, goal);
        w.fighters[PLAYER].ai.brain = Some(Brain::Hold(Orders {
            direction: Direction::Forward,
            pace: Pace::Run,
            face: Some(face),
        }));
    } else {
        head_for(w, goal, near);
    }
}

/// Fighter `i` hails her to talk: she goes to it, turns to it, and
/// answers with Action (as the player does; it waits for that).
pub(super) fn answer(w: &mut World, bot: &mut Bot, i: usize) {
    let (me, them) = (w.fighters[PLAYER].feet(), w.fighters[i].feet());
    bot.progress.hold();
    if me.distance(them) > TALK {
        head_for(w, them, TALK - 5.0);
        return;
    }
    let face = crate::ai::yaw_toward(me, them);
    w.fighters[PLAYER].ai.brain = Some(Brain::Hold(Orders {
        direction: Direction::Stopped,
        pace: Pace::Run,
        face: Some(face),
    }));
    if w.now % 4 == 0 && w.neutral_prompt() {
        bot.press |= key::ACTION;
    }
}

/// Her walk toward `at` (a new point keeps the path when it can).
pub(super) fn head_for(w: &mut World, at: Vec3, near: f32) {
    let f = &mut w.fighters[PLAYER];
    match f.ai.brain.as_mut() {
        Some(Brain::GoTo(n)) => n.new_goal(at, near, Pace::Run),
        _ => f.ai.brain = Some(Brain::GoTo(Box::new(Navigator::new(at, near, Pace::Run)))),
    }
}

/// Whether her walk has found no way to its point.
pub(super) fn no_path(w: &World) -> bool {
    matches!(&w.fighters[PLAYER].ai.brain,
        Some(Brain::GoTo(n)) if n.plan_failed || matches!(n.state, State::Failed(_)))
}

/// Her brain let go (the bot's walk or fight ends).
pub(super) fn release(w: &mut World) {
    if let Some(f) = w.fighters.get_mut(PLAYER) {
        if matches!(
            f.ai.brain,
            Some(Brain::GoTo(_) | Brain::Melee(_) | Brain::Hold(_))
        ) {
            f.ai.brain = None;
        }
    }
}
