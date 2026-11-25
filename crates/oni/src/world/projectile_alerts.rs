//! Projectiles that alert the AIs they pass
//! (`AI2iKnowledge_UpdateProjectileAlertness`): a shot whose class has an
//! alert radius tells each enemy AI whose pelvis its sphere sweeps over
//! where it was fired from, and by whom — as a strong gunshot.

use glam::Vec3;

use crate::ai::perception::{Percept, Relation, Stimulus, Strength};
use crate::particles::{self, Alerting, Handle};

use super::World;

/// Projectiles followed at once (`AI2cKnowledge_MaxDodgeProjectiles`; the
/// original's table is shared with dodging).
const MAX: usize = 64;

/// How often their positions are taken, in ticks
/// (`AI2cKnowledge_DodgeFrames`): between, each pass tests the same step.
const UPDATE_TICKS: u64 = 5;

/// The projectiles followed.
#[derive(Default)]
pub(super) struct ProjectileAlerts {
    list: Vec<Alerter>,
}

/// A projectile followed (`AI2tDodgeProjectile`): whose, how far it
/// alerts, where it was fired from, its last step (`prev → at`), and
/// whether it is gone (it gets one last pass for its final step).
struct Alerter {
    particle: Handle,
    owner: usize,
    radius: f32,
    fired_from: Vec3,
    prev: Vec3,
    at: Vec3,
    gone: bool,
}

/// Whether a sphere of `radius` stepping `prev → at` reaches `point`: it is
/// there already, or it gets there during the step (the quadratic's larger
/// root in (0, 1), as the original takes it).
fn sweeps_over(prev: Vec3, at: Vec3, radius: f32, point: Vec3) -> bool {
    let step = at - prev;
    let start = prev - point;
    let a = step.length_squared();
    let b = 2.0 * start.dot(step);
    let c = start.length_squared() - radius * radius;
    if c <= 0.0 {
        return true;
    }
    if a.abs() <= 1e-3 {
        return false;
    }
    let disc = b * b - 4.0 * a * c;
    if disc <= 0.0 {
        return false;
    }
    let t = (-b + disc.sqrt()) / (2.0 * a);
    t > 0.0 && t < 1.0
}

impl World {
    /// The projectiles out or gone since the last pass, the alerts they
    /// give, then (every few ticks) where they are now.
    pub(super) fn projectile_alerts(&mut self) {
        self.follow_new_projectiles();
        self.alert_by_projectiles();
        if (self.now as u64).is_multiple_of(UPDATE_TICKS) {
            self.move_projectiles();
        }
    }

    /// Follows the shots just fired (a character's), and notes where those
    /// gone ended.
    fn follow_new_projectiles(&mut self) {
        let classes = self.armory.particles.classes.clone();
        let list = &mut self.projectile_alerts.list;
        for ev in std::mem::take(&mut self.armory.particles.alerts) {
            match ev {
                Alerting::Out {
                    particle,
                    at,
                    owner,
                } => {
                    let Some(owner) = particles::owner::character(owner) else {
                        continue;
                    };
                    let Some(p) = self.armory.particles.get(particle) else {
                        continue;
                    };
                    if list.len() < MAX {
                        list.push(Alerter {
                            particle,
                            owner,
                            radius: classes.list[p.class].alert_radius,
                            fired_from: at,
                            prev: at,
                            at,
                            gone: false,
                        });
                    }
                }
                Alerting::Gone { particle, at } => {
                    if let Some(a) = list.iter_mut().find(|a| a.particle == particle) {
                        a.prev = a.at;
                        a.at = at;
                        a.gone = true;
                    }
                }
            }
        }
    }

    /// Each projectile alerts the AIs it sweeps over this step: alive, not
    /// passive or deaf, not its owner or the owner's friend.
    fn alert_by_projectiles(&mut self) {
        if self.projectile_alerts.list.is_empty() {
            return;
        }
        let now = self.now as u64;
        let pelvis: Vec<Vec3> = self
            .fighters
            .iter()
            .map(|f| f.sight_points().pelvis)
            .collect();
        for a in &self.projectile_alerts.list {
            let Some(owner_team) = self.fighters.get(a.owner).map(|f| f.team()) else {
                continue;
            };
            for (i, f) in self.fighters.iter_mut().enumerate() {
                if i == a.owner || f.player || f.passive || !f.alive() {
                    continue;
                }
                let team = f.team();
                let Some(p) = f.ai.perception.as_mut() else {
                    continue;
                };
                if p.deaf || team.regards(owner_team) == Relation::Friend {
                    continue;
                }
                if sweeps_over(a.prev, a.at, a.radius, pelvis[i]) {
                    p.perceive(
                        Percept {
                            who: Some(a.owner),
                            team: Some(owner_team),
                            stimulus: Stimulus::SoundGunshot,
                            strength: Strength::Strong,
                            location: a.fired_from,
                        },
                        0,
                        now,
                    );
                }
            }
        }
    }

    /// Drops the projectiles gone; takes the others' new step.
    fn move_projectiles(&mut self) {
        let sys = &self.armory.particles;
        self.projectile_alerts.list.retain_mut(|a| {
            if a.gone {
                return false;
            }
            let Some(p) = sys.get(a.particle) else {
                return false;
            };
            a.prev = a.at;
            a.at = sys.world_position(p);
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sphere_inside_or_passing_alerts() {
        let p = Vec3::ZERO;
        // Already within the radius.
        assert!(sweeps_over(
            Vec3::new(3.0, 0.0, 0.0),
            Vec3::new(9.0, 0.0, 0.0),
            5.0,
            p
        ));
        // Passing by within 5, out the far side during the step.
        assert!(sweeps_over(
            Vec3::new(-20.0, 2.0, 0.0),
            Vec3::new(10.0, 2.0, 0.0),
            5.0,
            p
        ));
        // Too far off the line.
        assert!(!sweeps_over(
            Vec3::new(-20.0, 8.0, 0.0),
            Vec3::new(20.0, 8.0, 0.0),
            5.0,
            p
        ));
        // Not there yet.
        assert!(!sweeps_over(
            Vec3::new(-40.0, 0.0, 0.0),
            Vec3::new(-20.0, 0.0, 0.0),
            5.0,
            p
        ));
        // Standing still outside.
        assert!(!sweeps_over(
            Vec3::new(9.0, 0.0, 0.0),
            Vec3::new(9.0, 0.0, 0.0),
            5.0,
            p
        ));
    }
}
