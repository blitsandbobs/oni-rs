//! Bodies touching, blows landing and throws.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Quat, Vec3};

use crate::ai::avoid::With;
use crate::ai::perception::{Attacker, Hurt, Relation, Stimulus};
use crate::ai::Brain;
use crate::angle;
use crate::angle::wrap_pi as wrap;
use crate::anim::reaction::Victim;
use crate::anim::types::{flag, st, strike, ty, var};
use crate::anim::{reaction, skel, throw};
use crate::particles::effect::Cause;
use crate::particles::{effect, owner, Handle};
use crate::quirks::Quirks;

use super::chrphys::Env;
use super::fighter::{Fighter, Thrown};
use super::wounds::How;
use super::{decal, impacts, quads, World};

/// Characters further apart than this are never tested for touching.
const CONTACT_RANGE: f32 = 25.0;
/// A defensive character blocks attackers within this angle of where it faces.
const BLOCK_ANGLE: f32 = 20.0 * std::f32::consts::PI / 180.0;
/// Scales an attack's data `knockback` (total shove distance). `1.0` is the
/// original's behaviour: the shove is spent over the following ticks, a share
/// per tick (see `Fighter::tick`). A feel knob to revisit at playtest.
const KNOCKBACK_SCALE: f32 = 1.0;

impl World {
    /// Plays an impact effect (`ONrImpactEffect`): for each slot the impact
    /// × material × weight finds, its sound (louder the faster the parent
    /// was going), the noise the AI hears (its radius × `ai_scale`, credited
    /// to `ai1`, `ai2`), then its particles in turn from `data`.
    #[allow(clippy::too_many_arguments)]
    pub fn impact_effect(
        &mut self,
        impact: u16,
        material: u16,
        modifier: u8,
        data: effect::Data,
        ai_scale: f32,
        ai1: Option<usize>,
        ai2: Option<usize>,
    ) {
        let Some(impacts) = self.assets.impacts.clone() else {
            return;
        };
        let at = data.position;
        for k in impacts
            .lookup(impact, material, modifier)
            .into_iter()
            .flatten()
        {
            let entry = impacts.entry(k);
            if let Some(sound) = &entry.sound {
                if !sound.impulse.is_empty() {
                    let full = self.audio.impact_velocity(&sound.impulse);
                    let volume = data
                        .parent_velocity
                        .map(Vec3::length)
                        .filter(|&s| full > 0.0 && s < full)
                        .map(|s| 0.3 + 0.7 * s * s / (full * full));
                    self.audio
                        .impulse_play(&sound.impulse, Some(at), volume, Some(&self.quads));
                }
                if let Some((stimulus, radius)) = sound.ai {
                    self.sound(stimulus, at, radius * ai_scale, ai1, ai2);
                }
            }
            for p in &entry.particles {
                let Some(class) = self.armory.particles.classes.get(&p.class) else {
                    continue;
                };
                let spec = effect::Spec {
                    class,
                    orientation: p.orientation,
                    location: p.location,
                };
                self.create_effect(&spec, &data);
            }
        }
    }

    /// Makes an effect's particle.
    pub(crate) fn create_effect(
        &mut self,
        spec: &effect::Spec,
        data: &effect::Data,
    ) -> Option<Handle> {
        self.with_shots(|a, host| a.particles.create_effect(spec, data, host))
    }

    /// A character's health as a colour (`ONrCharacter_GetHealthShade`):
    /// along the game's ramp.
    pub(crate) fn health_shade(&self, hp: i32, max: i32) -> u32 {
        let ramp = &self.assets.health_color;
        let (Some(first), Some(last)) = (ramp.first(), ramp.last()) else {
            return 0xFFFF_FFFF;
        };
        let v = hp as f32 / max.max(1) as f32;
        if v <= first.0 {
            return first.1;
        }
        if v >= last.0 {
            return last.1;
        }
        let k = (1..ramp.len())
            .find(|&k| v < ramp[k].0)
            .unwrap_or(ramp.len() - 1);
        let t = ((v - ramp[k - 1].0) / (ramp[k].0 - ramp[k - 1].0)).clamp(0.0, 1.0);
        decal::shade_lerp(ramp[k - 1].1, ramp[k].1, t)
    }

    /// The way fighter `a`'s current move strikes (`ONrCharacter_GetAttackVector`):
    /// its facing, turned by the move's direction.
    fn attack_vector(&self, a: usize) -> Vec3 {
        let fa = &self.fighters[a];
        let offset = match fa.motion.current().move_direction {
            2 => PI,
            3 => FRAC_PI_2,
            4 => -FRAC_PI_2,
            _ => 0.0,
        };
        let yaw = fa.facing.facing + offset;
        Vec3::new(yaw.sin(), 0.0, yaw.cos())
    }

    /// The impact effect of a blow (fighter `a`'s on `b`) — `result` 0 hit, 1
    /// blocked, 2 killed — by the parts that met: the attack's own impact
    /// (hit or kill), else the striking part's; on the struck part's
    /// material.
    fn blow_effect(&mut self, blow: &Blow, result: usize) {
        let (a, b) = (blow.attacker, blow.victim);
        let (attack_parts, struck_parts) = (blow.attack_parts, blow.struck_parts);
        let damage = blow.attack.damage;
        // Hit or killed: the particles on the striking parts are pulsed.
        if result != 1 {
            self.anim_particles_pulse(a, attack_parts);
        }
        let Some(impacts) = self.assets.impacts.clone() else {
            return;
        };
        let (fa, fb) = (&self.fighters[a], &self.fighters[b]);
        let struck = impacts::primary_part(struck_parts);
        let material = fb
            .class
            .sounds
            .part_materials
            .get(struck)
            .cloned()
            .flatten()
            .and_then(|m| impacts.material(&m))
            .or_else(|| impacts.material("Character"));
        let mut modifier = impacts::ANY;
        let special = (result != 1)
            .then(|| {
                fa.class
                    .sounds
                    .attacks
                    .get(&fa.motion.current().attack_name)
            })
            .flatten()
            .and_then(|(name, m)| Some((impacts.impact(name)?, *m)));
        let impact = match special {
            Some((i, m)) => {
                modifier = m;
                Some(i)
            }
            None => (attack_parts != 0)
                .then(|| {
                    fa.class.sounds.part_impacts[result]
                        .get(impacts::primary_part(attack_parts))
                        .cloned()
                        .flatten()
                })
                .flatten()
                .and_then(|n| impacts.impact(&n))
                .or_else(|| impacts.impact("Melee")),
        };
        if modifier == impacts::ANY {
            modifier = impacts::damage_modifier(damage);
        }
        let at = fb
            .bones()
            .get(struck)
            .map_or(fb.feet(), |m| m.w_axis.truncate());
        let (hp, max_hp) = (fb.hp, fb.max_hp);
        let ai_scale = match modifier {
            impacts::HEAVY => 2.0,
            impacts::MEDIUM => 1.5,
            _ => 1.0,
        };
        if let (Some(impact), Some(material)) = (impact, material) {
            // Back toward the attacker; flashes tinted by the victim's health.
            let normal = -self.attack_vector(a);
            let mut data = effect::Data::new(self.armory.particles.tick, at);
            data.cause = Cause::MeleeHit;
            data.owner = owner::CHARACTER_MELEE | a as u32;
            data.normal = normal;
            data.parent_velocity = Some(normal);
            self.armory.particles.global_tint = Some(self.health_shade(hp, max_hp));
            self.impact_effect(impact, material, modifier, data, ai_scale, Some(a), Some(b));
            self.armory.particles.global_tint = None;
        }
    }

    /// What fighter `me` sees of who it could throw: everyone alive except
    /// the knockdown-resistant and anyone in a wholly invulnerable clip —
    /// and anyone behind a wall (pelvis to pelvis, what bodies collide
    /// with; the shipped `AttemptThrow` doesn't look, Q25).
    pub(super) fn throw_sense(&self, me: usize) -> Option<throw::Sense> {
        let f = self.fighters.get(me)?;
        let through_walls = self.quirks.throw_through_walls();
        let mine = f.sight_points().pelvis;
        let candidates = self
            .fighters
            .iter()
            .enumerate()
            .filter(|&(j, o)| {
                j != me
                    // (The player never throws a friend.)
                    && !(f.player && o.team().regards(f.team()) == Relation::Friend)
                    && o.alive()
                    && !o.motion.dying
                    && !o.motion.corpse
                    && !o.knockdown_resistant()
                    && !o.motion.current().has_flag(flag::INVULNERABLE)
                    && (through_walls
                        || o.feet().distance(f.feet()) > throw::SEARCH_RANGE
                        || self.quads.clear(
                            mine,
                            o.sight_points().pelvis,
                            quads::flag::CHR_COL_SKIP,
                        ))
            })
            .map(|(j, o)| throw::Candidate {
                who: j,
                offset: o.feet() - f.feet(),
                facing: o.facing.facing,
                state: o.motion.state,
                varient: o.motion.varient,
                invulnerable: o.motion.invulnerable(),
            })
            .collect();
        Some(throw::Sense {
            aim: f.facing.aim(),
            facing: f.facing.facing,
            candidates,
            only: None,
            victim_needs: 0,
        })
    }

    /// Carries out the throws begun this tick: each victim starts its side of
    /// the throw, placed where the throw data puts it relative to the thrower
    /// and turned to match.
    pub(super) fn start_throws(&mut self) {
        for a in 0..self.fighters.len() {
            let Some(t) = self.fighters[a].motion.throw_started.take() else {
                continue;
            };
            let fa = &self.fighters[a];
            let c = fa.motion.current();
            let Some(info) = c.throw else { continue };
            let fight = c.varient & var::FIGHT != 0;
            let dest = fa.feet() + Quat::from_rotation_y(fa.facing.facing) * info.target_offset;
            let facing = fa.facing.facing + info.target_facing;
            let coll = fa.motion.coll.clone();
            let clip = coll.entries[t.target_clip].name.clone();
            let env = Env::new(&self.quads, &self.doors.boxes);
            let victim = &mut self.fighters[t.target];
            if victim.alive() && !victim.motion.dying {
                let thrown = Thrown {
                    by: a,
                    coll,
                    clip: t.target_clip,
                    fight,
                    dest,
                    facing,
                };
                victim.be_thrown(thrown, &env);
                let potency = self.potency(a);
                self.fighters[t.target].thrown_potency = potency;
                eprintln!("throw: fighter {a} throws {} ({clip})", t.target);
                // (Both seen for a moment, if invisible.)
                self.reveal(a, t.target);
                let at = self.fighters[a].feet();
                self.sound(Stimulus::SoundMelee, at, 150.0, Some(a), Some(t.target));
            } else {
                self.fighters[a].throwing = None;
            }
        }
    }

    /// This tick's body contact between characters.
    /// For each pair within `CONTACT_RANGE` — skipping
    /// bodies lying in death — the body parts are tested against each other
    /// by their bounding spheres, as Oni does. If any touch:
    ///
    /// * **contact** — each one's planned move loses whatever part of it heads
    ///   toward the other (nobody is pushed; pairs almost on top of each other
    ///   are left alone);
    /// * **blows** — an attack in its damage window connects when a part of the
    ///   other body touches one of the attack's live parts (its damage bits).
    ///   If both land blows, the higher precedence wins (both on a tie). Each
    ///   of a clip's attacks hits each victim once.
    pub(super) fn collide(&mut self, moves: &mut [Option<Vec3>]) {
        let n = self.fighters.len();
        for f in &mut self.fighters {
            f.collisions.characters = 0;
        }
        let spheres: Vec<Vec<(usize, Vec3, f32)>> =
            self.fighters.iter().map(|f| f.body_spheres()).collect();
        let mut blows = Vec::new();
        for i in 0..n {
            for j in i + 1..n {
                if !self.may_touch(i, j) {
                    continue;
                }
                let (touch_i, touch_j) = touching(&spheres[i], &spheres[j]);
                if touch_i == 0 {
                    continue;
                }
                self.keep_apart(i, j, moves);
                self.keep_apart(j, i, moves);
                blows.extend(self.blows_between(Contact {
                    a: i,
                    b: j,
                    touch_a: touch_i,
                    touch_b: touch_j,
                }));
            }
        }
        for blow in blows {
            // Friends' blows pass through each other (not a thrown body's).
            let (fa, fb) = (&self.fighters[blow.attacker], &self.fighters[blow.victim]);
            let friends = fa.team().regards(fb.team()) == Relation::Friend;
            if friends && !fa.motion.current().has_flag(flag::THROW_TARGET) {
                continue;
            }
            self.fighters[blow.attacker].mark_hit(blow.k, blow.victim);
            self.land_hit(&blow);
        }
    }

    /// Whether fighters `i` and `j` are tested for touching: neither a
    /// corpse, not a thrower and its victim (they pass through each other,
    /// unhurt), and within `CONTACT_RANGE`.
    fn may_touch(&self, i: usize, j: usize) -> bool {
        let (a, b) = (&self.fighters[i], &self.fighters[j]);
        !(a.motion.corpse || b.motion.corpse)
            && a.throwing != Some(j)
            && b.throwing != Some(i)
            && a.feet().distance_squared(b.feet()) <= CONTACT_RANGE * CONTACT_RANGE
    }

    /// Contact: fighter `me` doesn't walk into `other` — its planned move
    /// loses whatever heads toward it.
    fn keep_apart(&mut self, me: usize, other: usize, moves: &mut [Option<Vec3>]) {
        let mut away = self.fighters[me].feet() - self.fighters[other].feet();
        away.y = 0.0;
        if away.length_squared() < 1.0 {
            return;
        }
        let away = away.normalize();
        if let Some(m) = moves[me].as_mut() {
            let into = m.dot(away);
            if into < 0.0 {
                *m -= away * into;
            }
        }
        // (Counted, and the AI's movement told — not of one it may pass,
        // `AI2rTryToPathfindThrough`: its combat target, whom it goes to or
        // follows, the player while it talks to her; the plane halfway in,
        // through its pelvis less half the way.)
        let through = self.paths_through(me).contains(&other);
        let f = &mut self.fighters[me];
        f.collisions.characters += 1;
        let ai = !through
            && matches!(
                &f.ai.brain,
                Some(Brain::Agent(_) | Brain::GoTo(_) | Brain::Route(_))
            );
        if ai {
            let point = f.sight_points().pelvis - away * 0.5;
            let feet = f.feet();
            f.ai.avoid
                .notify(With::Character(other), point, away, -point.dot(away), feet);
        }
    }

    /// The blows of a contact: each side's live parts against the other's
    /// body — the side whose blows take precedence lands them (both, when
    /// even).
    fn blows_between(&self, c: Contact) -> Vec<Blow> {
        let landed = |att: usize, vic: usize, touching: u32| {
            let f = &self.fighters[att];
            if f.passive || !f.alive() || !self.fighters[vic].alive() {
                return (Vec::new(), 0);
            }
            let hits: Vec<_> = f
                .active_attacks()
                .into_iter()
                .filter(|(k, atk)| atk.damage_bits & touching != 0 && !f.already_hit(*k, vic))
                .collect();
            let top = hits.iter().map(|(_, a)| a.precedence).max().unwrap_or(0);
            (hits, top)
        };
        let (from_a, prec_a) = landed(c.a, c.b, c.touch_a);
        let (from_b, prec_b) = landed(c.b, c.a, c.touch_b);
        let mut blows = Vec::new();
        let sides = [
            (c.a, c.b, from_a, prec_a >= prec_b, c.touch_a, c.touch_b),
            (c.b, c.a, from_b, prec_b >= prec_a, c.touch_b, c.touch_a),
        ];
        for (attacker, victim, hits, wins, touch, struck) in sides {
            if !wins {
                continue;
            }
            blows.extend(hits.into_iter().map(|(k, attack)| Blow {
                attacker,
                victim,
                k,
                attack,
                attack_parts: attack.damage_bits & touch,
                struck_parts: struck,
            }));
        }
        blows
    }

    /// A melee AI's chance (percent) to make a block it is in position for:
    /// its block skill, shading toward its group skill the more attackers
    /// share its fight. None for anyone else (the shared rule alone decides).
    fn block_skill(&self, b: usize) -> Option<f32> {
        let f = &self.fighters[b];
        let m = f.ai.brain.as_ref()?.melee()?;
        let p = &m.profile;
        let n = self.ai.fights.attackers(m.target).len().max(1) as f32;
        let skill = if n >= 4.0 {
            p.block_group
        } else {
            p.block_skill + (p.block_group - p.block_skill) * (n - 1.0) / 3.0
        };
        Some(skill * self.ai.difficulty.block)
    }

    /// Applies one landed attack from fighter `a` to fighter `b`; `parts`:
    /// the attacking parts that met, the parts they met.
    fn land_hit(&mut self, blow: &Blow) {
        let (a, b, attack) = (blow.attacker, blow.victim, blow.attack);
        // A blow shows them both for a moment, if invisible
        // (`ONiCharacter_BecomeTemporarilyVisible`).
        self.reveal(a, b);
        let mut s = self.strike_of(blow);
        self.wake_dazed(b);
        // A super shield up (Mutant Muro's): invulnerable and unstoppable.
        let fb = &mut self.fighters[b];
        let super_shield = fb.has_super_shield();
        if (fb.motion.invulnerable() || super_shield) && !s.omnipotent {
            fb.take_damage(0, if super_shield { Vec3::ZERO } else { s.dir });
            eprintln!("hit: fighter {a} → {b}: invulnerable");
            return;
        }
        let from = Some(self.fighters[a].feet());
        let mut how = How::Blow;
        if self.blocks(blow, &s) {
            let fb = &mut self.fighters[b];
            how = How::Blocked;
            if attack.flags & strike::SPECIAL == 0 {
                fb.note_wound(Some(a), from, 0, how);
            }
            fb.facing.facing = s.to_attacker.rem_euclid(TAU);
            if attack.flags & strike::SPECIAL == 0 {
                fb.block_blow(&attack, s.dir);
                eprintln!("hit: fighter {a} → {b}: blocked");
                // A blocked blow's impact (its sound, the AI's melee noise).
                self.blow_effect(blow, 1);
                return;
            }
            // A special move breaks through at half strength.
            s.damage = (s.damage / 2).max(1);
            s.shove *= 0.5;
        }
        let why = (how == How::Blow).then(|| self.unblocked(blow, &s));
        let fb = &mut self.fighters[b];
        if let Some(w) = fb.note_wound(Some(a), from, s.damage, how) {
            w.why = why;
        }
        let stun = fb.reel(&attack, &s);
        fb.take_damage(s.damage, s.dir * s.shove);
        self.tell_victim(a, b, s.damage);
        self.ai.fights.damage(a, s.damage, true);
        self.ai.fights.damage(b, s.damage, false);
        let fb = &mut self.fighters[b];
        if stun.as_stagger {
            fb.motion.stun.stagger = stun.ticks;
        } else {
            fb.motion.stun.hit = stun.ticks;
        }
        eprintln!(
            "hit: fighter {a} → {b} for {} (hp {}) reaction {}",
            s.damage, fb.hp, fb.pending_reaction
        );
        // The blow's impact: its sound, the AI's melee noise.
        let result = if self.fighters[b].hp <= 0 { 2 } else { 0 };
        self.blow_effect(blow, result);
    }

    /// How hard `blow` lands, before any defence (above full health a
    /// super-hypo class hits harder), and the cheats behind it.
    fn strike_of(&self, blow: &Blow) -> Strike {
        let (a, b) = (blow.attacker, blow.victim);
        let potency = self.potency(a);
        let player = self.fighters[a].player;
        // The player omnipotent (the cheat): past every defence, at least a
        // killing blow.
        let omnipotent = self.cheats.omnipotent && player;
        let mut damage = (blow.attack.damage as f32 * potency).round() as i32;
        if omnipotent {
            damage = damage.max(self.fighters[b].hp);
        }
        Strike {
            damage,
            shove: blow.attack.knockback * KNOCKBACK_SCALE * potency,
            dir: self.attack_vector(a),
            to_attacker: angle::yaw_of(self.fighters[a].feet() - self.fighters[b].feet()),
            omnipotent,
            fists: self.cheats.fists_of_legend && player,
            quirks: self.quirks,
        }
    }

    /// Hit while lying dazed: the AI gets up at once.
    fn wake_dazed(&mut self, b: usize) {
        let fb = &mut self.fighters[b];
        let fallen = matches!(fb.motion.state, st::FALLEN_BACK | st::FALLEN_FRONT);
        if let Some(m) = fb.ai.brain.as_mut().and_then(|b| b.melee_mut()) {
            if fallen {
                m.daze = m.daze.min(1);
            }
        }
    }

    /// Whether the victim blocks `blow`: automatic for a defensive
    /// character facing the attacker with a block clip for the blow's
    /// height (an AI also has to pass its block-skill roll).
    fn blocks(&mut self, blow: &Blow, s: &Strike) -> bool {
        let attack = &blow.attack;
        let skill = self.block_skill(blow.victim);
        let roll = self.percent();
        let fb = &self.fighters[blow.victim];
        !s.omnipotent
            && skill.is_none_or(|p| roll < p)
            && attack.flags & strike::UNBLOCKABLE == 0
            && fb.motion.stun.hit == 0
            && fb.motion.defensive()
            && wrap(s.to_attacker - fb.facing.aim()).abs() <= BLOCK_ANGLE
            && fb.motion.block_clip().is_some_and(|c| {
                let clip = fb.motion.clip_of(c);
                (attack.flags & strike::HIGH == 0 || clip.has_flag(flag::BLOCK_HIGH))
                    && (attack.flags & strike::LOW == 0 || clip.has_flag(flag::BLOCK_LOW))
            })
    }

    /// Why a blow wasn't blocked (as `blocks` tells; for the wound log).
    fn unblocked(&self, blow: &Blow, s: &Strike) -> &'static str {
        let (attack, fb) = (&blow.attack, &self.fighters[blow.victim]);
        let m = &fb.motion;
        let block_clip = m.coll.peek(ty::BLOCK, m.state, m.varient | var::FIGHT);
        let fits = |c: usize| {
            let clip = fb.motion.clip_of(c);
            (attack.flags & strike::HIGH == 0 || clip.has_flag(flag::BLOCK_HIGH))
                && (attack.flags & strike::LOW == 0 || clip.has_flag(flag::BLOCK_LOW))
        };
        if s.omnipotent || attack.flags & strike::UNBLOCKABLE != 0 {
            "unblockable"
        } else if fb.motion.stun.hit != 0 {
            "stunned"
        } else if !fb.motion.defensive() {
            "busy"
        } else if wrap(s.to_attacker - fb.facing.aim()).abs() > BLOCK_ANGLE {
            "facing"
        } else if !block_clip.is_some_and(fits) {
            "height"
        } else {
            "skill"
        }
    }

    /// The victim `b` knows who hit it (`a`).
    fn tell_victim(&mut self, a: usize, b: usize, damage: i32) {
        let by = Attacker {
            who: a,
            team: self.fighters[a].team(),
            feet: self.fighters[a].feet(),
        };
        let now = self.now as u64;
        let f = &mut self.fighters[b];
        let hurt = Hurt {
            damage,
            melee: true,
            at: f.feet(),
            max_hp: f.max_hp,
            enemy_range: f.talk.settings.enemy_range,
        };
        if let Some(p) = f.ai.perception.as_mut() {
            p.hurt_by(by, hurt, now);
        }
    }
}

/// Two fighters touching: which of each one's body parts touch the
/// other's (a bit per part).
struct Contact {
    a: usize,
    b: usize,
    touch_a: u32,
    touch_b: u32,
}

/// Which body parts of `a` touch any of `b`'s, and vice versa (bounding
/// spheres: part, centre, radius).
fn touching(a: &[(usize, Vec3, f32)], b: &[(usize, Vec3, f32)]) -> (u32, u32) {
    let (mut touch_a, mut touch_b) = (0u32, 0u32);
    for &(pa, ca, ra) in a {
        for &(pb, cb, rb) in b {
            if ca.distance_squared(cb) <= (ra + rb) * (ra + rb) {
                touch_a |= 1 << pa;
                touch_b |= 1 << pb;
            }
        }
    }
    (touch_a, touch_b)
}

/// One blow landing: attack `k` of the attacker's move, by the parts that
/// met (the attack's live ones touching, and the victim's struck).
struct Blow {
    attacker: usize,
    victim: usize,
    k: usize,
    attack: skel::Attack,
    attack_parts: u32,
    struck_parts: u32,
}

/// How hard a blow lands, and how.
struct Strike {
    damage: i32,
    /// The shove's length, and its way (the attack's).
    shove: f32,
    dir: Vec3,
    /// The yaw from the victim to the attacker.
    to_attacker: f32,
    /// The player's cheats: past every defence; every blow blows up.
    omnipotent: bool,
    fists: bool,
    quirks: Quirks,
}

/// The stun a clean hit leaves: as a stagger, or a hit stun.
struct Stun {
    ticks: u16,
    as_stagger: bool,
}

impl Fighter {
    /// Blocks `attack` (not a special move): without block stun if
    /// unstoppable, else a stagger or the block stun.
    fn block_blow(&mut self, attack: &skel::Attack, dir: Vec3) {
        self.take_damage(0, dir);
        if self.is_unstoppable() {
            self.please_block = true;
        } else if attack.stagger > 0 {
            self.pending_reaction = ty::STAGGER;
            self.motion.stun.stagger = attack.stagger;
        } else {
            self.please_block = true;
            self.motion.stun.block = attack.block_stun;
        }
    }

    /// A clean hit by `attack`: the reaction it plays (turned to face, or
    /// turn its back on, the attacker), and the stun it leaves.
    fn reel(&mut self, attack: &skel::Attack, s: &Strike) -> Stun {
        let reeling = self.motion.stun.stagger > 0 || self.motion.stun.dizzy > 0;
        let heavy = attack.hit_stun > 20;
        let mut stun = Stun {
            ticks: attack.hit_stun,
            as_stagger: false,
        };
        let mut kind = attack.damage_animation;
        if s.fists {
            // The `fistsoflegend` cheat: every blow of the player's blows
            // the victim up.
            kind = ty::BLOWNUP;
            stun.as_stagger = heavy;
        } else if reeling && heavy {
            kind = reaction::to_knockdown(kind, s.quirks);
        } else if heavy {
            kind = ty::STAGGER;
            stun.as_stagger = true;
        }
        if self.unstoppable {
            // No reaction, no stun.
            kind = ty::NONE;
            stun.ticks = 0;
        }
        if kind == ty::NONE {
            return stun;
        }
        let victim = Victim {
            airborne: self.airborne(),
            to_state: self.motion.current().to_state,
            resistant: self.knockdown_resistant(),
        };
        let mut chosen = reaction::adapt(kind, victim, s.quirks);
        if chosen == ty::HIT_OVERLAY {
            // A resistant character shrugging off a light hit: a flinch
            // over what it plays (`ONrCharacter_MinorHitReaction`).
            self.minor_hit_reaction();
            return stun;
        }
        if victim.resistant && chosen == ty::STAGGER && kind != ty::STAGGER {
            stun.as_stagger = true;
            stun.ticks = stun.ticks.max(30);
        }
        if wrap(s.to_attacker - self.facing.facing).abs() > FRAC_PI_2 {
            chosen = reaction::from_behind(chosen);
        }
        self.pending_reaction = chosen;
        if !matches!(chosen, ty::STUN | ty::HIT_FALLEN) {
            let face = if reaction::is_behind(chosen) {
                s.to_attacker + PI
            } else {
                s.to_attacker
            };
            self.facing.facing = face.rem_euclid(TAU);
        }
        stun
    }
}
