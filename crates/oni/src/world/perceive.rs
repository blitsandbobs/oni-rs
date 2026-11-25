//! What each AI notices: deaths, noises, sight (`perceive`).

use std::collections::HashMap;
use std::rc::Rc;

use glam::Vec3;

use crate::ai::goals::Goal;
use crate::ai::perception::{forward, Alert, Notice, Percept, Stimulus, Strength, Team};
use crate::ai::Brain;
use crate::nav::{plan, Navigation};
use crate::particles::effect;
use crate::world::fighter::GlanceAt;

use super::fighter::{part, Fighter, SightPoints};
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

/// Everyone as the perception pass sees them at its start.
struct Glimpse {
    now: u64,
    faithful: bool,
    alive: Vec<bool>,
    teams: Vec<Team>,
    feet: Vec<Vec3>,
    points: Vec<SightPoints>,
    /// Who can be seen (not one invisible long enough).
    seeable: Vec<bool>,
    /// The door in each portal (room, portal) that has one.
    portal_doors: HashMap<(usize, usize), usize>,
}

impl Glimpse {
    fn of(w: &mut World) -> Glimpse {
        let portal_doors = match w.nav.clone() {
            Some(nav) => w
                .doors
                .portals(&nav)
                .iter()
                .enumerate()
                .flat_map(|(d, ps)| ps.iter().map(move |&rk| (rk, d)))
                .collect(),
            None => HashMap::new(),
        };
        let fs = &w.fighters;
        Glimpse {
            now: w.now as u64,
            faithful: w.quirks.faithful,
            alive: fs.iter().map(|f| f.alive() && !f.motion.dying).collect(),
            teams: fs.iter().map(|f| f.team()).collect(),
            feet: fs.iter().map(|f| f.feet()).collect(),
            points: fs.iter().map(|f| f.sight_points()).collect(),
            seeable: (0..fs.len()).map(|j| w.can_be_seen(j)).collect(),
            portal_doors,
        }
    }
}

/// Whom a heard noise tells of: its maker, and whom it concerns — each
/// only if not ignored.
struct Heard {
    maker: Option<usize>,
    other: Option<usize>,
}

/// Where fighter `f` looks: along its aim while it aims (`aimingVector`:
/// the head's turn, pitched — "up" is square to it), else its body's
/// facing. (Look direction, up.)
fn view_axes(f: &Fighter) -> (Vec3, Vec3) {
    match f.aim.ai {
        Some((yaw, pitch)) => {
            let dir = Vec3::new(
                yaw.sin() * pitch.cos(),
                pitch.sin(),
                yaw.cos() * pitch.cos(),
            );
            let right = Vec3::new(-dir.z, 0.0, dir.x);
            (dir, right.cross(dir).normalize_or(Vec3::Y))
        }
        None => (forward(f.facing.facing), Vec3::Y),
    }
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
        self.ai.sounds.push(Sound {
            stimulus,
            at,
            volume,
            maker,
            other,
        });
    }

    /// Perception: shots passing by, deaths, noises, sight, memory fading and alert easing
    /// for every perceiving character; then each acts on what it noticed.
    pub(super) fn perceive(&mut self) {
        self.projectile_alerts();
        let g = Glimpse::of(self);
        self.note_deaths(&g);
        for s in std::mem::take(&mut self.ai.sounds) {
            for i in 0..self.fighters.len() {
                self.hear(i, &s, &g);
            }
        }
        self.share_boss_battle();
        for i in 0..self.fighters.len() {
            self.look(i, &g);
        }
        self.fade_memories(&g);
        for i in 0..self.fighters.len() {
            self.act_on_notices(i, &g);
        }
    }

    /// Whoever knew of a fighter now dead learns that it died.
    fn note_deaths(&mut self, g: &Glimpse) {
        for (d, &living) in g.alive.iter().enumerate() {
            if living {
                continue;
            }
            for f in &mut self.fighters {
                if let Some(p) = f.ai.perception.as_mut() {
                    if p.about(d).is_some_and(|c| c.strength > Strength::Dead) {
                        p.died(d);
                    }
                }
            }
        }
    }

    /// Fighter `i` hears noise `s`, if it carries that far to it.
    fn hear(&mut self, i: usize, s: &Sound, g: &Glimpse) {
        let Some(heard) = self.hears(i, s, g) else {
            return;
        };
        let (now, eye) = (g.now, g.points[i].head);
        let p = self.fighters[i].ai.perception.as_mut().expect("perceiving");
        if let Some(m) = heard.maker {
            let close_fight =
                s.stimulus as u8 >= Stimulus::SoundMelee as u8 && s.at.distance(eye) <= 40.0;
            let strength = if close_fight {
                Strength::Definite
            } else {
                Strength::Strong
            };
            p.perceive(
                Percept {
                    who: Some(m),
                    team: Some(g.teams[m]),
                    stimulus: s.stimulus,
                    strength,
                    location: g.feet[m],
                },
                0,
                now,
            );
        } else if s.maker.is_none() {
            p.perceive(
                Percept {
                    who: None,
                    team: None,
                    stimulus: s.stimulus,
                    strength: Strength::Strong,
                    location: s.at,
                },
                0,
                now,
            );
        }
        if let Some(o) = heard.other {
            p.perceive(
                Percept {
                    who: Some(o),
                    team: Some(g.teams[o]),
                    stimulus: s.stimulus,
                    strength: Strength::Strong,
                    location: g.feet[o],
                },
                0,
                now,
            );
        }
    }

    /// Whether fighter `i` hears noise `s` — and of whom (one it ignores it
    /// doesn't hear of). Through the rooms, doors that aren't open pass
    /// only what their class lets through, muffled.
    fn hears(&self, i: usize, s: &Sound, g: &Glimpse) -> Option<Heard> {
        let f = &self.fighters[i];
        let p = f.ai.perception.as_ref()?;
        if !g.alive[i] || f.passive || p.deaf {
            return None;
        }
        let combat = s.stimulus.combat_sound();
        let ignored =
            |w: usize| !g.alive[w] || p.ignores(i, w, g.teams[w], self.fighters[w].player, combat);
        let heard = Heard {
            maker: s.maker.filter(|&w| !ignored(w)),
            other: s.other.filter(|&w| !ignored(w)),
        };
        if s.maker.is_some() && heard.maker.is_none() && heard.other.is_none() {
            return None;
        }
        let range = s.volume * p.tuning.hearing;
        if s.at.distance(g.feet[i]) > range {
            return None;
        }
        let gate = |r: usize, k: usize| {
            g.portal_doors
                .get(&(r, k))
                .map_or(Some(1.0), |&d| self.doors.list[d].sound_through(s.stimulus))
        };
        let through_rooms = || {
            self.nav.as_ref().is_some_and(|nav| {
                sound_length(nav, s.at, g.feet[i], &gate).is_some_and(|d| d <= range)
            })
        };
        (self.quads.sees(s.at, g.points[i].head) || through_rooms()).then_some(heard)
    }

    /// In a boss battle, every perception knows who the bosses are (the
    /// player always is).
    fn share_boss_battle(&mut self) {
        let bosses = self.ai.boss_battle.then(|| {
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
    }

    /// Fighter `i` looks round, on its turn: whom it sees (none of one
    /// invisible long enough).
    fn look(&mut self, i: usize, g: &Glimpse) {
        let f = &self.fighters[i];
        let Some(p) = f.ai.perception.as_ref() else {
            return;
        };
        if !g.alive[i] || f.passive || p.blind {
            return;
        }
        let every = p.look_every(g.now);
        if (i as u64 * 13) % every != g.now % every {
            return;
        }
        let eye = g.points[i].head;
        let (look, up) = view_axes(f);
        for j in 0..self.fighters.len() {
            if j == i || !g.alive[j] || !g.seeable[j] {
                continue;
            }
            let p = self.fighters[i].ai.perception.as_ref().expect("perceiving");
            if p.ignores(i, j, g.teams[j], self.fighters[j].player, false) {
                continue;
            }
            let known = p.about(j).is_some_and(|c| c.strength == Strength::Definite);
            let aim = g.feet[j] + Vec3::Y * self.fighters[j].pelvis_height();
            let Some(stimulus) = p.tuning.sees(aim - eye, look, up, known, g.faithful) else {
                continue;
            };
            let seen = g.points[j]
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
            p.perceive(
                Percept {
                    who: Some(j),
                    team: Some(g.teams[j]),
                    stimulus,
                    strength,
                    location: at,
                },
                0,
                g.now,
            );
        }
    }

    /// Memory fades (every 60 ticks); the alert eases when not fighting
    /// (an agent: only while idle or patrolling).
    fn fade_memories(&mut self, g: &Glimpse) {
        for f in &mut self.fighters {
            let calm = match &f.ai.brain {
                Some(Brain::Agent(a)) => a.calming(),
                b => b.as_ref().and_then(|b| b.melee()).is_none(),
            };
            if let Some(p) = f.ai.perception.as_mut() {
                if g.now.is_multiple_of(60) {
                    p.decay(g.now, &|w| g.seeable.get(w).copied().unwrap_or(true));
                }
                if calm {
                    p.calm();
                }
            }
        }
    }

    /// Fighter `i` acts on what it noticed: an agent's goals do; one
    /// without goals reacts itself.
    fn act_on_notices(&mut self, i: usize, g: &Glimpse) {
        let notices = match self.fighters[i].ai.perception.as_mut() {
            Some(p) => std::mem::take(&mut p.notices),
            None => return,
        };
        let agent = matches!(self.fighters[i].ai.brain, Some(Brain::Agent(_)));
        for notice in notices {
            if agent {
                self.agent_notices(i, notice);
            } else {
                self.react(i, notice, g);
            }
        }
    }

    /// Agent `i`'s goals act on `notice` (a startle only out of combat:
    /// it plays the turn).
    fn agent_notices(&mut self, i: usize, notice: Notice) {
        if let Notice::Startle(at) = notice {
            let fighting = matches!(&self.fighters[i].ai.brain,
                Some(Brain::Agent(a)) if matches!(a.goal, Goal::Combat(_)));
            if !fighting {
                self.fighters[i].startle(at);
            }
            return;
        }
        self.with_agent(i, |a, cx| a.notice(notice, cx));
    }

    /// Fighter `i`, without goals, reacts to `notice`.
    fn react(&mut self, i: usize, notice: Notice, g: &Glimpse) {
        let now = g.now;
        match notice {
            Notice::Combat(who) => {
                // (A fighter without goals keeps its fight.)
                let f = &self.fighters[i];
                let fighting = f.ai.brain.as_ref().and_then(|b| b.melee()).is_some();
                if !fighting && !f.passive && g.alive[who] {
                    eprintln!("perception: fighter {i} engages {who}");
                    self.fight(i, who);
                }
            }
            Notice::Startle(at) => self.fighters[i].startle(at),
            Notice::Glance(at, ticks) => {
                self.fighters[i].ai.glance = Some(GlanceAt {
                    at,
                    until: now + u64::from(ticks),
                })
            }
            // Without goals, a threat it would pursue it glances at.
            Notice::Pursue(id) => {
                let p = self.fighters[i].ai.perception.as_ref().expect("perceiving");
                if let Some(c) = p.contact(id) {
                    if p.alert < Alert::Combat {
                        let (at, ticks) = (c.location, c.stimulus.glance());
                        self.fighters[i].ai.glance = Some(GlanceAt {
                            at,
                            until: now + u64::from(ticks),
                        });
                    }
                }
            }
            Notice::Knowledge { .. } => {}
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
                    .and_then(|n| self.assets.impacts.as_ref()?.impact(n));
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
