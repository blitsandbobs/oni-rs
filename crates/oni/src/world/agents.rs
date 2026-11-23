//! The goal-driven AIs (agents): what they see of the world, and each
//! one's step; the melee AIs' decisions.

use std::rc::Rc;

use glam::{Quat, Vec2, Vec3};

use crate::ai::goals::{Agent, Body, Ctx, Goal, Job, Other, Patrol, Projectile, Spread};
use crate::ai::melee::brain;
use crate::ai::melee::brain::view;
use crate::ai::melee::profile::Profile;
use crate::ai::perception::{Relation, Team};
use crate::ai::{level, Brain};
use crate::anim::motion::Urge;
use crate::anim::skel::Clip;
use crate::anim::types::{flag, st, ty, var};
use crate::anim::{reaction, types};
use crate::geom;
use crate::nav::{plan, Navigation, Obstructed, Square};

use super::chrphys::Env;
use super::fighter::Fighter;
use super::{chrphys, consoles, obstructions, quads, Item, World};

/// What agents see of the fighters and the guns' danger (`Ctx::others`,
/// `spreads`, `projectiles`): the fighters as each team sees them (made as
/// a team first asks).
pub(super) struct AgentView {
    by_team: Vec<(Team, Vec<Other>)>,
    spreads: Vec<Spread>,
    projectiles: Vec<Projectile>,
}

impl AgentView {
    /// Fighter `f` as one of team `team` sees it.
    fn other(f: &Fighter, team: Team) -> Other {
        Other {
            feet: f.feet(),
            alive: f.alive() && !f.motion.dying,
            pelvis: f.feet() + Vec3::Y * f.pelvis_height(),
            height: f.pelvis_height() * 2.0,
            friend: f.team().regards(team) != Relation::Hostile,
            dizzy: f.motion.dizzy_stun > 0 || f.motion.stagger_stun > 0,
            fallen: matches!(f.motion.state, st::FALLEN_BACK | st::FALLEN_FRONT),
            invisible: f.inventory.invisibility > 0,
            facing: f.facing.facing,
            gone: f.gone,
        }
    }

    /// Makes team `team`'s list if it isn't there yet.
    fn ensure(&mut self, fighters: &[Fighter], team: Team) {
        if !self.by_team.iter().any(|(t, _)| *t == team) {
            let list = fighters.iter().map(|f| Self::other(f, team)).collect();
            self.by_team.push((team, list));
        }
    }

    fn others(&self, team: Team) -> &[Other] {
        self.by_team
            .iter()
            .find(|(t, _)| *t == team)
            .map_or(&[], |(_, l)| l.as_slice())
    }

    /// Fighter `i`'s entries again (its own update changed it).
    fn refresh(&mut self, fighters: &[Fighter], i: usize) {
        let Some(f) = fighters.get(i) else { return };
        for (team, list) in &mut self.by_team {
            if let Some(o) = list.get_mut(i) {
                *o = Self::other(f, *team);
            }
        }
    }
}

/// Whether a clip picks things up as it goes, for an AI
/// (`ONcAnimFlag_Can_Pickup`, not `ONcAnimFlag_NoAIPickup`).
fn picks_up(c: &Clip) -> bool {
    c.has_flag(flag::CAN_PICKUP) && !c.has_flag(flag::NO_AI_PICKUP)
}

impl World {
    /// Runs `run` on fighter `i`'s goals (if it has them) with a view of the
    /// world.
    pub(super) fn with_agent(&mut self, i: usize, run: impl FnOnce(&mut Agent, &mut Ctx)) {
        let me_team = self.fighters[i].team();
        // (In the goals' pass, the pass's view; else made now.)
        // (Only an agent: nothing taken — its brain nor the pass's view — for
        // any other.)
        if !matches!(self.fighters[i].ai.brain, Some(Brain::Agent(_))) {
            return;
        }
        let in_pass = self.agent_view.is_some();
        let mut view = self
            .agent_view
            .take()
            .unwrap_or_else(|| self.agent_view_now());
        view.ensure(&self.fighters, me_team);
        let gun = self.gun_view(i);
        let guns = self.free_guns(i);
        let Some(Brain::Agent(mut agent)) = self.fighters[i].ai.brain.take() else {
            return;
        };
        let level = self.level_ai.clone();
        let nav = self.nav.clone();
        let snap = self.tick_snapshot();
        let through: Vec<usize> = (0..self.fighters.len())
            .filter(|&j| agent.paths_through(j, j == 0))
            .collect();
        let local = nav.as_deref().map(|n| {
            obstructions::local_view(&self.obstructions, n, self.now as u64, &snap, i, through)
        });
        // (`AI2rManeuver_CheckBlockage`: the level, objects, the body's sweep.)
        let (tree, from) = (
            self.fighters[i].tree(),
            self.fighters[i].sight_points().pelvis,
        );
        let objects = self.object_spheres();
        let blockage_fn = |to: Vec3| {
            let v = to - from;
            if !self.quads.clear(from, to, quads::flag::CHR_COL_SKIP) {
                return true;
            }
            let len = v.length();
            if len > 1e-3 {
                let dir = v / len;
                let on_ray =
                    objects
                        .iter()
                        .any(|&(c, r)| match geom::ray_sphere(from, dir, c, r) {
                            Some(geom::Entry::Inside) => true,
                            Some(geom::Entry::At(t)) => t <= len,
                            None => false,
                        });
                if on_ray {
                    return true;
                }
            }
            chrphys::wall_in_way(&self.quads, &tree, v)
        };
        let quads = &self.quads;
        let sight_fn = |a: Vec3, b: Vec3, skip: u32| quads.clear(a, b, skip);
        let path_fn = |a: Vec3, b: Vec3| match nav.as_deref() {
            Some(n) => route_length(n, a, b),
            None => Some(a.distance(b)),
        };
        let probe_fn = |from: Vec3, dir: Vec2, dist: f32, stop: Square| {
            nav.as_deref().map(|n| {
                n.probe(
                    from,
                    dir,
                    dist,
                    stop,
                    local.as_ref().map(|f| f as Obstructed),
                )
            })
        };
        let now = self.now as u64;
        let quirks = self.quirks;
        let f = &mut self.fighters[i];
        let (feet, eye, facing) = (f.feet(), f.sight_points().head, f.facing.facing);
        let fallen = matches!(f.motion.state, st::FALLEN_BACK | st::FALLEN_FRONT);
        let crouching = f.motion.crouching();
        let f_state_standing = f.motion.state == st::STANDING;
        let (powerup_type, powerup_state) = (ty::POWERUP, st::POWERUP);
        let body = Body {
            hp: f.hp,
            max_hp: f.max_hp,
            unkillable: f.unkillable,
            inactive_upright: f.motion.inactive_upright(),
            powering_up: f.motion.kind == powerup_type
                && f.motion.current().from_state == powerup_state,
            powerup_type,
            anim_type: f.motion.kind,
            started: f.motion.started,
            action_frame: f
                .motion
                .current()
                .action_frame
                .is_some_and(|a| f.motion.frame == a),
            standing_still: f.motion.kind == ty::STAND
                && f.motion.state == st::STANDING
                && f.motion.entered_from == st::STANDING,
            fallen,
            victim: reaction::is_victim(f.motion.kind),
            invisibility: f.inventory.invisibility,
            queued: f.motion.queued,
            disables_shield: f.motion.current().has_flag(types::flag::DISABLE_SHIELD),
            has_thunderbolt: f
                .motion
                .coll
                .lookup(
                    ty::MURO_THUNDERBOLT,
                    f.motion.state,
                    f.motion.varient | var::FIGHT,
                )
                .is_some(),
            can_pickup: picks_up(f.motion.current()),
            picking_up: ty::is_pickup(f.motion.kind),
        };
        let (pelvis, using_console) = (f.sight_points().pelvis, f.console.is_some());
        // (The roll that way, else the slide: one that can pick up.)
        let (motion, body_facing) = (&f.motion, f.facing.facing);
        let escape_fn = |way: usize| {
            let kind = [
                ty::CROUCH_FORWARD,
                ty::CROUCH_BACK,
                ty::CROUCH_LEFT,
                ty::CROUCH_RIGHT,
            ][way];
            [kind, ty::SLIDE].into_iter().find_map(|k| {
                let c = motion.coll.lookup(k, motion.state, motion.varient)?;
                let clip = &motion.coll.entries[c].clip;
                picks_up(clip).then(|| {
                    let n = clip.root_motion.len().saturating_sub(1);
                    let [x, z] = clip.root_motion[..n]
                        .iter()
                        .fold([0.0, 0.0], |a, m| [a[0] + m[0], a[1] + m[1]]);
                    (k, Quat::from_rotation_y(body_facing) * Vec3::new(x, 0.0, z))
                })
            })
        };
        let (melee_profile, daze) = (f.ai.melee_profile.clone(), f.class.daze);
        if let Some(perception) = f.ai.perception.as_mut() {
            let mut cx = Ctx {
                me: i,
                body,
                now,
                feet,
                eye,
                facing,
                fallen,
                standing: !fallen && f_state_standing,
                crouching,
                pelvis,
                consoles: &self.consoles,
                using_console,
                perception,
                level: &level,
                sight: &sight_fn,
                escape: &escape_fn,
                path_length: &path_fn,
                probe: &probe_fn,
                blockage: &blockage_fn,
                others: view.others(me_team),
                fights: &mut self.fights,
                melee_profile,
                daze,
                quirks,
                gun,
                guns: &guns,
                spreads: &view.spreads,
                projectiles: &view.projectiles,
            };
            run(&mut agent, &mut cx);
        }
        self.fighters[i].ai.brain = Some(Brain::Agent(agent));
        if in_pass {
            self.agent_view = Some(view);
        }
    }

    /// What agents see of everyone now (`AgentView`).
    fn agent_view_now(&self) -> AgentView {
        AgentView {
            by_team: Vec::new(),
            spreads: self.spreads(),
            projectiles: self.projectiles(),
        }
    }

    /// Every agent's goals take a step — except while
    /// startled (only the turn plays) or dead.
    pub(super) fn run_agents(&mut self) {
        // (What each sees of the others is made once for the pass; each
        // agent's own entry again after its update, which changes only its
        // own body; the guns again after one drops or takes a gun.)
        self.agent_view = Some(self.agent_view_now());
        for i in 0..self.fighters.len() {
            let guns_changed = self.run_agent(i);
            if let Some(mut v) = self.agent_view.take() {
                v.refresh(&self.fighters, i);
                if guns_changed {
                    v.spreads = self.spreads();
                    v.projectiles = self.projectiles();
                }
                self.agent_view = Some(v);
            }
        }
        self.agent_view = None;
    }

    /// Agent `i`'s step and what it asks of its body. Returns whether it
    /// dropped or went for a gun.
    fn run_agent(&mut self, i: usize) -> bool {
        let f = &self.fighters[i];
        if !matches!(f.ai.brain, Some(Brain::Agent(_))) || !f.alive() || f.motion.dying || f.passive
        {
            return false;
        }
        if f.ai.startling.is_some() || f.film.is_some() || f.console.is_some() {
            return false;
        }
        self.with_agent(i, |a, cx| a.update(cx));
        // What it asks of its body: an animation, health, the stance.
        let asked = match self.fighters[i].ai.brain.as_mut() {
            Some(Brain::Agent(a)) => Some((
                a.anim_request.take(),
                std::mem::take(&mut a.heal),
                std::mem::take(&mut a.fight_mode),
            )),
            _ => None,
        };
        // A super ninja's powers: invisibility, teleports, hanging on.
        let powers = match self.fighters[i].ai.brain.as_mut() {
            Some(Brain::Agent(a)) => Some((
                std::mem::take(&mut a.give_invisibility),
                a.teleport_to.take(),
                a.teleport_now.take(),
                a.hold_height.take(),
                a.set_super.take(),
                a.clear_stun,
            )),
            _ => None,
        };
        if let Some((invis, to, now, hold, set_super, clear_stun)) = powers {
            let f = &mut self.fighters[i];
            if let Some(v) = set_super {
                f.super_amount = v;
            }
            if clear_stun {
                let m = &mut f.motion;
                (
                    m.hit_stun,
                    m.block_stun,
                    m.stagger_stun,
                    m.soft_pause,
                    m.hard_pause,
                ) = (0, 0, 0, 0, 0);
            }
            if invis > 0 {
                self.give_powerup(i, "invis", Some(invis), true);
            }
            if let Some(t) = to {
                self.fighters[i].teleport_dest = Some(t);
            }
            let f = &mut self.fighters[i];
            if let Some(y) = hold {
                let mut at = f.feet();
                at.y = y;
                f.teleport(at);
            }
            if let Some(t) = now {
                // Straight into the teleport-out, seen.
                f.teleport_dest = Some(t);
                f.inventory.invisibility = 0;
                let ch = f.class.character.clone();
                f.motion.force_stand(&ch);
                f.motion.request(&ch, Urge::Force, false, ty::TELEPORT_OUT);
            }
        }
        if let Some((anim, heal, fight)) = asked {
            let f = &mut self.fighters[i];
            // (The stance first: the special moves are its clips.)
            if fight {
                f.motion.fight_mode();
            }
            if let Some((kind, force)) = anim {
                let ch = f.class.character.clone();
                let urge = if force {
                    Urge::Force
                } else {
                    Urge::Appropriate
                };
                f.motion.request(&ch, urge, false, kind);
            }
            if heal > 0 && f.alive() {
                f.hp = (f.hp + heal).min(f.max_hp);
            }
        }
        // A gun it bends for: its own (useless) one goes to the floor.
        let (want, drop) = match self.fighters[i].ai.brain.as_mut() {
            Some(Brain::Agent(a)) => (a.want_pickup.take(), std::mem::take(&mut a.drop_gun)),
            _ => (None, false),
        };
        let mut guns_changed = drop;
        if drop {
            self.drop_weapon(i, false);
        }
        if let Some(w) = want.filter(|_| self.fighters[i].pickup.is_none()) {
            guns_changed = true;
            self.drop_weapon(i, false);
            if self.start_pickup(i, Item::Weapon(w)) {
                eprintln!(
                    "ai: fighter {i} bends for {}",
                    self.armory.weapons[w].class.name
                );
            }
        }
        // A console it wants to use.
        if let Some(Brain::Agent(a)) = self.fighters[i].ai.brain.as_mut() {
            if let Some(c) = a.use_console.take() {
                self.fighters[i].console = Some(consoles::Use::Stopping(c));
            }
        }
        // A panicking character cowers.
        let f = &mut self.fighters[i];
        if let Some(Brain::Agent(a)) = &f.ai.brain {
            let panic = a.panicking();
            if panic != (f.motion.varient & var::PANIC != 0) {
                f.motion.set_panic(panic);
            }
        }
        guns_changed
    }

    /// Gives fighter `id` goals: a placed character's job (idle, or its
    /// patrol path), alerts, pursuit settings and combat / melee profiles —
    /// or, unplaced, the defaults (idle, its class's combat profile).
    pub fn give_goals(
        &mut self,
        id: usize,
        placed: Option<&level::Placed>,
        melee: Option<Rc<Profile>>,
    ) {
        let level = self.level_ai.clone();
        let player_team = self.player().map_or(Team::Konoko, |p| p.team());
        let enemy_hp = self.difficulty.enemy_hp;
        let Some(f) = self.fighters.get_mut(id) else {
            return;
        };
        let class = f.class.class_combat;
        let profile_of = |cid: u16| level.combat.get(&cid).cloned().unwrap_or_default();
        let mut agent = match placed {
            Some(p) => {
                let job = match (p.job.as_str(), p.job_id) {
                    ("patrol", Some(pid)) => match level.patrols.get(&pid) {
                        Some(path) => Job::Patrol(Box::new(Patrol::new(path.clone()))),
                        None => {
                            eprintln!("ai: {}: no patrol path {pid}: idle", p.name);
                            Job::Idle
                        }
                    },
                    _ => Job::Idle,
                };
                let mut a = Agent::new(
                    p.name.clone(),
                    job,
                    profile_of(p.combat_id),
                    class,
                    id as u32 * 7919 + 3,
                );
                a.job_alert = p.alert[2];
                a.investigate_alert = p.alert[3];
                a.pursue = p.pursue.clone();
                a
            }
            None => Agent::new(
                format!("fighter {id}"),
                Job::Idle,
                profile_of(class.default_profile),
                class,
                id as u32 * 7919 + 3,
            ),
        };
        if placed.is_some() {
            f.ai.melee_profile = melee.or_else(|| f.ai.melee_profile.clone());
        }
        if let Some(p) = f.ai.perception.as_mut() {
            if let Some(pl) = placed {
                p.alert = pl.alert[0];
                p.minimum_alert = pl.alert[1];
                p.team = pl.team;
                p.non_combatant = pl.has("nonCombatant");
                p.omniscient = pl.has("omniscient");
                p.boss = pl.has("boss");
            }
        }
        if let Some(pl) = placed {
            f.boss = pl.has("boss");
            f.unkillable = pl.has("unkillable");
            f.infinite_ammo = pl.has("infiniteAmmo");
            f.max_hp += pl.hp_offset;
            // Enemies of the player are as tough as the difficulty says.
            if pl.team.regards(player_team) == Relation::Hostile {
                f.max_hp = (f.max_hp as f32 * enemy_hp) as i32;
            }
            f.hp = f.max_hp;
            f.ai.alarm_groups = pl.alarm_groups;
        }
        f.passive = false;
        agent.goal = Goal::None;
        f.ai.brain = Some(Brain::Agent(Box::new(agent)));
        if let Some(p) = placed {
            self.arm(id, p);
        }
        // (Its neutral behaviour, from the start: `AI2rNeutral_ChangeBehavior`.)
        self.neutral_behavior(id, placed.and_then(|p| p.neutral_id), true);
    }

    /// The melee AIs decide (all against the same snapshot of the world).
    pub(super) fn melee_decisions(&mut self) -> Vec<Option<brain::Output>> {
        let n = self.fighters.len();
        let positions: Vec<Vec3> = self.fighters.iter().map(|f| f.feet()).collect();
        let mut outs = vec![None; n];
        for (i, out) in outs.iter_mut().enumerate() {
            let target = match self.fighters[i].ai.brain.as_ref().and_then(|b| b.melee()) {
                Some(m) if m.target < n && m.target != i => m.target,
                _ => continue,
            };
            if self.fighters[i].startle_turn() {
                *out = Some(Default::default()); // startled: just the turn
                continue;
            }
            let snap = self.tick_snapshot();
            let through = self.paths_through(i);
            let Some(mut brain) = self.fighters[i].ai.brain.take() else {
                continue;
            };
            let nav = self.nav.as_deref();
            let local = nav.map(|n| {
                obstructions::local_view(&self.obstructions, n, self.now as u64, &snap, i, through)
            });
            let env = Env::new(&self.quads, &self.doors.boxes);
            let mut me = view(&self.fighters, nav, &env, i, target);
            me.obstructed = local.as_ref().map(|f| f as Obstructed);
            let them = view(&self.fighters, nav, &env, target, i);
            if let Some(m) = brain.melee_mut() {
                *out = Some(m.think(
                    &me,
                    &them,
                    &mut self.fights,
                    self.now,
                    &positions,
                    self.difficulty,
                    self.quirks,
                ));
            }
            self.fighters[i].ai.brain = Some(brain);
        }
        outs
    }

    /// A melee AI ordering a throw may throw its target: its throw sense.
    pub(super) fn melee_throw_orders(&mut self, decisions: &[Option<brain::Output>]) {
        // A melee AI ordering a throw may throw its target.
        for (i, d) in decisions.iter().enumerate() {
            let order = d.and_then(|d| d.throw.map(|t| (t, d.throw_victim)));
            let Some(target) = self.fighters[i]
                .ai
                .brain
                .as_ref()
                .and_then(|b| b.melee())
                .map(|m| m.target)
            else {
                continue;
            };
            let sense = order.and_then(|(kind, needs)| {
                let mut s = self.throw_sense(i)?;
                s.candidates.retain(|c| c.who == target);
                s.only = Some(kind);
                s.victim_needs = needs;
                Some(s)
            });
            self.fighters[i].motion.throw_sense = sense;
        }
    }
}

/// The length of the way between two points through the level's rooms
/// (straight within a room; through portal midpoints across rooms).
fn route_length(nav: &Navigation, from: Vec3, to: Vec3) -> Option<f32> {
    let (a, b) = (nav.room_at(from)?, nav.room_at(to)?);
    if a == b {
        return Some(from.distance(to));
    }
    let portals = plan::route(nav, a, from, b, to, &Default::default())?;
    let mut at = from;
    let mut len = 0.0;
    for (r, k) in portals {
        let mid = nav.rooms[r].portals[k].mid;
        len += at.distance(mid);
        at = mid;
    }
    Some(len + at.distance(to))
}
