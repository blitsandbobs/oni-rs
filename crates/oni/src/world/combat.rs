//! Bodies touching, blows landing and throws.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use glam::{Quat, Vec3};

use crate::ai::avoid::With;
use crate::ai::perception::{Relation, Stimulus, Strength};
use crate::ai::Brain;
use crate::angle;
use crate::anim::reaction::Victim;
use crate::anim::types::{flag, st, strike, ty, var};
use crate::anim::{reaction, skel, throw};
use crate::particles::effect::Cause;
use crate::particles::{effect, owner, Handle};

use super::chrphys::Env;
use super::fighter::Thrown;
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
        let Some(impacts) = self.impacts.clone() else {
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
        let ramp = &self.health_color;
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

    /// The impact effect of fighter `a`'s blow on `b` — `result` 0 hit, 1
    /// blocked, 2 killed — by the parts that met: the attack's own impact
    /// (hit or kill), else the striking part's; on the struck part's
    /// material.
    fn blow_effect(
        &mut self,
        a: usize,
        b: usize,
        result: usize,
        attack_parts: u32,
        struck_parts: u32,
        damage: u16,
    ) {
        // Hit or killed: the particles on the striking parts are pulsed.
        if result != 1 {
            self.anim_particles_pulse(a, attack_parts);
        }
        let Some(impacts) = self.impacts.clone() else {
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
        let mut blows: Vec<(usize, usize, usize, skel::Attack, u32, u32)> = Vec::new();
        for i in 0..n {
            for j in i + 1..n {
                let (a, b) = (&self.fighters[i], &self.fighters[j]);
                if a.motion.corpse || b.motion.corpse {
                    continue;
                }
                // A thrower and its victim pass through each other, unhurt.
                if a.throwing == Some(j) || b.throwing == Some(i) {
                    continue;
                }
                if a.feet().distance_squared(b.feet()) > CONTACT_RANGE * CONTACT_RANGE {
                    continue;
                }
                // Which of i's parts touch any of j's, and vice versa.
                let (mut touch_i, mut touch_j) = (0u32, 0u32);
                for &(pa, ca, ra) in &spheres[i] {
                    for &(pb, cb, rb) in &spheres[j] {
                        if ca.distance_squared(cb) <= (ra + rb) * (ra + rb) {
                            touch_i |= 1 << pa;
                            touch_j |= 1 << pb;
                        }
                    }
                }
                if touch_i == 0 {
                    continue;
                }

                // Contact: no walking into each other.
                for (me, other) in [(i, j), (j, i)] {
                    let mut away = self.fighters[me].feet() - self.fighters[other].feet();
                    away.y = 0.0;
                    if away.length_squared() < 1.0 {
                        continue;
                    }
                    let away = away.normalize();
                    if let Some(m) = moves[me].as_mut() {
                        let into = m.dot(away);
                        if into < 0.0 {
                            *m -= away * into;
                        }
                    }
                    // (Counted, and the AI's movement told — not of one it
                    // may pass, `AI2rTryToPathfindThrough`: its combat
                    // target, whom it goes to or follows, the player while
                    // it talks to her; the plane halfway in, through its
                    // pelvis less half the way.)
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
                        f.ai.avoid.notify(
                            With::Character(other),
                            point,
                            away,
                            -point.dot(away),
                            feet,
                        );
                    }
                }

                // Blows: each side's live parts against the other's body.
                let landed = |att: usize, vic: usize, touching: u32| {
                    let f = &self.fighters[att];
                    if f.passive || !f.alive() || !self.fighters[vic].alive() {
                        return (Vec::new(), 0);
                    }
                    let hits: Vec<_> = f
                        .active_attacks()
                        .into_iter()
                        .filter(|(k, atk)| {
                            atk.damage_bits & touching != 0 && !f.already_hit(*k, vic)
                        })
                        .collect();
                    let top = hits.iter().map(|(_, a)| a.precedence).max().unwrap_or(0);
                    (hits, top)
                };
                let (from_i, prec_i) = landed(i, j, touch_i);
                let (from_j, prec_j) = landed(j, i, touch_j);
                if !from_i.is_empty() && prec_i >= prec_j {
                    blows.extend(
                        from_i
                            .into_iter()
                            .map(|(k, atk)| (i, j, k, atk, atk.damage_bits & touch_i, touch_j)),
                    );
                }
                if !from_j.is_empty() && prec_j >= prec_i {
                    blows.extend(
                        from_j
                            .into_iter()
                            .map(|(k, atk)| (j, i, k, atk, atk.damage_bits & touch_j, touch_i)),
                    );
                }
            }
        }
        for (a, b, k, attack, attack_parts, struck_parts) in blows {
            // Friends' blows pass through each other (not a thrown body's).
            let friends =
                self.fighters[a].team().regards(self.fighters[b].team()) == Relation::Friend;
            if friends
                && !self.fighters[a]
                    .motion
                    .current()
                    .has_flag(flag::THROW_TARGET)
            {
                continue;
            }
            self.fighters[a].mark_hit(k, b);
            self.land_hit(a, b, attack, (attack_parts, struck_parts));
        }
    }

    /// A melee AI's chance (percent) to make a block it is in position for:
    /// its block skill, shading toward its group skill the more attackers
    /// share its fight. None for anyone else (the shared rule alone decides).
    fn block_skill(&self, b: usize) -> Option<f32> {
        let f = &self.fighters[b];
        let m = f.ai.brain.as_ref()?.melee()?;
        let p = &m.profile;
        let n = self.fights.attackers(m.target).len().max(1) as f32;
        let skill = if n >= 4.0 {
            p.block_group
        } else {
            p.block_skill + (p.block_group - p.block_skill) * (n - 1.0) / 3.0
        };
        Some(skill * self.difficulty.block)
    }

    /// Applies one landed attack from fighter `a` to fighter `b`; `parts`:
    /// the attacking parts that met, the parts they met.
    fn land_hit(&mut self, a: usize, b: usize, attack: skel::Attack, parts: (u32, u32)) {
        use crate::angle::wrap_pi as wrap;
        // A blow shows them both for a moment, if invisible
        // (`ONiCharacter_BecomeTemporarilyVisible`).
        self.reveal(a, b);
        let (attacker_feet, attack_dir) = (self.fighters[a].feet(), self.attack_vector(a));
        let quirks = self.quirks;
        // (Above full health a super-hypo class hits harder.)
        let potency = self.potency(a);
        let fb = &mut self.fighters[b];
        let to_attacker = {
            let d = attacker_feet - fb.feet();
            angle::yaw_of(d)
        };
        let mut damage = (attack.damage as f32 * potency).round() as i32;
        let mut shove = attack.knockback * KNOCKBACK_SCALE * potency;

        // Hit while lying dazed: the AI gets up at once.
        if let Some(m) = fb.ai.brain.as_mut().and_then(|b| b.melee_mut()) {
            if fb.motion.state == st::FALLEN_BACK || fb.motion.state == st::FALLEN_FRONT {
                m.daze = m.daze.min(1);
            }
        }
        // The player omnipotent (the cheat): past every defence, at least
        // a killing blow.
        let omnipotent = self.cheats.omnipotent && self.fighters[a].player;
        let fists = self.cheats.fists_of_legend && self.fighters[a].player;
        let fb = &mut self.fighters[b];
        if omnipotent {
            damage = damage.max(fb.hp);
        }
        // A super shield up (Mutant Muro's): invulnerable and unstoppable.
        let super_shield = fb.has_super_shield();
        if (fb.motion.invulnerable() || super_shield) && !omnipotent {
            fb.take_damage(0, if super_shield { Vec3::ZERO } else { attack_dir });
            eprintln!("hit: fighter {a} → {b}: invulnerable");
            return;
        }

        let (attacker_team, attacker_feet) = (self.fighters[a].team(), self.fighters[a].feet());
        // Blocking: automatic for a defensive character facing the attacker
        // (an AI also has to pass its block-skill roll).
        let skill = self.block_skill(b);
        let roll = self.percent();
        let fb = &mut self.fighters[b];
        let blocks = !omnipotent
            && skill.is_none_or(|p| roll < p)
            && attack.flags & strike::UNBLOCKABLE == 0
            && fb.motion.hit_stun == 0
            && fb.motion.defensive()
            && wrap(to_attacker - fb.facing.aim()).abs() <= BLOCK_ANGLE
            && fb.motion.block_clip().is_some_and(|c| {
                let clip = fb.motion.clip_of(c);
                (attack.flags & strike::HIGH == 0 || clip.has_flag(flag::BLOCK_HIGH))
                    && (attack.flags & strike::LOW == 0 || clip.has_flag(flag::BLOCK_LOW))
            });
        if blocks {
            fb.facing.facing = to_attacker.rem_euclid(TAU);
            if attack.flags & strike::SPECIAL == 0 {
                fb.take_damage(0, attack_dir);
                if fb.is_unstoppable() {
                    // (Blocks without block stun.)
                    fb.please_block = true;
                } else if attack.stagger > 0 {
                    fb.pending_reaction = ty::STAGGER;
                    fb.motion.stagger_stun = attack.stagger;
                } else {
                    fb.please_block = true;
                    fb.motion.block_stun = attack.block_stun;
                }
                eprintln!("hit: fighter {a} → {b}: blocked");
                // A blocked blow's impact (its sound, the AI's melee noise).
                self.blow_effect(a, b, 1, parts.0, parts.1, attack.damage);
                return;
            }
            // A special move breaks through at half strength.
            damage = (damage / 2).max(1);
            shove *= 0.5;
        }

        // A clean hit: choose the reaction.
        let reeling = fb.motion.stagger_stun > 0 || fb.motion.dizzy_stun > 0;
        let heavy = attack.hit_stun > 20;
        let mut stun = attack.hit_stun;
        let mut as_stagger = false;
        let mut kind = attack.damage_animation;
        if fists {
            // The `fistsoflegend` cheat: every blow of the player's blows
            // the victim up.
            kind = ty::BLOWNUP;
            as_stagger = heavy;
        } else if reeling && heavy {
            kind = reaction::to_knockdown(kind, quirks);
        } else if heavy {
            kind = ty::STAGGER;
            as_stagger = true;
        }
        if fb.unstoppable {
            // No reaction, no stun.
            kind = ty::NONE;
            stun = 0;
        }
        if kind != ty::NONE {
            let victim = Victim {
                airborne: fb.airborne(),
                to_state: fb.motion.current().to_state,
                resistant: fb.knockdown_resistant(),
            };
            let mut chosen = reaction::adapt(kind, victim, quirks);
            if chosen == ty::HIT_OVERLAY {
                // A resistant character shrugging off a light hit: a flinch
                // over what it plays (`ONrCharacter_MinorHitReaction`).
                fb.minor_hit_reaction();
            } else {
                if victim.resistant && chosen == ty::STAGGER && kind != ty::STAGGER {
                    as_stagger = true;
                    stun = stun.max(30);
                }
                let behind = wrap(to_attacker - fb.facing.facing).abs() > FRAC_PI_2;
                if behind {
                    chosen = reaction::from_behind(chosen);
                }
                fb.pending_reaction = chosen;
                if !matches!(chosen, ty::STUN | ty::HIT_FALLEN) {
                    let face = if reaction::is_behind(chosen) {
                        to_attacker + PI
                    } else {
                        to_attacker
                    };
                    fb.facing.facing = face.rem_euclid(TAU);
                }
            }
        }
        fb.take_damage(damage, attack_dir * shove);
        // The victim knows who hit it.
        let now = self.now as u64;
        if let Some(p) = fb.ai.perception.as_mut() {
            if p.team.regards(attacker_team) != Relation::Friend || p.about(a).is_some() {
                p.perceive(
                    Some(a),
                    Some(attacker_team),
                    Stimulus::HitMelee,
                    Strength::Definite,
                    attacker_feet,
                    damage,
                    now,
                );
            }
        }
        self.fights.damage(a, damage, true);
        self.fights.damage(b, damage, false);
        let fb = &mut self.fighters[b];
        if as_stagger {
            fb.motion.stagger_stun = stun;
        } else {
            fb.motion.hit_stun = stun;
        }
        eprintln!(
            "hit: fighter {a} → {b} for {damage} (hp {}) reaction {}",
            fb.hp, fb.pending_reaction
        );
        // The blow's impact: its sound, the AI's melee noise.
        let result = if self.fighters[b].hp <= 0 { 2 } else { 0 };
        self.blow_effect(a, b, result, parts.0, parts.1, attack.damage);
    }
}
