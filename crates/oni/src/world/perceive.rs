//! What each AI notices: deaths, noises, sight (`perceive`).

use std::collections::HashMap;
use std::rc::Rc;

use glam::Vec3;

use crate::ai::goals::Goal;
use crate::ai::perception::{forward, Alert, Notice, Stimulus, Strength};
use crate::ai::Brain;
use crate::nav::{plan, Navigation};
use crate::particles::effect;

use super::fighter::{part, SightPoints};
use super::{camera, Sound, World};

/// How far a sound travels from `from` to `to` through the rooms, past the
/// portals `gate` lets it through (`crate::nav::plan::sound_route`).
fn sound_length(
    nav: &Navigation,
    from: Vec3,
    to: Vec3,
    gate: &dyn Fn(usize, usize) -> Option<f32>,
) -> Option<f32> {
    plan::sound_route(nav, nav.room_at(from)?, from, nav.room_at(to)?, to, gate)
}

impl World {
    /// A noise someone made: who hears it is worked out at the next
    /// perception pass.
    pub fn sound(
        &mut self,
        stimulus: Stimulus,
        at: Vec3,
        volume: f32,
        maker: Option<usize>,
        other: Option<usize>,
    ) {
        self.sounds.push(Sound {
            stimulus,
            at,
            volume,
            maker,
            other,
        });
    }

    /// Perception: noises, sight, memory
    /// fading and alert easing for every perceiving character; then each
    /// acts on what it noticed.
    pub(super) fn perceive(&mut self) {
        let now = self.now as u64;
        let n = self.fighters.len();
        let alive: Vec<bool> = self
            .fighters
            .iter()
            .map(|f| f.alive() && !f.motion.dying)
            .collect();
        let teams: Vec<_> = self.fighters.iter().map(|f| f.team()).collect();
        let feet: Vec<Vec3> = self.fighters.iter().map(|f| f.feet()).collect();
        let points: Vec<SightPoints> = self.fighters.iter().map(|f| f.sight_points()).collect();
        let faithful = self.quirks.faithful;

        // Deaths.
        for (d, &living) in alive.iter().enumerate() {
            if !living {
                for f in &mut self.fighters {
                    if let Some(p) = f.ai.perception.as_mut() {
                        if p.about(d).is_some_and(|c| c.strength > Strength::Dead) {
                            p.died(d);
                        }
                    }
                }
            }
        }

        // Noises. (Through the rooms, doors that aren't open pass only what
        // their class lets through, muffled.)
        let portal_doors: HashMap<(usize, usize), usize> = match self.nav.clone() {
            Some(nav) => self
                .doors
                .portals(&nav)
                .iter()
                .enumerate()
                .flat_map(|(d, ps)| ps.iter().map(move |&rk| (rk, d)))
                .collect(),
            None => Default::default(),
        };
        let sounds = std::mem::take(&mut self.sounds);
        for s in &sounds {
            for i in 0..n {
                if !alive[i]
                    || self.fighters[i].passive
                    || self.fighters[i]
                        .ai
                        .perception
                        .as_ref()
                        .is_some_and(|p| p.deaf)
                {
                    continue;
                }
                let Some(p) = self.fighters[i].ai.perception.as_ref() else {
                    continue;
                };
                let combat = s.stimulus.combat_sound();
                let ignored = |w: Option<usize>| {
                    w.is_some_and(|w| {
                        !alive[w] || p.ignores(i, w, teams[w], self.fighters[w].player, combat)
                    })
                };
                let (ig1, ig2) = (ignored(s.maker), s.other.is_none() || ignored(s.other));
                if s.maker.is_some() && ig1 && ig2 {
                    continue;
                }
                let range = s.volume * p.tuning.hearing;
                if s.at.distance(feet[i]) > range {
                    continue;
                }
                let eye = points[i].head;
                let gate = |r: usize, k: usize| {
                    portal_doors
                        .get(&(r, k))
                        .map_or(Some(1.0), |&d| self.doors.list[d].sound_through(s.stimulus))
                };
                let heard = self.quads.sees(s.at, eye)
                    || self.nav.as_ref().is_some_and(|nav| {
                        sound_length(nav, s.at, feet[i], &gate).is_some_and(|d| d <= range)
                    });
                if !heard {
                    continue;
                }
                let p = self.fighters[i].ai.perception.as_mut().expect("perceiving");
                match s.maker {
                    Some(m) if !ig1 => {
                        let strength = if s.stimulus as u8 >= Stimulus::SoundMelee as u8
                            && s.at.distance(eye) <= 40.0
                        {
                            Strength::Definite
                        } else {
                            Strength::Strong
                        };
                        p.perceive(
                            Some(m),
                            Some(teams[m]),
                            s.stimulus,
                            strength,
                            feet[m],
                            0,
                            now,
                        );
                    }
                    None => p.perceive(None, None, s.stimulus, Strength::Strong, s.at, 0, now),
                    _ => {}
                }
                if let Some(o) = s.other.filter(|_| !ig2) {
                    let p = self.fighters[i].ai.perception.as_mut().expect("perceiving");
                    p.perceive(
                        Some(o),
                        Some(teams[o]),
                        s.stimulus,
                        Strength::Strong,
                        feet[o],
                        0,
                        now,
                    );
                }
            }
        }

        // In a boss battle, who the bosses are (the player always is).
        let bosses = self.boss_battle.then(|| {
            Rc::new(
                self.fighters
                    .iter()
                    .map(|f| f.boss || f.player)
                    .collect::<Vec<bool>>(),
            )
        });
        for f in &mut self.fighters {
            if let Some(p) = f.ai.perception.as_mut() {
                p.boss_battle = bosses.clone();
            }
        }
        // Sight (none of one invisible long enough).
        let seeable: Vec<bool> = (0..n).map(|j| self.can_be_seen(j)).collect();
        for i in 0..n {
            if !alive[i]
                || self.fighters[i].passive
                || self.fighters[i]
                    .ai
                    .perception
                    .as_ref()
                    .is_none_or(|p| p.blind)
            {
                continue;
            }
            let every = self.fighters[i]
                .ai
                .perception
                .as_ref()
                .map_or(59, |p| p.look_every(now));
            if (i as u64 * 13) % every != now % every {
                continue;
            }
            let eye = points[i].head;
            // Along its aim while it aims (`aimingVector`: the head's turn,
            // pitched — "up" is square to it), else its body's facing.
            let (look, up) = match self.fighters[i].aim.ai {
                Some((yaw, pitch)) => {
                    let dir = Vec3::new(
                        yaw.sin() * pitch.cos(),
                        pitch.sin(),
                        yaw.cos() * pitch.cos(),
                    );
                    let right = Vec3::new(-dir.z, 0.0, dir.x);
                    (dir, right.cross(dir).normalize_or(Vec3::Y))
                }
                None => (forward(self.fighters[i].facing.facing), Vec3::Y),
            };
            for j in 0..n {
                if j == i || !alive[j] || !seeable[j] {
                    continue;
                }
                let p = self.fighters[i].ai.perception.as_ref().expect("perceiving");
                if p.ignores(i, j, teams[j], self.fighters[j].player, false) {
                    continue;
                }
                let known = p.about(j).is_some_and(|c| c.strength == Strength::Definite);
                let aim = feet[j] + Vec3::Y * self.fighters[j].pelvis_height();
                let Some(stimulus) = p.tuning.sees(aim - eye, look, up, known, faithful) else {
                    continue;
                };
                let seen = points[j]
                    .all()
                    .into_iter()
                    .find(|&pt| self.quads.sees(eye, pt));
                let Some(at) = seen else { continue };
                let strength = if stimulus == Stimulus::SightDefinite {
                    Strength::Definite
                } else {
                    Strength::Weak
                };
                let p = self.fighters[i].ai.perception.as_mut().expect("perceiving");
                p.perceive(Some(j), Some(teams[j]), stimulus, strength, at, 0, now);
            }
        }

        // Memory fades (every 60 ticks); the alert eases when not fighting
        // (an agent: only while idle or patrolling).
        for f in &mut self.fighters {
            let calm = match &f.ai.brain {
                Some(Brain::Agent(a)) => a.calming(),
                b => b.as_ref().and_then(|b| b.melee()).is_none(),
            };
            if let Some(p) = f.ai.perception.as_mut() {
                if now.is_multiple_of(60) {
                    p.decay(now, &|w| seeable.get(w).copied().unwrap_or(true));
                }
                if calm {
                    p.calm();
                }
            }
        }

        // Acting on it.
        for i in 0..n {
            let notices = match self.fighters[i].ai.perception.as_mut() {
                Some(p) => std::mem::take(&mut p.notices),
                None => continue,
            };
            if matches!(self.fighters[i].ai.brain, Some(Brain::Agent(_))) {
                // Goals act on it.
                for notice in notices {
                    if let Notice::Startle(at) = notice {
                        let fighting = matches!(&self.fighters[i].ai.brain,
                            Some(Brain::Agent(a)) if matches!(a.goal, Goal::Combat(_)));
                        if !fighting {
                            self.fighters[i].startle(at);
                        }
                        continue;
                    }
                    self.with_agent(i, |a, cx| a.notice(notice, cx));
                }
                continue;
            }
            for notice in notices {
                match notice {
                    Notice::Combat(who) => {
                        // (A fighter without goals keeps its fight.)
                        let fighting = self.fighters[i]
                            .ai
                            .brain
                            .as_ref()
                            .and_then(|b| b.melee())
                            .is_some();
                        if !fighting && !self.fighters[i].passive && alive[who] {
                            eprintln!("perception: fighter {i} engages {who}");
                            self.fight(i, who);
                        }
                    }
                    Notice::Startle(at) => self.fighters[i].startle(at),
                    Notice::Glance(at, ticks) => {
                        self.fighters[i].ai.glance = Some((at, now + u64::from(ticks)))
                    }
                    // Without goals, a threat it would pursue it glances at.
                    Notice::Pursue(id) => {
                        let p = self.fighters[i].ai.perception.as_ref().expect("perceiving");
                        if let Some(c) = p.contact(id) {
                            if p.alert < Alert::Combat {
                                let (at, ticks) = (c.location, c.stimulus.glance());
                                self.fighters[i].ai.glance = Some((at, now + u64::from(ticks)));
                            }
                        }
                    }
                    Notice::Knowledge { .. } => {}
                }
            }
        }
    }

    pub(super) fn fighter_sounds(&mut self) {
        // The sounds of the moves played this tick.
        for i in 0..self.fighters.len() {
            if let Some((clip, frame)) = self.fighters[i].events.played.take() {
                self.anim_sound(i, clip, frame, true);
            }
        }
        // Footsteps, landings, falls this tick: their impact effects.
        for i in 0..self.fighters.len() {
            if let Some((kind, at)) = self.fighters[i].events.step.take() {
                let f = &self.fighters[i];
                let impact = f
                    .class
                    .sounds
                    .anim
                    .get(kind)
                    .and_then(|n| self.impacts.as_ref()?.impact(n));
                let material = f.last_floor.and_then(|q| self.quad_material(q));
                if let (Some(impact), Some(material)) = (impact, material) {
                    let modifier = f.class.sounds.modifier;
                    let data = effect::Data::new(self.armory.particles.tick, at);
                    self.impact_effect(impact, material, modifier, data, 1.0, Some(i), None);
                }
            }
        }
        // Noises made this tick.
        for i in 0..self.fighters.len() {
            if let Some((stimulus, volume)) = self.fighters[i].events.noise.take() {
                let at = self.fighters[i].feet();
                self.sound(stimulus, at, volume, Some(i), None);
            }
        }
    }

    pub(super) fn listen(&mut self) {
        // What the player hears (`ONrGameState_UpdateSoundManager`): with the
        // camera following, from their ear (feet across, head high), turned
        // with their facing; else (a script's camera) from the camera.
        let following = matches!(self.camera.mode, camera::Mode::Follow { .. });
        match self.player() {
            Some(p) if following => {
                let feet = p.feet();
                let head = p
                    .bones()
                    .get(part::HEAD)
                    .map_or(feet.y + p.pelvis_height() * 2.0, |m| m.w_axis.y);
                let f = p.facing.facing;
                self.audio.listen(
                    Vec3::new(feet.x, head, feet.z),
                    Vec3::new(f.sin(), 0.0, f.cos()),
                );
            }
            _ if !following => self
                .audio
                .listen(self.camera.view.location, self.camera.view.view),
            _ => {}
        }
    }

    /// An AI looking at a character looks where it is now (the movement
    /// layer re-aims `AI2cAimingMode_LookAtCharacter` every tick, goals or
    /// not).
    pub(super) fn track_looks(&mut self) {
        for i in 0..self.fighters.len() {
            let Some(who) = (match &self.fighters[i].ai.brain {
                Some(Brain::Agent(a)) => a.looking_at_char(),
                _ => None,
            }) else {
                continue;
            };
            let Some(at) = self
                .fighters
                .get(who)
                .filter(|f| !f.gone)
                .map(|f| f.feet() + Vec3::Y * f.pelvis_height())
            else {
                continue;
            };
            if let Some(Brain::Agent(a)) = self.fighters[i].ai.brain.as_mut() {
                a.look_at_char(who, at);
            }
        }
    }
}
