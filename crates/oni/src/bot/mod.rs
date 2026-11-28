//! The playthrough bot: the AI plays Konoko through a level for a route
//! (a script run with `--exec`, calling the `bot_*` commands of
//! `commands.rs`). She walks where the route says by the level's paths
//! (`walk.rs`), fights whoever comes at her with the melee AI at its
//! sharpest (`fight.rs`), and when she gets nowhere she is put there and
//! it says so (a stuck spot is usually a bug worth seeing).
//!
//! The rest of the game knows of it only through `World::bot` and the
//! three calls here: `keys` and `tick` from the world's step, `reads` from
//! the hosts while the game stands still.

// (`commands.rs` is compiled with the other engine commands, in
// `mission/commands/`, which it is one area of.)
mod brawl;
mod fight;
mod guns;
mod items;
mod tactics;
mod walk;

use std::rc::Rc;

use glam::Vec3;

use crate::ai::melee::profile::Profile;
use crate::anim::input::key;
use crate::world::{World, PLAYER};

pub use fight::foes_within;

/// Whether the route's errand is done (nothing left to fetch); ends it.
pub fn errand_done(w: &mut World) -> bool {
    let Some(mut bot) = w.bot.take() else {
        return true;
    };
    let done = items::wanted(w, &bot).is_none();
    if done {
        bot.items.errand = None;
    }
    w.bot = Some(bot);
    done
}

/// Frames each page of a console's text stays up before the bot turns it
/// (long enough to read along).
const READ_FRAMES: u32 = 90;
/// How far above or below her feet a point may be and count as reached
/// (a console's marker is at its hands' height).
const REACH_UP: f32 = 15.0;

/// The bot's state between ticks.
pub struct Bot {
    /// Where the route wants her, and how near counts as there.
    goal: Option<(Vec3, f32)>,
    /// Whether she runs straight there (off a ledge: no path goes there).
    straight: bool,
    /// A route's hunt: every foe within this, seen or not.
    pub hunt: Option<f32>,
    /// Keys pressed for her next tick (Action at a console, a jump).
    pub press: u32,
    /// Whom she fights, and whether hand to hand (else closing in).
    fighting: Option<(usize, bool)>,
    /// When she last turned to another foe (the world's tick).
    switched: i64,
    /// Her tactics choose whom she fights (`tactics.rs`); else she keeps
    /// to one foe till it is gone.
    pub tactics: bool,
    /// She fights hand to hand by her own judgement (`brawl/`), not the
    /// melee AI's.
    pub brawl: bool,
    /// Her brawl's tunables (`bot_knob`).
    pub knobs: brawl::Knobs,
    /// Where her brawl's choices are written, if anywhere (`bot_record`):
    /// what she saw and what she did, a line a decision.
    pub record: Option<std::cell::RefCell<std::io::LineWriter<std::fs::File>>>,
    /// A net that picks her brawl's actions in place of its rules
    /// (`bot_net`).
    pub net: Option<Rc<oni_net::Net>>,
    /// A net whose choices she is taught in place of her rules', but for
    /// her rules' gun actions (`bot_teacher`).
    pub teacher: Option<Rc<oni_net::Net>>,
    /// Her brawl's last action (for watching: `bot_action`).
    pub(crate) last: std::cell::Cell<Option<brawl::actions::Action>>,
    /// Its melee AI's profile: her class's, its reflexes at their best.
    profile: Option<Rc<Profile>>,
    /// Her headway (`walk.rs`).
    progress: walk::Progress,
    /// Her pickups (`items.rs`).
    items: items::Items,
    /// Times she was put on because stuck.
    pub stuck: u32,
    /// Frames a console's text has been up (turned a page at a time).
    reading: u32,
}

impl Bot {
    pub fn new() -> Bot {
        Bot {
            goal: None,
            straight: false,
            hunt: None,
            press: 0,
            fighting: None,
            switched: 0,
            tactics: false,
            brawl: false,
            knobs: brawl::Knobs::default(),
            record: None,
            net: None,
            teacher: None,
            last: std::cell::Cell::new(None),
            profile: None,
            progress: walk::Progress::default(),
            items: items::Items::default(),
            stuck: 0,
            reading: 0,
        }
    }

    /// Sends her to a point (within a distance) by the level's paths, or
    /// nowhere.
    pub fn go(&mut self, to: Option<(Vec3, f32)>) {
        self.goal = to;
        self.straight = false;
    }

    /// Sends her straight toward `at`, by no path (off a ledge).
    pub fn run_straight(&mut self, at: Vec3) {
        self.goal = Some((at, 4.0));
        self.straight = true;
    }

    /// A route's errand: fetch the powerups (of `kind`) within `radius`.
    pub fn send_for(&mut self, kind: Option<String>, radius: f32) {
        self.items.errand = Some((kind, radius));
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

/// Whether feet at `feet` have reached `goal`: within `near` across, and
/// on its floor.
pub fn reached(feet: Vec3, goal: Vec3, near: f32) -> bool {
    let across = (feet - goal).truncate_y();
    across.length() <= near && (feet.y - goal.y).abs() <= REACH_UP
}

trait TruncateY {
    fn truncate_y(self) -> glam::Vec2;
}

impl TruncateY for Vec3 {
    fn truncate_y(self) -> glam::Vec2 {
        glam::Vec2::new(self.x, self.z)
    }
}

/// A neutral hailing her from this near she answers.
const HAIL: f32 = 80.0;

/// The bot's turn, before the paths are planned: hands off in a
/// cutscene or with her input off; else fight the nearest foe, or walk
/// toward the route's point.
pub fn tick(w: &mut World) {
    let Some(mut bot) = w.bot.take() else {
        return;
    };
    let free = w.input.enabled
        && !w.cutscene.on
        && w.player()
            .is_some_and(|p| p.alive() && p.film.is_none() && p.console.is_none());
    if free {
        w.input.ai_control = true;
        items::heal(w, &mut bot);
        if bot.brawl {
            w.bot = Some(bot);
            guns::grab(w);
            bot = w.bot.take().unwrap_or_default();
        }
        // (One hailing her from near by, or talking with her — a gift on
        // its way: she stays with it till it is done. Her keys aren't a
        // player's, so walking off wouldn't end it, and Action stays locked
        // meanwhile. One hailing from afar she leaves: no going back across
        // the level for it.)
        let me = w.fighters[PLAYER].feet();
        let hailed = w
            .neutral_hailing(PLAYER)
            .filter(|&i| w.fighters[i].feet().distance(me) <= HAIL)
            .or(w.fighters[PLAYER].talk.with);
        match fight::foe(w, &bot) {
            Some(j) => fight::fight(w, &mut bot, j),
            None if hailed.is_some() => {
                fight::stop(w, &mut bot);
                walk::answer(w, &mut bot, hailed.unwrap_or_default());
            }
            None => match items::wanted(w, &bot) {
                Some(at) => {
                    fight::stop(w, &mut bot);
                    items::fetch(w, &mut bot, at);
                    bot.progress.hold();
                }
                None => walk::walk(w, &mut bot),
            },
        }
    } else {
        if bot.fighting.take().is_some() {
            walk::release(w);
        }
        // (Standing still while she can't move is no lack of headway.)
        bot.progress.hold();
    }
    w.bot = Some(bot);
}

/// Her decision this tick when she fights by her own judgement (`brawl/`),
/// in place of a melee AI's: the world's step calls it with the melee AIs'
/// decisions.
pub fn decide(w: &World, decisions: &mut [Option<crate::ai::melee::brain::Output>]) {
    let Some(
        bot @ Bot {
            brawl: true,
            fighting: Some((foe, true)),
            ..
        },
    ) = w.bot.as_ref()
    else {
        return;
    };
    let foe = *foe;
    if w.input.ai_control && foe < w.fighters.len() {
        // (Her thinking looks clips up — hers and her foes' — without
        // rolling the game's random picks: the foes play as they would
        // without her judging them.)
        let streams: Vec<u32> = w.fighters.iter().map(|f| f.motion.coll.stream()).collect();
        let out = brawl::decide(w, foe, bot);
        for (f, s) in w.fighters.iter().zip(streams) {
            f.motion.coll.seed(s);
        }
        if let Some(d) = decisions.get_mut(PLAYER) {
            *d = Some(out);
        }
    }
}

/// A frame with the game standing still: a console's text up, the bot
/// turns its pages (the game's Next), one every `READ_FRAMES`. The hosts
/// call it while the game is held.
pub fn reads(w: &mut World) {
    let Some(bot) = w.bot.as_mut() else {
        return;
    };
    if w.hud.text_console.is_none() {
        bot.reading = 0;
        return;
    }
    bot.reading += 1;
    if bot.reading >= READ_FRAMES {
        bot.reading = 0;
        w.hud.text_console_next();
    }
}

/// The keys the bot presses for her this tick (taken).
pub fn keys(w: &mut World) -> u32 {
    w.bot.as_mut().map_or(0, |b| std::mem::take(&mut b.press))
}

/// The bot presses `keys` for her next tick.
pub fn press(w: &mut World, keys: u32) {
    if let Some(b) = w.bot.as_mut() {
        b.press |= keys;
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
