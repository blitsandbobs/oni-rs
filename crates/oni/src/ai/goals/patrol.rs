//! Patrols: walking a waypoint program (`AI2_Patrol`).

use std::f32::consts::PI;
use std::rc::Rc;

use glam::Vec3;

use super::scan::{Scan, Times};
use super::{Agent, Ctx, Goal, Job, Look, MoveMode};
use crate::ai::level::{PatrolPath, Target, Waypoint};
use crate::ai::navigate::State as NavState;
use crate::ai::ranged::Targeting;
use crate::ai::relative;
use crate::anim::input::key;

/// A resumed patrol is back on its path within this of where it left it.
const RETURN_TO_PATH: f32 = 40.0;

/// Give up on a patrol waypoint after this many failed paths.
const PATROL_FAILS: u32 = 4;

/// Patrol guard look-around: a new direction every 240–480 ticks, offsets of
/// ±45° every 90–150.
pub(super) const GUARD_DIR: Times = Times::new(240, 240);
pub(super) const GUARD_ANGLE: Times = Times::new(90, 60);

pub(super) const GUARD_ANGLE_RANGE: f32 = PI / 4.0;

/// Patrol scan offsets every 60–100 ticks.
const SCAN_ANGLE: Times = Times::new(60, 40);

/// A moving scan follows a change of course of more than this.
const SCAN_RECALC: f32 = 3.0 * PI / 180.0;

/// A patrol in progress.
#[derive(Clone, Debug)]
pub struct Patrol {
    pub path: Rc<PatrolPath>,
    pub current: usize,
    begun: bool,
    pub(super) pause: u32,
    scanguard: u32,
    scanning: bool,
    guarding: bool,
    started_guarding: bool,
    scan: Scan,
    done_glance: Option<usize>,
    stationary_glance: bool,
    pub locked: bool,
    /// Walking back to where it left the path.
    pub(super) return_to: Option<Vec3>,
    pub(super) prev_point: Vec3,
    pub(super) on_path: bool,
    failed: bool,
    fails: u32,
    movement_waypoint: Option<usize>,
    pub(super) shooting: u32,
    scan_course: Option<f32>,
    /// Shooting at a flag: where, the extra spread, and its aim on it.
    pub(super) shoot_at: Option<Vec3>,
    pub(super) shoot_spread: f32,
    pub(super) shot: Option<Box<Targeting>>,
}

impl Patrol {
    pub fn new(path: Rc<PatrolPath>) -> Patrol {
        Patrol {
            path,
            current: 0,
            begun: false,
            pause: 0,
            scanguard: 0,
            scanning: false,
            guarding: false,
            started_guarding: false,
            scan: Scan::default(),
            done_glance: None,
            stationary_glance: false,
            locked: false,
            return_to: None,
            prev_point: Vec3::ZERO,
            on_path: false,
            failed: false,
            fails: 0,
            movement_waypoint: None,
            shooting: 0,
            shoot_at: None,
            shoot_spread: 0.0,
            shot: None,
            scan_course: None,
        }
    }
}

/// The flag a movement waypoint heads for (the waypoints a resumed patrol
/// may rejoin at).
fn movement_flag(w: &Waypoint) -> Option<i16> {
    match w {
        Waypoint::MoveTo {
            at: Target::Flag(f),
            ..
        }
        | Waypoint::LookAt(Target::Flag(f)) => Some(*f),
        Waypoint::Guard { flag, .. } => Some(*flag),
        _ => None,
    }
}

impl Agent {
    pub(super) fn patrol(&mut self) -> &mut Patrol {
        match (&mut self.goal, &mut self.job) {
            (Goal::Path(p), _) => p,
            (_, Job::Patrol(p)) => p,
            _ => unreachable!("not patrolling"),
        }
    }

    pub(super) fn patrol_enter(&mut self, cx: &mut Ctx) {
        let level = cx.level;
        let begun = self.patrol().begun;
        if begun {
            let nearest = self.patrol().path.return_to_nearest;
            let p = self.patrol();
            if p.current >= p.path.waypoints.len() {
                p.current = 0;
            }
            if nearest {
                // Resume at the movement waypoint nearest by path.
                let path = p.path.clone();
                let mut best: Option<(usize, f32)> = None;
                for (i, w) in path.waypoints.iter().enumerate() {
                    let Some(flag) = movement_flag(w) else {
                        continue;
                    };
                    let Some(f) = level.flags.get(&flag) else {
                        continue;
                    };
                    if let Some(d) = (cx.path_length)(cx.feet, f.at) {
                        if best.is_none_or(|(_, b)| d < b) {
                            best = Some((i, d));
                        }
                    }
                }
                if let Some((i, _)) = best {
                    let p = self.patrol();
                    p.current = i;
                    p.return_to = None;
                }
            }
        } else {
            let p = self.patrol();
            *p = Patrol::new(p.path.clone());
            p.begun = true;
        }
        self.patrol().on_path = false;
        let i = self.patrol().current;
        self.do_waypoint(i, true, false, cx);
    }

    /// Runs a waypoint's command (`fresh`: just reached it).
    fn do_waypoint(&mut self, index: usize, fresh: bool, retry: bool, cx: &mut Ctx) {
        let level = cx.level;
        if !retry {
            let p = self.patrol();
            p.failed = false;
            p.fails = 0;
        }
        if let Some(back) = self.patrol().return_to {
            self.go_to(back, RETURN_TO_PATH, false, None, cx);
            return;
        }
        let Some(w) = self.patrol().path.waypoints.get(index).cloned() else {
            return;
        };
        if movement_flag(&w).is_some()
            || matches!(
                w,
                Waypoint::MoveTo {
                    at: Target::Point(_),
                    ..
                }
            )
        {
            self.patrol().movement_waypoint = Some(index);
        }
        let flag = |id: i16| level.flags.get(&id).copied();
        match w {
            Waypoint::MoveTo {
                at,
                stop,
                face,
                within,
            } => {
                let facing = match (face, at) {
                    (true, Target::Flag(id)) => flag(id).map(|f| f.facing),
                    _ => None,
                };
                match level.place(at) {
                    Some(p) => self.go_to(p, within, stop, facing, cx),
                    None => eprintln!("ai: {}: patrol: no flag {:?}", self.name, at),
                }
            }
            Waypoint::Stop => self.patrol_finish(cx),
            Waypoint::Pause(n) => {
                if fresh {
                    self.patrol().pause = n;
                    self.halt();
                }
            }
            Waypoint::LookAt(t) => {
                if let Some(p) = level.place(t) {
                    self.look = Look::At(p);
                }
            }
            Waypoint::Loop => {
                // (A loop as the first waypoint would recurse for ever.)
                if index != 0 {
                    self.patrol().current = 0;
                    self.do_waypoint(0, true, false, cx);
                }
            }
            Waypoint::LoopTo(to) => self.loop_to(to, cx),
            Waypoint::Pace(m) => self.mode = MoveMode::from_name(&m),
            Waypoint::StopLooking => self.look = Look::None,
            Waypoint::LookInDirection | Waypoint::FreeFacing => {}
            Waypoint::Glance { .. } | Waypoint::Scan { .. } => {} // in `fulfilled`
            Waypoint::StopScanning => {
                let p = self.patrol();
                if p.scanning {
                    p.scanning = false;
                    p.scanguard = 0;
                    self.look = Look::None;
                }
            }
            Waypoint::Guard { flag: id, .. } => self.go_guard(id, cx),
            Waypoint::Script { name, wait } => {
                // The mission runs it (with this character's name); a played
                // script holds the patrol until it ends.
                self.scripts.push(name);
                if wait {
                    self.waiting_script = true;
                }
            }
            Waypoint::Lock(lock) => self.lock(lock, cx),
            Waypoint::ShootAt {
                at,
                ticks,
                inaccuracy,
            } => {
                // Shoots at the spot for its time (no gun: just waits).
                let point = level.place(at);
                let p = self.patrol();
                p.shooting = ticks;
                p.shoot_at = point;
                p.shoot_spread = inaccuracy;
                p.shot = None;
            }
        }
    }

    /// On to waypoint `to` (the next one if that is where it is).
    fn loop_to(&mut self, to: usize, cx: &mut Ctx) {
        let n = self.patrol().path.waypoints.len();
        let cur = self.patrol().current;
        let mut next = to.min(n.saturating_sub(1));
        if next == cur {
            next = (cur + 1) % n.max(1);
        }
        if next != cur {
            self.patrol().current = next;
            self.do_waypoint(next, true, false, cx);
        }
    }

    /// To a guard flag, to stand facing its way.
    fn go_guard(&mut self, id: i16, cx: &mut Ctx) {
        match cx.level.flags.get(&id).copied() {
            Some(f) => self.go_to(f.at, 0.0, true, Some(f.facing), cx),
            None => eprintln!("ai: {}: patrol: no flag {id}", self.name),
        }
        let p = self.patrol();
        p.started_guarding = false;
        p.guarding = false;
        p.scanguard = 0;
    }

    /// Locks the patrol against distraction, or releases it — then it
    /// reacts to what it knows.
    fn lock(&mut self, lock: bool, cx: &mut Ctx) {
        self.patrol().locked = lock;
        cx.perception.locked = lock;
        if lock {
            return;
        }
        for n in cx.perception.reconsider(cx.now) {
            self.notice(n, cx);
            if !self.patrolling() {
                return;
            }
        }
    }

    fn patrol_finish(&mut self, cx: &mut Ctx) {
        let p = self.patrol();
        if p.current >= p.path.waypoints.len() {
            p.current = 0;
        }
        if matches!(self.goal, Goal::Path(_)) {
            // A script's patrol: back to the job.
            eprintln!("ai: {}: path over", self.name);
            self.return_to_job(true, false, cx);
            return;
        }
        // A job patrol that ends stands idle.
        self.exit(cx);
        self.enter_idle(cx);
        eprintln!("ai: {}: patrol over → idle", self.name);
    }

    /// Moves to the next waypoint. True when the patrol is over (or left).
    fn advance_waypoint(&mut self, cx: &mut Ctx) -> bool {
        let p = self.patrol();
        p.current += 1;
        p.fails = 0;
        p.done_glance = None;
        if p.current >= p.path.waypoints.len() {
            self.patrol_finish(cx);
            return true;
        }
        let i = p.current;
        self.do_waypoint(i, true, false, cx);
        !self.patrolling()
    }

    pub(super) fn patrol_update(&mut self, cx: &mut Ctx) {
        if self.patrol().pause > 0 {
            self.patrol().pause -= 1;
            if self.patrol().pause > 0 {
                self.halt();
                return;
            }
            let i = self.patrol().current;
            self.do_waypoint(i, false, false, cx);
        }
        if self.patrol().shooting > 0 {
            self.patrol().shooting -= 1;
            self.shoot_at_spot(cx);
        }
        if self.patrol().scanguard > 0 {
            let p = self.patrol();
            p.scanguard -= 1;
            if p.scanguard == 0 {
                p.scanning = false;
                p.guarding = false;
                self.look = Look::None;
                // (A moving scan's end advances whatever waypoint is current
                // by then — the original's behaviour, kept.)
                if self.advance_waypoint(cx) {
                    return;
                }
            }
        }
        if self.path_failed() {
            self.patrol().failed = true;
        }
        let mut skip = false;
        if self.patrol().failed {
            let name = self.name.clone();
            let p = self.patrol();
            p.failed = false;
            p.fails += 1;
            if p.fails >= PATROL_FAILS {
                eprintln!(
                    "ai: {name}: patrol {}: giving up on waypoint {}",
                    p.path.name, p.current
                );
                skip = true;
            } else if let Some(m) = p.movement_waypoint {
                self.do_waypoint(m, true, true, cx);
            }
        }
        let start = self.patrol().current;
        while skip || self.fulfilled(cx) {
            skip = false;
            self.advance_waypoint(cx);
            if !self.patrolling() {
                return;
            }
            if self.patrol().current == start {
                eprintln!("ai: {}: patrol loops endlessly, aborting", self.name);
                self.patrol_finish(cx);
                return;
            }
        }
        if cx.fallen && !self.arrived(cx) {
            self.press |= key::FORWARD;
        }
        let clear = cx.clear_toward();
        let facing = cx.facing;
        let course = self
            .nav
            .as_ref()
            .filter(|n| n.state == NavState::Following)
            .map(|_| facing);
        let p = match (&mut self.goal, &mut self.job) {
            (Goal::Path(p), _) => p,
            (Goal::Job, Job::Patrol(p)) => p,
            _ => return,
        };
        if p.scanning {
            if let Some(c) = course {
                if p.scan_course
                    .is_none_or(|old| relative(c - old).abs() > SCAN_RECALC)
                {
                    p.scan_course = Some(c);
                    p.scan.has_dir = true;
                    p.scan.dir = c;
                    p.scan.look = c + p.scan.offset;
                }
            }
            let look = p.scan.update(facing, &mut self.rng, &clear);
            self.look = Look::Dir(look);
        } else if p.guarding {
            let look = p.scan.update(facing, &mut self.rng, &clear);
            self.look = Look::Dir(look);
        }
    }

    /// Whether the current waypoint is done (and starts glances / scans /
    /// guarding as it gets to them).
    fn fulfilled(&mut self, cx: &mut Ctx) -> bool {
        if self.patrol().pause > 0 || self.patrol().failed {
            return false;
        }
        if self.patrol().return_to.is_some() {
            if !self.arrived(cx) {
                return false;
            }
            self.patrol().return_to = None;
            let i = self.patrol().current;
            self.do_waypoint(i, true, false, cx);
        }
        let i = self.patrol().current;
        let Some(w) = self.patrol().path.waypoints.get(i).cloned() else {
            return true;
        };
        match w {
            Waypoint::MoveTo { face, .. } => self.moved_to(face, cx),
            Waypoint::Glance { .. } | Waypoint::Scan { .. } => self.glanced(&w, i, cx),
            Waypoint::Guard { ticks, angle, .. } => self.guarded(ticks, angle, cx),
            Waypoint::ShootAt { .. } => self.patrol().shooting == 0,
            Waypoint::Script { wait: true, .. } => !self.waiting_script,
            _ => true,
        }
    }

    /// A move waypoint is done on arrival — or, with no facing to end
    /// with, once within its distance.
    fn moved_to(&mut self, face: bool, cx: &Ctx) -> bool {
        if self.arrived(cx) {
            self.patrol().on_path = true;
            return true;
        }
        if let Some(d) = self.dest {
            if !face && d.within > 0.0 && self.distance_to_dest(cx) < d.within {
                self.patrol().on_path = true;
                return true;
            }
        }
        false
    }

    /// A glance or scan waypoint: starts it on getting there; done at once
    /// unless it stopped for it, then once the glance or scan is over.
    fn glanced(&mut self, w: &Waypoint, i: usize, cx: &mut Ctx) -> bool {
        if self.patrol().done_glance == Some(i) {
            let glancing = self.glance.is_some();
            let p = self.patrol();
            return if p.stationary_glance {
                !glancing && !p.scanning
            } else {
                true
            };
        }
        if self.glance.is_some() || self.patrol().scanning {
            return false;
        }
        match *w {
            Waypoint::Glance { at, ticks } => match cx.level.place(at) {
                Some(p) => self.glance_at(p, ticks, cx),
                None => return true,
            },
            Waypoint::Scan { ticks, angle } => {
                let facing = cx.facing;
                let p = self.patrol();
                p.scan = Scan::reset(Some(facing));
                p.scanning = true;
                p.guarding = false;
                p.scanguard = ticks;
                p.scan_course = None;
                p.scan.dir_times = Times::new(10000, 0);
                p.scan.angle_times = SCAN_ANGLE;
                p.scan.angle_range = angle;
            }
            _ => unreachable!(),
        }
        let stopped = self.dest.is_none_or(|d| d.stop) && self.arrived(cx);
        let p = self.patrol();
        p.done_glance = Some(i);
        p.stationary_glance = stopped;
        if stopped {
            self.halt();
            return false;
        }
        true
    }

    /// A guard waypoint: on arrival it starts guarding (looking about round
    /// the flag's facing), done once the guarding is over.
    fn guarded(&mut self, ticks: Option<u32>, angle: f32, cx: &Ctx) -> bool {
        if !self.arrived(cx) {
            return false;
        }
        let facing = self.dest.and_then(|d| d.face).unwrap_or(cx.facing);
        let p = self.patrol();
        p.on_path = true;
        if !p.started_guarding {
            p.scan = Scan::reset(Some(cx.facing));
            p.scanning = false;
            p.guarding = true;
            p.started_guarding = true;
            p.scanguard = ticks.unwrap_or(0);
            p.scan.stay_facing = true;
            p.scan.stay_dir = Some(facing);
            p.scan.stay_range = angle.clamp(0.0, PI);
            p.scan.dir_times = GUARD_DIR;
            p.scan.angle_times = GUARD_ANGLE;
            p.scan.angle_range = GUARD_ANGLE_RANGE;
        }
        !p.guarding
    }
}
