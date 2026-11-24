//! Running to an alarm console (`AI2_Alarm`).

use glam::Vec3;

use super::{Agent, Ctx, Goal, MoveMode};
use crate::ai::perception::{Priority, Strength};
use crate::anim::input::key;

/// On the way to an alarm console.
#[derive(Clone, Debug)]
pub struct AlarmRun {
    /// Where it heads: a little short of the console's marker.
    dest: Vec3,
    stand_wait: u32,
}

/// Alarm runs: aim a little short of the marker, at most this many tries
/// to get there again, this long to wait to stand still at it.
const ALARM_OFFSET: f32 = 5.0;
const ALARM_REPATHS: u32 = 3;

const ALARM_STAND_WAIT: u32 = 60;

/// A marker is reached within this.
const MARKER_REACH: f32 = 10.0;

impl Agent {
    /// The nearest alarm console it can use (for scripts' orders).
    pub fn nearest_alarm(&self, cx: &Ctx) -> Option<usize> {
        self.find_alarm(cx)
    }

    /// The nearest alarm console it can use (active, not yet used) within
    /// its find distance by path.
    pub(super) fn find_alarm(&self, cx: &Ctx) -> Option<usize> {
        let limit = self.profile.alarm.find_distance;
        cx.consoles
            .iter()
            .enumerate()
            .filter(|(_, k)| k.is_alarm && k.active && !k.triggered)
            .filter_map(|(i, k)| {
                (cx.path_length)(cx.feet, k.stand())
                    .filter(|&d| d <= limit)
                    .map(|d| (i, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Sets off for alarm console `console` (None: the one it was going
    /// for). False if there is none.
    pub fn alarm_setup(&mut self, console: Option<usize>, cx: &mut Ctx) -> bool {
        let Some(c) = console.or(self.alarm_console) else {
            return false;
        };
        self.alarm_console = Some(c);
        self.fight_timer = 0;
        if self.last_alarm_console != Some(c) {
            self.alarm_repaths = 0;
            self.last_alarm_console = Some(c);
        }
        let Some(k) = cx.consoles.get(c) else {
            return false;
        };
        let dest = k.marker - Vec3::new(k.facing.sin(), 0.0, k.facing.cos()) * ALARM_OFFSET;
        let dest = Vec3::new(dest.x, k.position.y, dest.z);
        let facing = k.facing;
        self.exit(cx);
        // Everyone's harm to it so far is forgotten.
        for c in &mut cx.perception.contacts {
            c.damage = 0;
        }
        self.mode = MoveMode::RunNoAim;
        self.goal = Goal::Alarm(Box::new(AlarmRun {
            dest,
            stand_wait: 0,
        }));
        self.go_to(dest, MARKER_REACH - ALARM_OFFSET, true, Some(facing), cx);
        eprintln!("ai: {} → alarm (console {})", self.name, k.id);
        true
    }

    /// Gives up on the alarm (or it was raised): the nearest threat is
    /// pursued, else back to the job; the console is forgotten.
    pub fn alarm_stop(&mut self, cx: &mut Ctx) {
        if matches!(self.goal, Goal::Alarm(_)) {
            self.alarm_finish(None, cx);
        }
        self.alarm_console = None;
        self.fight_timer = 0;
    }

    /// Leaves the alarm run: to attack `target` (back to the alarm after
    /// the fight timer), or the nearest threat, or back to the job.
    fn alarm_finish(&mut self, target: Option<u32>, cx: &mut Ctx) {
        let target = match target {
            Some(t) => {
                self.fight_timer = self.profile.alarm.fight_ticks;
                Some(t)
            }
            None => {
                // The nearest of the strongest threats.
                let mut best: Option<(u32, Strength, f32)> = None;
                for c in &cx.perception.contacts {
                    if c.priority < Priority::HostileThreat || c.strength <= Strength::Forgotten {
                        continue;
                    }
                    let d = c.location.distance(cx.feet);
                    match best {
                        Some((_, s, _)) if c.strength < s => break,
                        Some((_, _, bd)) if d >= bd => {}
                        _ => best = Some((c.id, c.strength, d)),
                    }
                }
                best.map(|b| b.0)
            }
        };
        match target {
            Some(id) => {
                self.exit(cx);
                self.enter_pursuit(id, cx);
            }
            None => self.return_to_job(true, true, cx),
        }
    }

    /// Its console use finished: the alarm is raised.
    pub fn console_used(&mut self, cx: &mut Ctx) {
        if matches!(self.goal, Goal::Alarm(_)) {
            eprintln!("ai: {}: alarm raised", self.name);
            self.alarm_stop(cx);
        }
    }

    pub(super) fn alarm_update(&mut self, cx: &mut Ctx) {
        if cx.using_console {
            self.halt();
            return;
        }
        let Some(c) = self.alarm_console.and_then(|c| cx.consoles.get(c)).cloned() else {
            self.alarm_finish(None, cx);
            return;
        };
        // Someone to deal with first? (Knocked down, some profiles hit back
        // at the nearest enemy in sight.)
        let a = self.profile.alarm;
        if cx.fallen && a.attack_if_knocked_down {
            let near = cx
                .perception
                .contacts
                .iter()
                .filter(|t| {
                    t.priority >= Priority::HostileThreat && t.strength >= Strength::Definite
                })
                .map(|t| (t.id, t.location.distance(cx.feet)))
                .filter(|&(_, d)| d <= a.ignore_distance)
                .min_by(|x, y| x.1.total_cmp(&y.1));
            if let Some((t, _)) = near {
                self.alarm_finish(Some(t), cx);
                return;
            }
        }
        let threat = cx
            .perception
            .contacts
            .iter()
            .filter(|t| t.priority >= Priority::HostileThreat && t.strength >= Strength::Definite)
            .find(|t| {
                let d = t.location.distance(cx.feet);
                d <= a.ignore_distance && (d <= a.chase_distance || t.damage >= a.damage_threshold)
            })
            .map(|t| t.id);
        if let Some(t) = threat {
            eprintln!("ai: {}: breaks off the alarm to fight", self.name);
            self.alarm_finish(Some(t), cx);
            return;
        }
        let at_point = self.arrived(cx) || self.distance_to_dest(cx) <= MARKER_REACH - ALARM_OFFSET;
        if !at_point && !self.path_failed() {
            if cx.fallen {
                self.press |= key::FORWARD;
            }
            return;
        }
        if cx.standing && !cx.fallen {
            if c.in_reach(cx.pelvis, cx.facing, true) {
                self.use_console = self.alarm_console;
                self.halt();
                return;
            }
            if !self.arrived(cx) && !self.path_failed() {
                return; // still turning to face it
            }
        } else {
            self.halt();
            let Goal::Alarm(run) = &mut self.goal else {
                return;
            };
            if run.stand_wait == 0 {
                run.stand_wait = ALARM_STAND_WAIT;
            }
            run.stand_wait -= 1;
            if run.stand_wait > 0 {
                return;
            }
        }
        if cx.fallen {
            self.press |= key::BACKWARD; // up, away from the console
            return;
        }
        if self.alarm_repaths >= ALARM_REPATHS {
            eprintln!("ai: {}: can't reach the alarm", self.name);
            self.alarm_stop(cx);
            return;
        }
        self.alarm_repaths += 1;
        let Goal::Alarm(run) = &self.goal else { return };
        let dest = run.dest;
        self.go_to(dest, MARKER_REACH - ALARM_OFFSET, true, Some(c.facing), cx);
    }
}
