//! Looking around: the scan a patrol, guard or pursuit sweeps its gaze with,
//! and the goals' random numbers.

use std::f32::consts::{PI, TAU};

use crate::ai::ranged::Random;
use crate::ai::relative;

/// Look-around: a new direction differs from the last by at least this, and
/// needs this much clear view (tries).
const LOOK_MIN_DELTA: f32 = 40.0 * PI / 180.0;
const LOOK_TRIES: u32 = 6;

#[derive(Clone, Debug)]
pub(crate) struct Rng(pub(super) u32);

impl Rng {
    pub(crate) fn next(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    /// `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }
    /// `min ..= min + extra`.
    pub(super) fn range(&mut self, Times { min, extra }: Times) -> u32 {
        min + if extra > 0 {
            self.next() % (extra + 1)
        } else {
            0
        }
    }
}

/// How long a look lasts (ticks): at least `min`, plus up to `extra` more
/// at random.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Times {
    pub(crate) min: u32,
    pub(crate) extra: u32,
}

impl Times {
    pub(crate) const fn new(min: u32, extra: u32) -> Times {
        Times { min, extra }
    }
}

/// Looking around: a main direction re-picked on one timer, offset by a
/// random angle re-picked on another.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    initial: Option<f32>,
    pub(super) has_dir: bool,
    pub(super) dir: f32,
    pub(super) stay_facing: bool,
    pub(super) stay_dir: Option<f32>,
    pub(super) stay_range: f32,
    pub(super) dir_timer: u32,
    pub(super) dir_times: Times,
    pub(super) angle_timer: u32,
    pub(super) angle_times: Times,
    pub(super) angle_range: f32,
    pub(super) offset: f32,
    /// Where it looks (yaw).
    pub look: f32,
}

impl Scan {
    pub(super) fn reset(initial: Option<f32>) -> Scan {
        Scan {
            initial,
            ..Scan::default()
        }
    }

    fn new_direction(
        &mut self,
        facing: f32,
        around: Option<(f32, f32)>,
        rng: &mut Rng,
        clear: &dyn Fn(f32) -> bool,
    ) {
        let avoid = self.has_dir.then_some(self.dir);
        let mut first = !self.has_dir;
        let mut tries = 0;
        loop {
            let t = if first {
                first = false;
                self.initial.unwrap_or(facing)
            } else {
                match around {
                    None => rng.unit() * TAU,
                    Some((f, range)) => f + (rng.unit() * 2.0 - 1.0) * range,
                }
            };
            if tries < LOOK_TRIES && avoid.is_some_and(|a| relative(t - a).abs() < LOOK_MIN_DELTA) {
                tries += 1;
                continue;
            }
            if tries >= LOOK_TRIES || clear(t) {
                self.has_dir = true;
                self.dir = t.rem_euclid(TAU);
                return;
            }
            tries += 1;
        }
    }

    /// One tick: re-picks the direction / offset when their timers run out.
    pub(super) fn update(
        &mut self,
        facing: f32,
        rng: &mut Rng,
        clear: &dyn Fn(f32) -> bool,
    ) -> f32 {
        let mut changed = false;
        if !self.has_dir || self.dir_timer == 0 {
            let around = self
                .stay_facing
                .then(|| (self.stay_dir.unwrap_or(facing), self.stay_range));
            self.new_direction(facing, around, rng, clear);
            changed = true;
            self.dir_timer = rng.range(self.dir_times);
            self.angle_timer = rng.range(self.angle_times);
        } else {
            self.dir_timer -= 1;
        }
        if self.angle_range > 0.0 {
            if self.angle_timer == 0 {
                self.offset = self.angle_range * (2.0 * rng.unit() - 1.0);
                self.angle_timer = rng.range(self.angle_times);
                changed = true;
            } else {
                self.angle_timer -= 1;
            }
        }
        if changed {
            self.look = if self.angle_range == 0.0 {
                self.dir
            } else {
                self.dir + self.offset
            };
        }
        self.look
    }
}

impl Random for Rng {
    fn unit(&mut self) -> f32 {
        Rng::unit(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::goals::patrol::{GUARD_ANGLE, GUARD_ANGLE_RANGE, GUARD_DIR};

    #[test]
    fn a_guard_scan_stays_within_its_range() {
        let mut rng = Rng(12345);
        let mut s = Scan::reset(Some(1.0));
        s.stay_facing = true;
        s.stay_dir = Some(1.0);
        s.stay_range = 0.5;
        s.dir_times = GUARD_DIR;
        s.angle_times = GUARD_ANGLE;
        s.angle_range = GUARD_ANGLE_RANGE;
        let clear = |_: f32| true;
        let first = s.update(0.0, &mut rng, &clear);
        assert!(
            relative(first - 1.0).abs() <= GUARD_ANGLE_RANGE + 1e-4,
            "starts looking where it faces"
        );
        for _ in 0..5000 {
            let l = s.update(0.0, &mut rng, &clear);
            assert!(
                relative(l - 1.0).abs() <= 0.5 + GUARD_ANGLE_RANGE + 1e-3,
                "{l}"
            );
        }
    }

    #[test]
    fn a_new_look_direction_avoids_the_last() {
        let mut rng = Rng(7);
        let mut s = Scan::reset(None);
        let clear = |_: f32| true;
        s.new_direction(0.0, None, &mut rng, &clear);
        assert_eq!(s.dir, 0.0, "the first look is along the facing");
        for _ in 0..50 {
            let last = s.dir;
            s.new_direction(0.0, None, &mut rng, &clear);
            assert!(relative(s.dir - last).abs() >= LOOK_MIN_DELTA - 1e-4);
        }
    }
}
