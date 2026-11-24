//! Consoles (data `levels/NN/consoles.json`): terminals a character uses with the Action
//! key — it walks up to the console's action marker, plays the console
//! animation, and on its action frame the console fires its event list
//! (scripts, other consoles, alarms, doors, …).

use std::f32::consts::PI;
use std::path::Path;

use glam::{Mat3, Vec3};
use oni_schema::files;
use oni_schema::files::ConsolesFile;

use crate::ai::perception::{Percept, Stimulus, Strength};
use crate::ai::Brain;
use crate::angle::wrap_pi as wrap;
use crate::anim::motion::Urge;
use crate::anim::reaction;
use crate::anim::types::{st, ty};
use crate::json;

use super::{ScriptCall, World};

/// Something an event list does (`Oni_Event`).
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Script(String),
    ActivateConsole(u16),
    DeactivateConsole(u16),
    ActivateAlarm(u16),
    LockDoor(u16),
    UnlockDoor(u16),
    ActivateLaser(u16),
    DeactivateLaser(u16),
    ActivateTurret(u16),
    DeactivateTurret(u16),
    /// Anything else (not modelled).
    Other(String, u16),
}

/// An event from its JSON form.
impl From<&files::Event> for Event {
    fn from(e: &files::Event) -> Event {
        use oni_schema::files::Event as F;
        match e {
            F::Script { script } => Event::Script(script.clone()),
            F::ActivateConsole { id } => Event::ActivateConsole(*id),
            F::DeactivateConsole { id } => Event::DeactivateConsole(*id),
            F::ActivateAlarm { id } => Event::ActivateAlarm(*id),
            F::LockDoor { id } => Event::LockDoor(*id),
            F::UnlockDoor { id } => Event::UnlockDoor(*id),
            F::ActivateTrigger { id } => Event::ActivateLaser(*id),
            F::DeactivateTrigger { id } => Event::DeactivateLaser(*id),
            F::ActivateTurret { id } => Event::ActivateTurret(*id),
            F::DeactivateTurret { id } => Event::DeactivateTurret(*id),
            F::DeactivateAlarm { id } => Event::Other("deactivateAlarm".into(), *id),
            F::None => Event::Other("none".into(), 0),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Console {
    pub id: u16,
    pub class: String,
    pub position: Vec3,
    pub marker: Vec3,
    /// The way a user faces it.
    pub facing: f32,
    pub events: Vec<Event>,
    pub initial_active: bool,
    pub punch: bool,
    pub is_alarm: bool,
    pub active: bool,
    pub triggered: bool,
    /// Its orientation, its screen's model (under `common/`) and the screen's
    /// texture names when inactive, active, used.
    pub rotation: Mat3,
    pub screen_model: Option<String>,
    pub screens: [String; 3],
}

/// Every console (`0xFFFF` in an event list).
pub const ALL: u16 = 0xFFFF;

/// A user must stand within these of the marker: height, along its axis
/// (from 2 in front of it to 10 behind), sideways, facing.
const MARKER_HEIGHT: f32 = 8.0;
const MARKER_AHEAD: f32 = -2.0;
const MARKER_BEHIND: f32 = 10.0;
const MARKER_SIDE: f32 = 8.0;
const MARKER_FACING: f32 = 70.0 * PI / 180.0;
/// Walking in: this fast, and close enough within this.
const WALK_IN_STEP: f32 = 0.25;
const WALK_IN_DONE: f32 = 2.0;
const WALK_IN_TICKS: u64 = 180;

pub fn load(level_dir: &Path) -> Vec<Console> {
    let doc: ConsolesFile = json::read_file(level_dir.join("consoles.json"));
    doc.consoles
        .iter()
        .map(|c| {
            let has = |f: &str| c.flags.iter().any(|x| x == f);
            let initial_active = has("initialActive");
            Console {
                id: c.id,
                class: c.class.clone(),
                position: Vec3::from(c.position),
                marker: Vec3::from(c.marker.position),
                facing: c.marker.facing,
                events: c.events.iter().map(Into::into).collect(),
                initial_active,
                punch: has("punch"),
                is_alarm: has("isAlarm"),
                active: initial_active,
                triggered: false,
                rotation: Mat3::from_cols(
                    Vec3::from(c.axes[0]),
                    Vec3::from(c.axes[1]),
                    Vec3::from(c.axes[2]),
                ),
                screen_model: c.screen_model.clone(),
                screens: [
                    c.screens.inactive.clone(),
                    c.screens.active.clone(),
                    c.screens.triggered.clone(),
                ],
            }
        })
        .collect()
}

impl Console {
    /// Whether a character with its pelvis at `pelvis`, facing `facing`, is
    /// in place to use this console (`generous`: twice the sideways room,
    /// half as much again of the facing — the AI's test).
    pub fn in_reach(&self, pelvis: Vec3, facing: f32, generous: bool) -> bool {
        if (pelvis.y - self.marker.y).abs() > MARKER_HEIGHT {
            return false;
        }
        // The marker's axis, pointing away from the console (toward a user).
        let away = Vec3::new(-self.facing.sin(), 0.0, -self.facing.cos());
        let d = Vec3::new(pelvis.x - self.marker.x, 0.0, pelvis.z - self.marker.z);
        let along = d.dot(away);
        let side = (d - away * along).length();
        let (side_max, facing_max) = if generous {
            (MARKER_SIDE * 2.0, MARKER_FACING * 1.5)
        } else {
            (MARKER_SIDE, MARKER_FACING)
        };
        (MARKER_AHEAD..=MARKER_BEHIND).contains(&along)
            && side <= side_max
            && wrap(facing - self.facing).abs() <= facing_max
    }

    /// Where a user ends up: at the marker, on the console's floor.
    pub fn stand(&self) -> Vec3 {
        Vec3::new(self.marker.x, self.position.y, self.marker.z)
    }

    /// The screen it shows: inactive, active or triggered.
    pub fn screen(&self) -> &'static str {
        match (self.active, self.triggered) {
            (false, _) => "inactive",
            (true, true) => "triggered",
            (true, false) => "active",
        }
    }
}

/// A character using a console.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Use {
    /// Waiting to come to a stop.
    Stopping(usize),
    /// Walking onto the marker (give up at this tick).
    Walking(usize, u64),
    /// Playing the console animation.
    Using(usize),
}

impl Use {
    pub fn console(self) -> usize {
        match self {
            Use::Stopping(c) | Use::Walking(c, _) | Use::Using(c) => c,
        }
    }
}

/// How far a walk-in moves this tick toward `to`.
pub fn walk_in_step(from: Vec3, to: Vec3) -> (Vec3, bool) {
    let d = Vec3::new(to.x - from.x, 0.0, to.z - from.z);
    let len = d.length();
    if len <= WALK_IN_DONE {
        return (Vec3::ZERO, true);
    }
    (d / len * len.min(WALK_IN_STEP), false)
}

/// How long a walk-in may take.
pub fn walk_in_ticks() -> u64 {
    WALK_IN_TICKS
}

impl World {
    /// Fighter `user` uses console `c` (its action frame came): if it is
    /// active and not yet used, it fires its events.
    pub fn activate_console(&mut self, c: usize, user: Option<usize>) {
        let Some(k) = self.consoles.get_mut(c) else {
            return;
        };
        if !k.active || k.triggered {
            eprintln!(
                "console {}: {}",
                k.id,
                if k.active { "already used" } else { "locked" }
            );
            let what = if k.active {
                "console_already_used"
            } else {
                "console_locked"
            };
            self.console_sound(c, user, what);
            return;
        }
        k.triggered = true;
        self.console_sound(c, user, "console_activate");
        let k = &mut self.consoles[c];
        eprintln!("console {} ({}): used", k.id, k.class);
        let events = k.events.clone();
        self.run_events(&events, user);
    }

    /// Carries out an event list (`Oni_Event`), with `user` as its
    /// character.
    pub fn run_events(&mut self, events: &[Event], user: Option<usize>) {
        let who = user.map_or_else(|| "none".to_string(), |u| self.name_of(u));
        for e in events {
            match e {
                Event::Script(s) => self.outbox.script_calls.push(ScriptCall {
                    name: s.clone(),
                    args: vec![who.clone()],
                }),
                Event::ActivateConsole(id) | Event::DeactivateConsole(id) => {
                    let on = matches!(e, Event::ActivateConsole(_));
                    for k in self
                        .consoles
                        .iter_mut()
                        .filter(|k| *id == ALL || k.id == *id)
                    {
                        k.active = on;
                    }
                }
                Event::ActivateAlarm(id) => self.trip_alarm(u32::from(*id), user.unwrap_or(0)),
                Event::LockDoor(id) => self.door_set(i64::from(*id), Some(true), None),
                Event::UnlockDoor(id) => self.door_set(i64::from(*id), Some(false), None),
                // (By id only: the original's "every laser" doesn't apply here.)
                Event::ActivateLaser(id) => self.laser_set(i64::from(*id), "activate", 1.0),
                Event::DeactivateLaser(id) => self.laser_set(i64::from(*id), "deactivate", 1.0),
                Event::ActivateTurret(id) => self.turret_set(i64::from(*id), "activate"),
                Event::DeactivateTurret(id) => self.turret_set(i64::from(*id), "deactivate"),
                Event::Other(kind, id) => eprintln!("event {kind} {id} (not carried out yet)"),
            }
        }
    }

    /// An alarm of group `group` goes off, caused by fighter `cause`: every
    /// AI answering that group (not passive, not ignoring the cause) learns
    /// where the cause is, and its alarm script is due.
    pub fn trip_alarm(&mut self, group: u32, cause: usize) {
        if group >= 32 {
            return;
        }
        let Some(c) = self.fighters.get(cause) else {
            return;
        };
        let (team, at, player, now) = (c.team(), c.feet(), c.player, self.now as u64);
        for (i, f) in self.fighters.iter_mut().enumerate() {
            if i == cause
                || f.player
                || f.passive
                || !f.alive()
                || f.ai.alarm_groups & (1 << group) == 0
            {
                continue;
            }
            let Some(p) = f.ai.perception.as_mut() else {
                continue;
            };
            if p.ignores(i, cause, team, player, false) {
                continue;
            }
            p.perceive(
                Percept {
                    who: Some(cause),
                    team: Some(team),
                    stimulus: Stimulus::Alarm,
                    strength: Strength::Strong,
                    location: at,
                },
                0,
                now,
            );
            f.ai.alarmed = true;
        }
        eprintln!("alarm {group} tripped");
    }

    /// The console fighter `i` could use now (Action pressed): the one whose
    /// marker is nearest its pelvis, if it is in reach.
    pub(super) fn console_in_reach(&self, i: usize, generous: bool) -> Option<usize> {
        let f = self.fighters.get(i)?;
        let pelvis = f.sight_points().pelvis;
        let (c, k) = self.consoles.iter().enumerate().min_by(|a, b| {
            a.1.marker
                .distance_squared(pelvis)
                .total_cmp(&b.1.marker.distance_squared(pelvis))
        })?;
        k.in_reach(pelvis, f.facing.facing, generous).then_some(c)
    }

    /// One tick of fighter `i` using a console
    /// (`OCrConsole_*`): come to a stop, walk onto the
    /// marker, play the console animation, and use it on its action frame.
    pub(super) fn console_tick(&mut self, i: usize) {
        let Some(u) = self.fighters[i].console else {
            return;
        };
        let now = self.now as u64;
        let Some(k) = self.consoles.get(u.console()).cloned() else {
            self.fighters[i].console = None;
            return;
        };
        let f = &mut self.fighters[i];
        let ch = f.class.character.clone();
        let kind = f.motion.kind;
        if reaction::is_victim(kind) || kind == ty::BLOCK {
            f.console = None; // knocked out of it
            return;
        }
        match u {
            Use::Stopping(c) => {
                if f.motion.state == st::STANDING {
                    f.console = Some(Use::Walking(c, now + walk_in_ticks()));
                }
            }
            Use::Walking(c, deadline) => {
                if now > deadline {
                    f.console = None;
                    return;
                }
                f.facing.desired_facing = k.facing;
                let (step, there) = walk_in_step(f.feet(), k.stand());
                if there {
                    f.facing.facing = k.facing;
                    f.facing.desired_facing = k.facing;
                    f.teleport(k.stand());
                    f.motion.force_stand(&ch);
                    let anim = if k.punch {
                        ty::CONSOLE_PUNCH
                    } else {
                        ty::CONSOLE
                    };
                    if f.motion.request(&ch, Urge::Force, false, anim).is_none() {
                        f.motion.request(&ch, Urge::Force, false, ty::CONSOLE);
                    }
                    f.console = Some(Use::Using(c));
                } else {
                    f.physics.feet += step;
                    if f.motion.kind != ty::CONSOLE_WALK {
                        f.motion.request(&ch, Urge::Force, false, ty::CONSOLE_WALK);
                    }
                }
            }
            Use::Using(c) => {
                if !matches!(kind, ty::CONSOLE | ty::CONSOLE_PUNCH) {
                    f.console = None;
                    return;
                }
                let len = f.motion.length().saturating_sub(1);
                let fire = f.motion.current().action_frame.unwrap_or(len).min(len);
                if f.motion.frame >= fire {
                    f.console = None;
                    self.activate_console(c, Some(i));
                    if matches!(self.fighters[i].ai.brain, Some(Brain::Agent(_))) {
                        self.with_agent(i, |a, cx| a.console_used(cx));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn console() -> Console {
        Console {
            id: 1,
            class: "c".into(),
            position: Vec3::new(0.0, 0.0, 0.0),
            marker: Vec3::new(0.0, 11.7, 3.2),
            facing: PI,
            events: Vec::new(),
            initial_active: true,
            punch: false,
            is_alarm: false,
            active: true,
            triggered: false,
            rotation: glam::Mat3::IDENTITY,
            screen_model: None,
            screens: Default::default(),
        }
    }

    #[test]
    fn reach_needs_place_height_and_facing() {
        let c = console();
        // In front of it (further from the console), facing it.
        assert!(c.in_reach(Vec3::new(0.0, 10.0, 8.0), PI, false));
        // Facing away.
        assert!(!c.in_reach(Vec3::new(0.0, 10.0, 8.0), 0.0, false));
        // Too far behind the marker, too far aside, wrong floor.
        assert!(!c.in_reach(Vec3::new(0.0, 10.0, 15.0), PI, false));
        assert!(!c.in_reach(Vec3::new(9.0, 10.0, 5.0), PI, false));
        assert!(
            c.in_reach(Vec3::new(9.0, 10.0, 5.0), PI, true),
            "the AI's test allows more aside"
        );
        assert!(!c.in_reach(Vec3::new(0.0, 25.0, 5.0), PI, false));
    }
}
