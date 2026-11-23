//! Laser triggers (data
//! `levels/NN/lasers.json`): emitters sliding along their class's track,
//! blinking on and off, whose beams — when the trigger is active, on and
//! shown — trip on the player and fire the trigger's event list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glam::{Mat4, Vec3};
use oni_schema::files::LasersFile;

use crate::{geom, json};

use super::chrphys::Env;
use super::consoles::Event;
use super::{chrphys, World, PLAYER};

/// The level's laser triggers, and their beams out this tick.
#[derive(Default)]
pub struct Lasers {
    pub list: Vec<Laser>,
    pub beams: Vec<Beam>,
}

/// A laser beam drawn this tick.
#[derive(Clone, Copy, Debug)]
pub struct Beam {
    pub from: Vec3,
    pub to: Vec3,
    pub color: [f32; 3],
}

/// How far a beam reaches.
pub const BEAM_LENGTH: f32 = 500.0;
/// A drawn beam stops this short of what it hits.
const BEAM_SHORT: f32 = 2.0;
/// Every laser (`-1` in a script).
pub const ALL: i64 = -1;

#[derive(Clone, Debug)]
pub struct Emitter {
    /// Where along the track (frames; the whole part is used).
    pub frame: f32,
    /// +1 or -1.
    pub step: f32,
}

#[derive(Clone, Debug)]
pub struct Laser {
    pub id: u16,
    /// Its class (its sounds).
    pub class: String,
    pub position: Vec3,
    pub axes: [Vec3; 3],
    pub color: [f32; 3],
    start_offset: f32,
    /// Track frames per tick (authored), and as a script has scaled it.
    speed: f32,
    pub current_speed: f32,
    time_on: u32,
    time_off: u32,
    change_time: u32,
    pub laser_on: bool,
    pub active: bool,
    pub hidden: bool,
    pub triggered: bool,
    initial_active: bool,
    reverse: bool,
    ping_pong: bool,
    pub emitters: Vec<Emitter>,
    pub events: Vec<Event>,
    /// Per track frame: the beam's origin and direction (own space).
    track: Rc<Vec<[f32; 6]>>,
    /// Per track frame: how far the beam reaches before the level.
    reach: Vec<Option<f32>>,
    /// Its emitters' eye (`OBJiTrigger_Draw`): the model, and per track
    /// frame the emitter's matrix in the trigger's space.
    eye: Option<Rc<(PathBuf, Vec<Mat4>)>>,
}

impl Laser {
    fn frames(&self) -> f32 {
        self.track.len().max(1) as f32
    }

    /// Back as the level starts it: emitters spread along the track from
    /// the start offset, laser on, untriggered, active if authored so.
    pub fn reset(&mut self) {
        self.laser_on = true;
        self.change_time = if self.time_on > 0 || self.time_off > 0 {
            self.time_on
        } else {
            0
        };
        let n = self.frames();
        let space = n / self.emitters.len().max(1) as f32;
        for (i, e) in self.emitters.iter_mut().enumerate() {
            e.frame = if self.start_offset == 1.0 {
                n - 1.0
            } else {
                (space * i as f32 + self.start_offset * (n - 1.0)).rem_euclid((n - 1.0).max(1.0))
            };
            e.step = if self.reverse { -1.0 } else { 1.0 };
        }
        self.triggered = false;
        if self.initial_active {
            self.activate();
        } else {
            self.active = false;
        }
        // (The original then updates once and moves the emitters again.)
        self.tick();
        if self.active {
            self.advance();
        }
    }

    pub fn activate(&mut self) {
        self.active = true;
        self.laser_on = true;
        self.change_time = if self.time_on > 0 || self.time_off > 0 {
            self.time_on
        } else {
            0
        };
    }

    fn advance(&mut self) {
        let n = self.frames();
        for e in &mut self.emitters {
            e.frame += e.step * self.current_speed;
            if e.frame >= n {
                if self.ping_pong {
                    e.frame = n - 1.0;
                    e.step = -1.0;
                } else {
                    e.frame = 0.0;
                }
            }
            if e.frame < 0.0 {
                if self.ping_pong {
                    e.frame = 0.0;
                    e.step = 1.0;
                } else {
                    e.frame = n - 1.0;
                }
            }
        }
    }

    /// One tick: the emitters move (while active) and the laser blinks.
    pub fn tick(&mut self) {
        if self.active {
            self.advance();
        }
        if self.change_time > 0 {
            self.change_time -= 1;
        } else if self.laser_on && self.time_off > 0 {
            self.laser_on = false;
            self.change_time = self.time_off;
        } else if !self.laser_on && self.time_on > 0 {
            self.laser_on = true;
            self.change_time = self.time_on;
        }
    }

    /// Whether its beams are out (active, on, shown).
    pub fn beaming(&self) -> bool {
        self.active && self.laser_on && !self.hidden
    }

    /// Its emitters' eyes to draw (unless hidden): the model and, for each
    /// emitter, its matrix in the world — the trigger's placement times its
    /// frame's (`OBJiTrigger_Draw`).
    pub fn eye_draws(&self) -> Vec<(PathBuf, Mat4)> {
        let Some(eye) = self.eye.as_ref().filter(|_| !self.hidden) else {
            return Vec::new();
        };
        let place = Mat4::from_cols(
            self.axes[0].extend(0.0),
            self.axes[1].extend(0.0),
            self.axes[2].extend(0.0),
            self.position.extend(1.0),
        );
        self.emitters
            .iter()
            .filter_map(|e| {
                let f = (e.frame.max(0.0) as usize).min(eye.1.len().checked_sub(1)?);
                Some((eye.0.clone(), place * eye.1[f]))
            })
            .collect()
    }

    /// Emitter `i`'s beam in the world: origin, direction, and its track
    /// frame (whose reach is cached).
    pub fn beam(&self, i: usize) -> (Vec3, Vec3, usize) {
        let f = (self.emitters[i].frame.max(0.0) as usize).min(self.track.len().saturating_sub(1));
        let t = self
            .track
            .get(f)
            .copied()
            .unwrap_or([0.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let to_world =
            |v: [f32; 3]| self.axes[0] * v[0] + self.axes[1] * v[1] + self.axes[2] * v[2];
        (
            self.position + to_world([t[0], t[1], t[2]]),
            to_world([t[3], t[4], t[5]]).normalize_or_zero(),
            f,
        )
    }

    /// The level's reach at track frame `f`, worked out once.
    pub fn reach(&mut self, f: usize, cast: impl FnOnce() -> f32) -> f32 {
        if self.reach.len() <= f {
            self.reach.resize(f + 1, None);
        }
        *self.reach[f].get_or_insert_with(cast)
    }
}

/// The drawn part of a beam that reaches `len`.
pub fn drawn(len: f32) -> f32 {
    (len - BEAM_SHORT).max(0.0)
}

/// Where a ray from `from` along unit `dir` first enters a sphere, within
/// `max` (a start inside counts as 0).
pub fn ray_sphere(from: Vec3, dir: Vec3, max: f32, centre: Vec3, radius: f32) -> Option<f32> {
    match geom::ray_sphere(from, dir, centre, radius)? {
        geom::Entry::Inside => Some(0.0),
        geom::Entry::At(t) => (t <= max).then_some(t),
    }
}

pub fn load(level_dir: &Path) -> Vec<Laser> {
    let doc: LasersFile = json::read_file(level_dir.join("lasers.json"));
    let common = level_dir.join("../../common");
    type Eye = Rc<(PathBuf, Vec<Mat4>)>;
    let eyes: HashMap<&str, Eye> = doc
        .eyes
        .iter()
        .map(|(name, e)| {
            let frames = e.frames.iter().map(|m| geom::mat4_4x3(m)).collect();
            (name.as_str(), Rc::new((common.join(&e.model), frames)))
        })
        .collect();
    let tracks: HashMap<&str, Rc<Vec<[f32; 6]>>> = doc
        .classes
        .iter()
        .map(|(name, t)| (name.as_str(), Rc::new(t.clone())))
        .collect();
    doc.lasers
        .iter()
        .map(|l| {
            let has = |f: &str| l.flags.iter().any(|x| x == f);
            let mut laser = Laser {
                id: l.id,
                position: Vec3::from(l.position),
                axes: l.axes.map(Vec3::from),
                color: l.color,
                start_offset: l.start_offset,
                speed: l.speed,
                current_speed: l.speed,
                time_on: u32::from(l.time_on),
                time_off: u32::from(l.time_off),
                change_time: 0,
                laser_on: true,
                active: false,
                hidden: false,
                triggered: false,
                initial_active: has("initialActive"),
                reverse: has("reverseAnim"),
                ping_pong: has("pingPong"),
                emitters: vec![
                    Emitter {
                        frame: 0.0,
                        step: 1.0
                    };
                    usize::from(l.emitters.clamp(1, 32))
                ],
                events: l.events.iter().map(Into::into).collect(),
                track: tracks.get(l.class.as_str()).cloned().unwrap_or_default(),
                reach: Vec::new(),
                eye: eyes.get(l.class.as_str()).cloned(),
                class: l.class.clone(),
            };
            laser.reset();
            laser
        })
        .collect()
}

impl Laser {
    /// Scales its speed (`trig_speed`).
    pub fn set_speed(&mut self, factor: f32) {
        self.current_speed = self.speed * factor;
    }
}

impl World {
    /// One tick of every laser trigger: its
    /// emitters move and it blinks; each beam out reaches the level (worked
    /// out once per track frame) and trips if it meets the player's body
    /// first — firing the event list once, until a beam misses again.
    pub(super) fn lasers_tick(&mut self) {
        self.lasers.beams.clear();
        for k in 0..self.lasers.list.len() {
            self.lasers.list[k].tick();
            self.laser_sounds(k, false);
            if !self.lasers.list[k].beaming() {
                continue;
            }
            for e in 0..self.lasers.list[k].emitters.len() {
                let (from, dir, frame) = self.lasers.list[k].beam(e);
                let env = Env::new(&self.quads, &self.doors.boxes);
                let reach = self.lasers.list[k].reach(frame, || {
                    let len = BEAM_LENGTH;
                    chrphys::level_ray(&env, from, dir * len).map_or(len, |h| h.fraction * len)
                });
                let hit = self.fighters.get(PLAYER).filter(|p| !p.gone).and_then(|p| {
                    p.body_spheres()
                        .iter()
                        .filter_map(|&(_, c, r)| ray_sphere(from, dir, reach, c, r))
                        .min_by(f32::total_cmp)
                });
                let len = hit.unwrap_or(reach);
                let l = &mut self.lasers.list[k];
                self.lasers.beams.push(Beam {
                    from,
                    to: from + dir * drawn(len),
                    color: l.color,
                });
                if hit.is_some() {
                    if !l.triggered {
                        l.triggered = true;
                        eprintln!("laser {}: tripped", l.id);
                        let events = l.events.clone();
                        self.laser_sounds(k, true);
                        self.run_events(&events, Some(0));
                    }
                } else {
                    // (Any beam missing re-arms it — with several emitters,
                    // even while another beam is on the player.)
                    l.triggered = false;
                }
            }
        }
    }

    /// Script / event orders to laser trigger `id` (`-1`: every one, except
    /// for activate / deactivate, as in the original): "activate",
    /// "deactivate", "reset", "hide", "show", "speed" (by `factor`).
    pub fn laser_set(&mut self, id: i64, what: &str, factor: f32) {
        let every = id == ALL && !matches!(what, "activate" | "deactivate");
        for l in self
            .lasers
            .list
            .iter_mut()
            .filter(|l| every || i64::from(l.id) == id)
        {
            match what {
                "activate" => l.activate(),
                "deactivate" => l.active = false,
                "reset" => l.reset(),
                "hide" => l.hidden = true,
                "show" => l.hidden = false,
                "speed" => l.set_speed(factor),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laser(ping_pong: bool) -> Laser {
        let track: Vec<[f32; 6]> = (0..101)
            .map(|f| [0.0, 0.0, f as f32 * 0.3, -1.0, 0.0, 0.0])
            .collect();
        let mut l = Laser {
            class: String::new(),
            id: 1,
            position: Vec3::ZERO,
            axes: [Vec3::X, Vec3::Y, Vec3::Z],
            color: [1.0, 0.0, 0.0],
            start_offset: 0.0,
            speed: 0.5,
            current_speed: 0.5,
            time_on: 0,
            time_off: 0,
            change_time: 0,
            laser_on: true,
            active: false,
            hidden: false,
            triggered: false,
            initial_active: false,
            reverse: false,
            ping_pong,
            emitters: vec![Emitter {
                frame: 0.0,
                step: 1.0,
            }],
            events: Vec::new(),
            track: Rc::new(track),
            reach: Vec::new(),
            eye: None,
        };
        l.reset();
        l
    }

    #[test]
    fn emitters_sweep_only_while_active_and_ping_pong() {
        let mut l = laser(true);
        assert!(!l.active);
        l.tick();
        assert_eq!(l.emitters[0].frame, 0.0, "inactive: still");
        l.activate();
        for _ in 0..200 {
            l.tick();
        }
        assert!(
            l.emitters[0].frame > 99.0,
            "half a frame a tick: across in 200 ticks"
        );
        l.tick();
        l.tick();
        assert_eq!(l.emitters[0].step, -1.0, "and back");
        let mut w = laser(false);
        w.activate();
        for _ in 0..203 {
            w.tick();
        }
        assert!(w.emitters[0].frame < 2.0, "without ping-pong it wraps");
    }

    #[test]
    fn blinks_on_and_off() {
        let mut l = laser(true);
        l.time_on = 3;
        l.time_off = 2;
        l.activate();
        let seq: Vec<bool> = (0..12)
            .map(|_| {
                l.tick();
                l.laser_on
            })
            .collect();
        assert_eq!(
            seq,
            [true, true, true, false, false, false, true, true, true, true, false, false]
        );
    }

    #[test]
    fn rays_hit_spheres_in_front_only() {
        assert_eq!(
            ray_sphere(Vec3::ZERO, Vec3::X, 100.0, Vec3::new(10.0, 0.0, 0.0), 2.0),
            Some(8.0)
        );
        assert_eq!(
            ray_sphere(Vec3::ZERO, Vec3::X, 5.0, Vec3::new(10.0, 0.0, 0.0), 2.0),
            None
        );
        assert_eq!(
            ray_sphere(Vec3::ZERO, Vec3::X, 100.0, Vec3::new(-10.0, 0.0, 0.0), 2.0),
            None
        );
        assert_eq!(
            ray_sphere(Vec3::ZERO, Vec3::X, 100.0, Vec3::new(10.0, 3.0, 0.0), 2.0),
            None
        );
    }
}
