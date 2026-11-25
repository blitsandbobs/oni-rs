//! The playthrough bot: the AI plays Konoko through a level for a route
//! (a script run with `--exec`, calling the `bot_*` commands). It walks
//! where the route says through the level, fights whoever comes at her with
//! the melee AI at its sharpest, and when she makes no headway it puts her
//! there and says so (a stuck spot is usually a bug worth seeing).

use std::collections::HashSet;
use std::rc::Rc;

use glam::Vec3;

use crate::ai::melee::brain::Melee;
use crate::ai::melee::profile::Profile;
use crate::ai::navigate::Navigator;
use crate::ai::perception::Relation;
use crate::ai::{Brain, Pace};
use crate::anim::input::key;

use super::{World, PLAYER};

/// Fight those this near who know of her (the hostile, or those fighting
/// her) and are in sight.
const ENGAGE: f32 = 90.0;
/// Close in on a foe by the level's paths until this near, then fight; back
/// to closing in beyond `APART`.
const CLOSE: f32 = 30.0;
const APART: f32 = 45.0;
/// No headway toward the route's point (by `HEADWAY`) for this long: she is
/// put there.
const STUCK_TICKS: u64 = 300;
const HEADWAY: f32 = 5.0;
/// Frames each page of a console's text stays up before the bot turns it
/// (long enough to read along).
const READ_FRAMES: u32 = 90;

/// The bot's state between ticks.
pub struct Bot {
    /// Where the route wants her, and how near counts as there.
    pub goal: Option<(Vec3, f32)>,
    /// A route's hunt: every foe within this, seen or not.
    pub hunt: Option<f32>,
    /// Keys pressed for her next tick (Action at a console, a jump).
    pub press: u32,
    /// Whom she fights, and whether hand to hand (else closing in).
    fighting: Option<(usize, bool)>,
    /// Its melee AI's profile: her class's, its reflexes at their best.
    profile: Option<Rc<Profile>>,
    /// The nearest she has come to the goal, and when.
    best: f32,
    since: u64,
    /// Times she was put on because stuck.
    pub stuck: u32,
    /// The trigger volumes she has been in (`bot_explore` seeks others).
    pub visited: HashSet<i64>,
    /// Frames a console's text has been up (turned a page at a time).
    reading: u32,
}

impl Bot {
    pub fn new() -> Bot {
        Bot {
            goal: None,
            hunt: None,
            press: 0,
            fighting: None,
            profile: None,
            best: f32::INFINITY,
            since: 0,
            stuck: 0,
            visited: HashSet::new(),
            reading: 0,
        }
    }

    /// Whether it is fighting.
    pub fn fighting(&self) -> bool {
        self.fighting.is_some()
    }
}

impl Default for Bot {
    fn default() -> Bot {
        Bot::new()
    }
}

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

impl World {
    /// The bot's turn, before the paths are planned: hands off in a
    /// cutscene or with her input off; else fight the nearest foe, or walk
    /// toward the route's point.
    pub(super) fn bot_tick(&mut self) {
        let Some(mut bot) = self.bot.take() else {
            return;
        };
        let free = self.input.enabled
            && !self.cutscene.on
            && self
                .player()
                .is_some_and(|p| p.alive() && p.film.is_none() && p.console.is_none());
        if free {
            self.input.ai_control = true;
            match self.bot_foe(&bot) {
                Some(foe) => self.bot_fight(&mut bot, foe),
                None => self.bot_walk(&mut bot),
            }
        } else if bot.fighting.take().is_some() {
            self.bot_release();
        }
        self.bot = Some(bot);
    }

    /// A frame with the game standing still: a console's text up, the bot
    /// turns its pages (the game's Next), one every `READ_FRAMES`. The hosts
    /// call it while the game is held.
    pub fn bot_reads(&mut self) {
        let Some(bot) = self.bot.as_mut() else {
            return;
        };
        if self.hud.text_console.is_none() {
            bot.reading = 0;
            return;
        }
        bot.reading += 1;
        if bot.reading >= READ_FRAMES {
            bot.reading = 0;
            self.hud.text_console_next();
        }
    }

    /// The keys the bot presses for her this tick (taken).
    pub(super) fn bot_keys(&mut self) -> u32 {
        self.bot
            .as_mut()
            .map_or(0, |b| std::mem::take(&mut b.press))
    }

    /// The nearest living foe: one hostile to her or fighting her, not
    /// passive, within reach (in sight unless hunting).
    fn bot_foe(&self, bot: &Bot) -> Option<usize> {
        let p = self.player()?;
        let (me, team, eye) = (p.feet(), p.team(), p.sight_points().head);
        let reach = bot.hunt.unwrap_or(0.0).max(ENGAGE);
        (0..self.fighters.len())
            .filter(|&j| j != PLAYER)
            .filter(|&j| {
                let f = &self.fighters[j];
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
            .map(|j| (j, self.fighters[j].feet().distance(me)))
            .filter(|&(j, d)| {
                d <= reach
                    && (bot.hunt.is_some()
                        || self.quads.sees(eye, self.fighters[j].sight_points().head))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(j, _)| j)
    }

    /// Fights `foe`: closing in by the level's paths, then hand to hand
    /// with the sharpest melee AI.
    fn bot_fight(&mut self, bot: &mut Bot, foe: usize) {
        let d = self.fighters[foe]
            .feet()
            .distance(self.fighters[PLAYER].feet());
        let hand = match bot.fighting {
            Some((f, hand)) if f == foe => {
                if hand {
                    d <= APART
                } else {
                    d <= CLOSE
                }
            }
            _ => d <= CLOSE,
        };
        if bot.fighting != Some((foe, hand)) {
            eprintln!(
                "bot: {} {foe} ({}) at {d:.0}",
                if hand { "fights" } else { "closes in on" },
                self.fighters[foe].class.name
            );
        }
        bot.fighting = Some((foe, hand));
        let at = self.fighters[foe].feet();
        if hand {
            let profile = match &bot.profile {
                Some(p) => p.clone(),
                None => {
                    let Some(p) = self.fighters[PLAYER].ai.melee_profile.as_deref() else {
                        return;
                    };
                    let p = Rc::new(sharpest(p));
                    bot.profile = Some(p.clone());
                    p
                }
            };
            let f = &mut self.fighters[PLAYER];
            if !matches!(f.ai.brain.as_ref().and_then(|b| b.melee()), Some(m) if m.target == foe) {
                f.ai.brain = Some(Brain::Melee(Box::new(Melee::new(
                    profile,
                    foe,
                    f.class.daze,
                    1,
                ))));
            }
        } else {
            self.bot_head_for(at, 3.0);
        }
        // (A fight is headway.)
        bot.since = self.now as u64;
    }

    /// Walks toward the route's point; stands when there is none. Put there
    /// after too long without headway.
    fn bot_walk(&mut self, bot: &mut Bot) {
        if bot.fighting.take().is_some() {
            self.bot_release();
            bot.best = f32::INFINITY;
        }
        let Some((goal, near)) = bot.goal else {
            self.bot_release();
            return;
        };
        let now = self.now as u64;
        let d = self.fighters[PLAYER].feet().distance(goal);
        if d <= near {
            self.bot_release();
            return;
        }
        if d < bot.best - HEADWAY {
            bot.best = d;
            bot.since = now;
        } else if now.saturating_sub(bot.since) > STUCK_TICKS {
            let from = self.fighters[PLAYER].feet();
            eprintln!(
                "bot: STUCK at ({:.0} {:.0} {:.0}), {d:.0} from ({:.0} {:.0} {:.0}): put there",
                from.x, from.y, from.z, goal.x, goal.y, goal.z
            );
            bot.stuck += 1;
            self.teleport(PLAYER, goal, None);
            self.bot_release();
            bot.best = f32::INFINITY;
            bot.since = now;
            return;
        }
        self.bot_head_for(goal, near);
    }

    /// Her walk toward `at` (a new point keeps the path when it can).
    fn bot_head_for(&mut self, at: Vec3, near: f32) {
        let f = &mut self.fighters[PLAYER];
        match f.ai.brain.as_mut() {
            Some(Brain::GoTo(n)) => n.new_goal(at, near, Pace::Run),
            _ => f.ai.brain = Some(Brain::GoTo(Box::new(Navigator::new(at, near, Pace::Run)))),
        }
    }

    /// Her brain let go (the bot's walk or fight ends).
    fn bot_release(&mut self) {
        if let Some(f) = self.fighters.get_mut(PLAYER) {
            if matches!(f.ai.brain, Some(Brain::GoTo(_) | Brain::Melee(_))) {
                f.ai.brain = None;
            }
        }
    }

    /// Whether any foe of hers is alive within `radius` (seen or not).
    pub fn bot_foes_within(&self, radius: f32) -> bool {
        let probe = Bot {
            hunt: Some(radius),
            ..Bot::new()
        };
        self.bot_foe(&probe).is_some_and(|j| {
            self.fighters[j]
                .feet()
                .distance(self.fighters[PLAYER].feet())
                <= radius
        })
    }

    /// The bot presses `keys` for her next tick.
    pub fn bot_press(&mut self, keys: u32) {
        if let Some(b) = self.bot.as_mut() {
            b.press |= keys;
        }
    }
}

/// A key by its name in a route ("action", "jump", "punch", …).
pub fn key_named(name: &str) -> Option<u32> {
    Some(match name {
        "action" => key::ACTION,
        "jump" => key::JUMP,
        "crouch" => key::CROUCH,
        "punch" => key::PUNCH,
        "kick" => key::KICK,
        "forward" => key::FORWARD,
        "backward" => key::BACKWARD,
        "left" => key::STEP_LEFT,
        "right" => key::STEP_RIGHT,
        "swap" => key::SWAP,
        "reload" => key::RELOAD,
        "fire" => key::FIRE1,
        _ => return None,
    })
}
