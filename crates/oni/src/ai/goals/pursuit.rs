//! Pursuit: investigating a contact (`AI2_Pursuit`).

use std::f32::consts::PI;

use glam::Vec3;

use super::scan::{Scan, Times};
use super::{Agent, Ctx, Goal, Look, SEE};
use crate::ai::perception::{Alert, Priority, Strength};
use crate::ai::yaw_toward;
use crate::anim::input::key;
use crate::world::vocal;

/// Pursuit: going to a contact.
const PURSUIT_SCAN_DIST: f32 = 200.0;
const PURSUIT_STOP_DIST: f32 = 60.0;

const PURSUIT_CLOSE_DIST: f32 = 12.0;
const PURSUIT_LOS_CHECKS: u32 = 6;

const PURSUIT_SCAN: Times = Times::new(40, 40);
const PURSUIT_SCAN_RANGE: f32 = 70.0 * PI / 180.0;

const PURSUIT_LOOK_DIR: Times = Times::new(100, 100);
const PURSUIT_LOOK_ANGLE: Times = Times::new(40, 40);

const PURSUIT_LOOK_RANGE: f32 = PI / 4.0;
const PURSUIT_GLANCE_FIRST: u32 = 80;

const PURSUIT_LOOK_AFTER_ARRIVING: u32 = 600;

/// Pursuit modes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PursuitMode {
    None,
    Forget,
    GoTo,
    Wait,
    Look,
    Move,
    Hunt,
    Glance,
}

impl PursuitMode {
    fn from_name(n: &str) -> PursuitMode {
        match n {
            "forget" => PursuitMode::Forget,
            "goTo" => PursuitMode::GoTo,
            "wait" => PursuitMode::Wait,
            "look" => PursuitMode::Look,
            "move" => PursuitMode::Move,
            "hunt" => PursuitMode::Hunt,
            "glance" => PursuitMode::Glance,
            _ => PursuitMode::None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            PursuitMode::None => "none",
            PursuitMode::Forget => "forget",
            PursuitMode::GoTo => "goTo",
            PursuitMode::Wait => "wait",
            PursuitMode::Look => "look",
            PursuitMode::Move => "move",
            PursuitMode::Hunt => "hunt",
            PursuitMode::Glance => "glance",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Initial,
    PostGlance,
    PostArrival,
    ChangeTarget,
}

/// Investigating a contact.
#[derive(Clone, Debug)]
pub struct Pursuit {
    /// The contact pursued (its serial).
    pub target: u32,
    pub mode: PursuitMode,
    delay: u32,
    certain: bool,
    danger: bool,
    last_los_check: u64,
    los_ok: u32,
    los_seen: bool,
    close: bool,
    pub(super) running: bool,
    scanning: bool,
    scan: Scan,
    /// When it next says its pursuit line (ticks).
    say_timer: u32,
}

impl Agent {
    pub(super) fn enter_pursuit(&mut self, id: u32, cx: &mut Ctx) {
        let Some(c) = cx.perception.contact(id).cloned() else {
            return;
        };
        self.exit(cx);
        let danger = cx.alert() >= Alert::Medium;
        let mut p = Pursuit {
            target: id,
            mode: PursuitMode::Glance,
            delay: 0,
            certain: c.highest >= Strength::Definite,
            danger,
            last_los_check: 0,
            los_ok: 0,
            los_seen: false,
            close: false,
            running: false,
            scanning: false,
            scan: Scan::default(),
            say_timer: 120,
        };
        if danger && self.desire_pursuit(&p, Check::Initial, cx) {
            p.mode = PursuitMode::GoTo;
        } else {
            p.mode = PursuitMode::Glance;
            p.delay = c.stimulus.glance();
        }
        self.goal = Goal::Pursuit(Box::new(p));
        let mode = self.pursuit().mode;
        eprintln!("ai: {} → pursuit ({})", self.name, mode.name());
        self.change_mode(cx);
        self.begin_mode(cx);
    }

    fn pursuit(&mut self) -> &mut Pursuit {
        match &mut self.goal {
            Goal::Pursuit(p) => p,
            _ => unreachable!("not pursuing"),
        }
    }

    fn desire_pursuit(&self, p: &Pursuit, check: Check, cx: &Ctx) -> bool {
        let Some(c) = cx.perception.contact(p.target) else {
            return false;
        };
        if check != Check::Initial && c.priority == Priority::Friendly {
            return false;
        }
        if cx.alert() < self.investigate_alert {
            return false;
        }
        let limit = self.profile.pursuit_distance;
        if limit == 0.0 {
            return true;
        }
        match check {
            Check::PostArrival | Check::ChangeTarget => match self.job_location {
                // No way back counts as close enough. (Without a job
                // location the original reads an unset flag: pursue.)
                Some(home) => (cx.path_length)(cx.feet, home).is_none_or(|d| d < limit),
                None => true,
            },
            _ => (cx.path_length)(cx.feet, c.location).is_some_and(|d| d < limit),
        }
    }

    /// Picks the mode the contact's strength calls for. True if it changed.
    fn change_mode(&mut self, cx: &mut Ctx) -> bool {
        let alerted = cx.alert() >= Alert::Medium;
        let settings = self.pursue.clone();
        let investigate = self.class.investigate_body;
        let strength = cx
            .perception
            .contact(self.pursuit().target)
            .map_or(Strength::Forgotten, |c| c.strength);
        let p = self.pursuit();
        if p.delay > 0 {
            return false;
        }
        let mut force = false;
        let new = if p.mode == PursuitMode::Forget {
            force = true;
            PursuitMode::Forget
        } else {
            match strength {
                Strength::Definite | Strength::Strong => {
                    if strength == Strength::Definite {
                        p.certain = true;
                    }
                    PursuitMode::from_name(if alerted {
                        &settings.strong_seen
                    } else {
                        &settings.strong_unseen
                    })
                }
                Strength::Weak => PursuitMode::from_name(if alerted {
                    &settings.weak_seen
                } else {
                    &settings.weak_unseen
                }),
                Strength::Forgotten => {
                    if settings.lost == "keepLooking" {
                        PursuitMode::None
                    } else {
                        force = true;
                        PursuitMode::Forget
                    }
                }
                Strength::Dead => {
                    p.delay = investigate;
                    return true;
                }
            }
        };
        if new == PursuitMode::None || (new != PursuitMode::Forget && new == p.mode) {
            return false;
        }
        if p.mode == PursuitMode::GoTo && !force {
            return false; // don't interrupt going there
        }
        p.mode = new;
        true
    }

    fn begin_mode(&mut self, cx: &mut Ctx) {
        let Some(c) = cx.perception.contact(self.pursuit().target).cloned() else {
            self.return_to_job(true, true, cx);
            return;
        };
        self.halt();
        self.look = Look::None;
        let mode = self.pursuit().mode;
        match mode {
            PursuitMode::Forget => {
                // Told to raise the alarm when it loses someone it was sure of.
                if self.pursue.lost == "alarm" && self.pursuit().certain {
                    let console = self.alarm_console.or_else(|| self.find_alarm(cx));
                    if console.is_some() && self.alarm_setup(console, cx) {
                        return;
                    }
                }
                eprintln!("ai: {}: pursuit over", self.name);
                self.return_to_job(true, true, cx);
            }
            PursuitMode::GoTo => {
                let p = self.pursuit();
                p.last_los_check = 0;
                p.los_ok = 0;
                p.los_seen = false;
                p.running = p.danger;
                p.scanning = false;
                self.go_to_ignoring(c.location, PURSUIT_CLOSE_DIST, c.who, cx);
            }
            PursuitMode::Look => {
                let to = yaw_toward(cx.feet, c.location);
                let p = self.pursuit();
                if !p.scanning {
                    p.scan = Scan::reset(Some(to));
                    p.scanning = true;
                }
                p.scan.stay_facing = false;
                p.scan.dir_times = PURSUIT_LOOK_DIR;
                p.scan.angle_times = PURSUIT_LOOK_ANGLE;
                p.scan.angle_range = PURSUIT_LOOK_RANGE;
            }
            PursuitMode::Glance => {
                let to = yaw_toward(cx.feet, c.location);
                let p = self.pursuit();
                p.scanning = false;
                p.scan = Scan::reset(Some(to));
                p.scan.dir_times = Times::new(0, 0);
                p.scan.angle_times = PURSUIT_LOOK_ANGLE;
                p.scan.angle_range = PURSUIT_LOOK_RANGE;
                p.scan.dir_timer = 10000;
                p.scan.has_dir = true;
                p.scan.dir = to;
                p.scan.look = to;
                p.scan.angle_timer = PURSUIT_GLANCE_FIRST;
                p.scan.offset = 0.0;
                self.look = Look::Dir(to);
            }
            // Hunting and moving were never implemented: they stand.
            PursuitMode::Hunt | PursuitMode::Move | PursuitMode::Wait | PursuitMode::None => {}
        }
    }

    fn next_mode(&mut self, cx: &mut Ctx) {
        let prev = self.pursuit().mode;
        let friendly_seen = cx
            .perception
            .contact(self.pursuit().target)
            .is_some_and(|c| c.priority == Priority::Friendly && c.strength == Strength::Definite);
        match prev {
            PursuitMode::GoTo => {
                let p = self.pursuit();
                if friendly_seen {
                    p.mode = PursuitMode::Glance;
                    p.delay = PURSUIT_GLANCE_FIRST;
                } else {
                    p.mode = PursuitMode::Look;
                    p.delay = PURSUIT_LOOK_AFTER_ARRIVING;
                }
            }
            PursuitMode::Glance => {
                let p = self.pursuit().clone();
                let go = self.desire_pursuit(&p, Check::PostGlance, cx);
                self.pursuit().mode = if go {
                    PursuitMode::GoTo
                } else {
                    PursuitMode::Forget
                };
            }
            PursuitMode::Look => {
                let p = self.pursuit().clone();
                if !self.desire_pursuit(&p, Check::PostArrival, cx) {
                    self.pursuit().mode = PursuitMode::Forget;
                }
                self.pursuit().delay = 0;
                self.change_mode(cx);
            }
            _ => {
                let p = self.pursuit();
                p.delay = 0;
                p.mode = PursuitMode::Wait;
            }
        }
        if !matches!(self.goal, Goal::Pursuit(_)) {
            return;
        }
        if self.pursuit().mode != prev {
            let mode = self.pursuit().mode;
            eprintln!(
                "ai: {}: pursuit {} → {}",
                self.name,
                prev.name(),
                mode.name()
            );
            self.begin_mode(cx);
        }
    }

    pub(super) fn pursuit_update(&mut self, cx: &mut Ctx) {
        if cx.fallen {
            self.press |= key::FORWARD;
        }
        if self.pursuit().delay > 0 {
            self.pursuit().delay -= 1;
            if self.pursuit().delay == 0 {
                self.next_mode(cx);
            }
        }
        if !matches!(self.goal, Goal::Pursuit(_)) {
            return;
        }
        // Actively pursuing, now and then it says so.
        let next = 720 + self.rng.next() % 180;
        let p = self.pursuit();
        if matches!(
            p.mode,
            PursuitMode::Look | PursuitMode::Hunt | PursuitMode::Move | PursuitMode::Wait
        ) && p.say_timer > 0
        {
            p.say_timer -= 1;
            if p.say_timer == 0 {
                p.say_timer = next;
                cx.perception.vocals.push(vocal::PURSUE);
            }
        }
        let facing = cx.facing;
        match self.pursuit().mode {
            PursuitMode::GoTo => self.goto_update(cx),
            PursuitMode::Look | PursuitMode::Glance => {
                let clear = cx.clear_toward();
                let Goal::Pursuit(p) = &mut self.goal else {
                    return;
                };
                let look = p.scan.update(facing, &mut self.rng, &clear);
                self.look = Look::Dir(look);
            }
            _ => {}
        }
    }

    fn goto_update(&mut self, cx: &mut Ctx) {
        let target = self.pursuit().target;
        cx.perception.hold(target);
        let Some(location) = cx.perception.contact(target).map(|c| c.location) else {
            return;
        };
        let dist = self.distance_to_dest(cx);
        let mut finished = false;
        let mut scan = false;
        if self.arrived(cx) || dist < PURSUIT_CLOSE_DIST {
            finished = true;
        } else if dist > PURSUIT_SCAN_DIST {
            let p = self.pursuit();
            p.running = p.danger;
        } else {
            // Can it see the place it is heading for? (The original meant to
            // check every 15 ticks but never moves its timer on: it checks
            // every tick.)
            let every = cx.quirks.investigate_check_every();
            let now = cx.now;
            let due = now >= self.pursuit().last_los_check + every;
            let los = if due {
                let seen = (cx.sight)(cx.eye, location + Vec3::Y * 5.0, SEE);
                let p = self.pursuit();
                p.last_los_check = now;
                p.los_seen = seen;
                if seen && dist < PURSUIT_STOP_DIST {
                    p.los_ok += 1;
                } else if !seen {
                    p.los_ok = 0;
                }
                seen
            } else {
                self.pursuit().los_seen
            };
            let p = self.pursuit();
            if los {
                scan = true;
                if dist < PURSUIT_STOP_DIST {
                    if p.los_ok >= PURSUIT_LOS_CHECKS {
                        finished = true;
                    }
                } else {
                    p.running = !p.close && p.danger;
                }
            }
        }
        if finished {
            let p = self.pursuit();
            p.close = true;
            p.running = false;
            p.scanning = false;
            self.next_mode(cx);
            if !matches!(self.goal, Goal::Pursuit(_)) {
                return;
            }
        }
        if self.pursuit().mode != PursuitMode::GoTo {
            return;
        }
        if scan {
            let facing = cx.facing;
            let clear = cx.clear_toward();
            let Goal::Pursuit(p) = &mut self.goal else {
                return;
            };
            if !p.scanning {
                p.scan = Scan::reset(Some(yaw_toward(cx.feet, location)));
                p.scanning = true;
                p.scan.stay_facing = true;
                p.scan.stay_dir = Some(facing);
                p.scan.stay_range = PURSUIT_SCAN_RANGE;
                p.scan.dir_timer = 0;
                p.scan.dir_times = PURSUIT_SCAN;
                p.scan.angle_range = 0.0;
                p.scan.angle_timer = 0;
            }
            let look = p.scan.update(facing, &mut self.rng, &clear);
            self.look = Look::Dir(look);
        } else {
            self.pursuit().scanning = false;
            self.look = Look::None;
        }
    }

    pub(super) fn pursuit_knowledge(&mut self, id: u32, degrade: bool, cx: &mut Ctx) {
        let alerted = cx.alert() >= Alert::Medium;
        self.pursuit().danger = alerted;
        let target = self.pursuit().target;
        if degrade && id == target && self.change_mode(cx) {
            self.begin_mode(cx);
            if !matches!(self.goal, Goal::Pursuit(_)) {
                return;
            }
        }
        let best = cx.perception.contacts.first().cloned();
        let investigate = match best {
            None => true,
            Some(b) if b.id == self.pursuit().target => !degrade,
            Some(b) if b.priority >= Priority::HostileNoThreat => {
                self.pursuit().target = b.id;
                true
            }
            _ => false,
        };
        if !investigate {
            return;
        }
        let p = self.pursuit().clone();
        if !self.desire_pursuit(&p, Check::ChangeTarget, cx) {
            return;
        }
        self.pursuit().mode = PursuitMode::GoTo;
        self.begin_mode(cx);
    }
}
