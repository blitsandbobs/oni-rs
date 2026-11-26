//! The melee AI's decisions: each tick it
//! keeps a block up, steps its current move, notices the target's attacks
//! (evading or blocking), and — when free to — weighs its profile's
//! techniques and picks one. Moves are carried out in [`super::moves`].

use std::f32::consts::PI;
use std::rc::Rc;

use glam::{Quat, Vec2, Vec3};

use super::fight::Fights;
use super::geometry::{self, Attacker, Target};
use super::profile::{Kind, ManeuverMove, Move, Profile, RunIn, Technique};
use super::tables::{self, Dir, MeleeState, ATTACKS, MANEUVERS, POSITIONS, THROWS};
use crate::ai::Span;
use crate::angle;
use crate::angle::wrap_pi as wrap;
use crate::anim::collection::AnimCollection;
use crate::anim::input::key;
use crate::anim::motion::{ClassTuning, Motion};
use crate::anim::types::{flag, strike, var};
use crate::anim::{reaction, rules};
use crate::nav::{Navigation, Obstructed};
use crate::quirks::Quirks;
use crate::world::chrphys;
use crate::world::chrphys::{Env, Probe};
use crate::world::fighter::{part, Fighter};

/// A body cylinder: its radius and its height span above the feet.
#[derive(Clone, Copy, Debug)]
pub struct Cylinder {
    pub radius: f32,
    pub height: Span<f32>,
}

/// Which attacks it could block.
#[derive(Clone, Copy, Debug)]
pub struct Blocks {
    pub high: bool,
    pub low: bool,
}

/// A fighter as the melee AI sees it this tick.
pub struct View<'a> {
    pub index: usize,
    pub feet: Vec3,
    /// Body yaw.
    pub facing: f32,
    /// Movement last tick (world).
    pub velocity: Vec3,
    pub motion: &'a Motion,
    /// For looking ahead along the floor (walls, ledges): the level's grids
    /// when it has them, else the collision geometry.
    pub env: &'a Env<'a>,
    pub nav: Option<&'a Navigation>,
    /// The grid squares obstructions hold against it (its own local view;
    /// None: none counted).
    pub obstructed: Option<Obstructed<'a>>,
    /// The body's cylinder: radius and height span above the feet, for an
    /// attack against it (`full`) and for planning our own (`planning`).
    pub full: Cylinder,
    pub planning: Cylinder,
    pub alive: bool,
    pub airborne: bool,
    /// It could block a high / low attack from us right now.
    pub could_block: Blocks,
    pub knockdown_resistant: bool,
    /// The player (its body sphere is 4, an AI's 3).
    pub player: bool,
    /// Its movement met something last tick (a wall, an object, a
    /// character).
    pub colliding: bool,
    /// Its movement met a character last tick.
    pub touching_character: bool,
}

impl View<'_> {
    /// Its velocity as an attack's hit prediction reckons it (world;
    /// `ONrSetupAttackerState`): colliding, its actual movement — `slip`: as
    /// the original turns it, `dx` in place of `dz` across (Q15); otherwise
    /// its animation's.
    pub fn predicted(&self, slip: bool) -> Vec3 {
        let turn = Quat::from_rotation_y(self.facing);
        let local = if self.colliding {
            let d = self.velocity;
            let (s, c) = self.facing.sin_cos();
            let across = if slip { d.x } else { d.z };
            Vec3::new(c * d.x - s * across, 0.0, s * d.x + c * d.z)
        } else {
            let e = self.motion.velocity_estimate();
            Vec3::new(e.x, 0.0, e.z)
        };
        turn * local + Vec3::Y * self.velocity.y
    }

    pub fn state(&self) -> MeleeState {
        MeleeState::from_anim_state(self.motion.state)
    }
    pub fn fallen(&self) -> bool {
        self.state() == MeleeState::Prone
    }
}

/// How difficulty scales the melee AI's chances (the game settings'
/// per-difficulty multipliers; normal is 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Difficulty {
    pub notice: f32,
    pub dodge: f32,
    pub block: f32,
    /// Hit points of the player, and of those hostile to it, are scaled by
    /// these when they appear.
    pub player_hp: f32,
    pub enemy_hp: f32,
    /// Widens the spread of shots from AIs hostile to the player.
    pub inaccuracy: f32,
    /// The game's difficulty itself: 0 easy, 1 normal, 2 hard.
    pub level: i64,
}

impl Default for Difficulty {
    fn default() -> Self {
        Difficulty {
            notice: 1.0,
            dodge: 1.0,
            block: 1.0,
            player_hp: 1.0,
            enemy_hp: 1.0,
            inaccuracy: 1.0,
            level: 1,
        }
    }
}

/// The fight around the melee AI this tick: the time, every fighter's feet
/// by index (for spacing around other attackers), the difficulty and quirks.
#[derive(Clone, Copy)]
pub struct Arena<'a> {
    pub now: i64,
    pub positions: &'a [Vec3],
    pub difficulty: Difficulty,
    pub quirks: Quirks,
}

/// What the AI does this tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct Output {
    /// Controls held, and those pressed afresh this tick.
    pub held: u32,
    pub pressed: u32,
    /// The body yaw to turn toward.
    pub face: Option<f32>,
    /// Start this attack fresh (forget the combo in progress).
    pub fresh_attack: bool,
    /// Throw the target with this throw type — a disarm, only with the
    /// victim's side for that gun (its variant bits; 0 any).
    pub throw: Option<u16>,
    pub throw_victim: u16,
}

/// Random rolls (`0..=0xFFFF`) kept for a decision: which technique, and
/// which reaction.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Seeds {
    pub(super) technique: u32,
    pub(super) reaction: u32,
}

/// Facts about a technique fixed for a given animation set.
#[derive(Clone, Debug, Default)]
pub(super) struct TechInfo {
    pub start: Option<MeleeState>,
    pub allow_transition: bool,
    pub dir: Option<Dir>,
    /// Damages (an attack or throw).
    pub damaging: bool,
    pub broken: bool,
    /// The first attack's clip.
    pub attack: Option<usize>,
    pub high: bool,
    pub low: bool,
    pub unblockable: bool,
    pub block_stun: bool,
    pub stagger: bool,
    pub ideal_range: f32,
    pub first_strike: u16,
    /// The first throw move.
    pub throw: Option<usize>,
    pub needs_slot: bool,
    /// The first attack drops a super shield (`ONcAnimFlag_DisableShield`).
    pub disables_shield: bool,
    /// It has a Barabbas wave (a kick from the crouch's start; the
    /// maneuver strikes like an attack).
    pub has_wave: bool,
}

/// Block stun longer than this makes an attack worth landing on a block.
const BLOCK_STUN_THRESHOLD: u16 = 15;
const CURRENT_TECHNIQUE_BONUS: f32 = 2.0;
const REPEAT_PENALTY: f32 = 0.4;
const ADJUST_DECAY: f32 = 0.6;
const MAX_ADJUST: f32 = 0.8;
const ADJUST_ABORTED: f32 = 1000.0;
const MAX_RUN_IN_TICKS: f32 = 120.0;
const SKIP_POSITIONING: f32 = 3.0;
const HIT_FIRST_WEIGHT: f32 = 0.3;
const CIRCLE_EDGE: f32 = 10.0 * PI / 180.0;
const THROW_RAMP: f32 = 30.0 * PI / 180.0;
const THROW_DIST_SAFETY: f32 = 0.9;
const MIN_TOLERANCE: f32 = 5.0;

/// A fighter's melee AI.
#[derive(Clone, Debug)]
pub struct Melee {
    pub profile: Rc<Profile>,
    pub target: usize,
    pub(super) info: Vec<TechInfo>,
    /// What `info` was planned with (its clips index these animations).
    pub(super) planned: Option<Rc<super::profile::Planning>>,
    pub(super) jumps: Jumps,
    pub(super) technique: Option<usize>,
    pub(super) move_index: usize,
    pub(super) committed: bool,
    threshold: f32,
    adjust: Vec<f32>,
    pub(super) delay_until: Vec<i64>,
    pub(super) seeds: Seeds,
    rng: u32,
    pub(super) mv: super::moves::MoveState,
    /// A position move has brought the technique's strike in range.
    pub(super) positioned: bool,
    /// Blocking the target's attack until its strikes are over.
    pub(super) blocking: Option<BlockHold>,
    /// The target attack we've judged (its attack count), whether we noticed
    /// it, may evade it, and the ticks until it would hit us.
    seen_attack: Option<u32>,
    react: bool,
    evade: bool,
    pub(super) ticks_to_hit: Option<u16>,
    /// Ticks lying dazed after a knockdown; whether this knockdown's daze ran.
    pub daze: u32,
    dazed_this_time: bool,
    daze_range: Span<u32>,
    no_technique: u32,
    pub(super) now: i64,
    /// Test hook: use this technique next (by name), if it can be used.
    pub force: Option<String>,
    /// This tick's look along the floor toward the target.
    ahead: Option<Probe>,
    difficulty: Difficulty,
    pub(super) quirks: Quirks,
    /// Its super shield is still charging: no super moves yet
    /// (`AI2rCombat_WaitingForShieldCharge`; Mutant Muro).
    pub shield_charging: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct BlockHold {
    pub attack: u32,
    pub last_strike: u16,
    pub keys: u32,
}

thread_local! {
    /// Mixed into every melee AI's seed (0: as the game seeds them): a
    /// scenario's `seed()`, so repeated fights differ (`arena/`).
    static SALT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Mixes `salt` into the seed of every melee AI made from now on.
pub fn salt(salt: u32) {
    SALT.with(|s| s.set(salt));
}

impl Melee {
    pub fn new(profile: Rc<Profile>, target: usize, daze_range: Span<u32>, seed: u32) -> Melee {
        let seed = seed ^ SALT.with(|s| s.get()).wrapping_mul(0x9E37_79B9);
        let n = profile.techniques.len();
        Melee {
            profile,
            target,
            info: Vec::new(),
            planned: None,
            jumps: Jumps::default(),
            technique: None,
            move_index: 0,
            committed: false,
            threshold: 0.0,
            adjust: vec![0.0; n],
            delay_until: vec![0; n],
            seeds: Seeds::default(),
            rng: seed.max(1),
            mv: Default::default(),
            positioned: false,
            blocking: None,
            seen_attack: None,
            react: false,
            evade: false,
            ticks_to_hit: None,
            daze: 0,
            dazed_this_time: false,
            daze_range,
            no_technique: 0,
            now: 0,
            force: None,
            ahead: None,
            difficulty: Difficulty::default(),
            quirks: Default::default(),
            shield_charging: false,
        }
    }

    pub(super) fn random(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    /// A roll in `[0, 100)`.
    fn percent(&mut self) -> f32 {
        (self.random() % 100) as f32
    }

    fn reroll(&mut self) {
        self.seeds = Seeds {
            technique: self.random() & 0xFFFF,
            reaction: self.random() & 0xFFFF,
        };
    }

    /// The animations its techniques were planned with (their clip
    /// indices are into these).
    pub(super) fn planned_coll<'a>(&'a self, me: &'a View) -> &'a AnimCollection {
        self.planned.as_deref().map_or(&me.motion.coll, |p| &p.coll)
    }

    /// The technique being run.
    pub(super) fn current(&self) -> Option<&Technique> {
        self.technique.map(|t| &self.profile.techniques[t])
    }

    /// One tick of melee for `me` against `target`.
    pub fn think(&mut self, me: &View, target: &View, fights: &mut Fights, arena: Arena) -> Output {
        self.now = arena.now;
        self.difficulty = arena.difficulty;
        self.quirks = arena.quirks;
        self.prepare(me);
        if !self.engaged(me, target, fights) || self.lies_dazed(me, fights) {
            return Output::default();
        }
        self.ahead = None;
        let mut out = Output {
            face: Some(bearing(me, target)),
            ..Output::default()
        };
        if self.holds_block(target, &mut out) {
            return out;
        }

        // Step the current move.
        let busy = !me.motion.current().attacks.is_empty()
            || me.motion.current().has_flag(flag::THROW_SOURCE)
            || me.airborne;
        let mut mid_move = false;
        if self.technique.is_some() {
            mid_move = super::moves::update(self, me, target, &mut out);
        }
        if busy {
            return out; // let the attack / throw / jump play out: no new decisions
        }
        if self.technique.is_some() && !mid_move {
            self.finish_technique();
        }

        // Notice the target's attack.
        let can_react = !mid_move || super::moves::can_evade(self, me);
        let try_react = can_react && self.judge_attack(me, target);
        if mid_move && !try_react {
            return out;
        }
        if self.choose_technique(me, target, fights, arena.positions, try_react) {
            self.react_now(me, target);
            if let Some(b) = self.blocking {
                out.held = b.keys;
                return out;
            }
        }
        if self.technique.is_none() {
            self.nothing_to_do(me, target, fights, &mut out);
            return out;
        }
        self.no_technique = 0;
        super::moves::start_if_needed(self, me, target, &mut out);
        out
    }

    /// Plans the techniques, once: with the profile's class
    /// (`AI2rMelee_PrepareForUse`), else the fighter's own.
    fn prepare(&mut self, me: &View) {
        if !self.info.is_empty() {
            return;
        }
        let plan = self.profile.plan.get().cloned().unwrap_or_else(|| {
            Rc::new(super::profile::Planning {
                coll: me.motion.coll.clone(),
                tuning: me.motion.tuning,
            })
        });
        self.info = self
            .profile
            .techniques
            .iter()
            .map(|t| tech_info(t, &plan.coll))
            .collect();
        self.jumps = Jumps::of(&plan.coll, plan.tuning);
        self.planned = Some(plan);
    }

    /// Whether it fights on: not while hit (or dead) — the plan is off —
    /// nor once the target is dead.
    fn engaged(&mut self, me: &View, target: &View, fights: &mut Fights) -> bool {
        if !me.alive || me.motion.dying || reaction::is_victim(me.motion.kind) {
            self.drop_technique();
            self.blocking = None;
            fights.release(me.index);
            return false;
        }
        if !target.alive {
            fights.leave(me.index);
            self.drop_technique();
            return false;
        }
        fights.join(me.index, target.index);
        true
    }

    /// Knocked down: it lies dazed a while (only counting while down).
    fn lies_dazed(&mut self, me: &View, fights: &mut Fights) -> bool {
        if !me.fallen() {
            self.dazed_this_time = false;
            return false;
        }
        if !self.dazed_this_time {
            self.dazed_this_time = true;
            let Span { min: lo, max: hi } = self.daze_range;
            self.daze = lo + self.random() % (hi - lo).max(1);
            fights.release(me.index);
        }
        if self.daze > 0 {
            self.daze -= 1;
            return true;
        }
        false
    }

    /// Holding a block until the attack's strikes are over.
    fn holds_block(&mut self, target: &View, out: &mut Output) -> bool {
        let Some(b) = self.blocking else {
            return false;
        };
        if attack_id(target) == Some(b.attack) && target.motion.frame <= b.last_strike {
            out.held = b.keys;
            return true;
        }
        self.blocking = None;
        false
    }

    /// Chooses what to do (unless committed to a technique). Whether it
    /// should still react to the incoming attack — not if it strikes first
    /// with a technique that lands before the hit.
    fn choose_technique(
        &mut self,
        me: &View,
        target: &View,
        fights: &mut Fights,
        positions: &[Vec3],
        mut try_react: bool,
    ) -> bool {
        let slot = fights.slot(me.index, self.now);
        if self.technique.is_some() && self.committed {
            return try_react;
        }
        match self.choose(me, target, slot, fights, positions) {
            Some(t) => {
                if self.technique != Some(t) {
                    self.start_technique(t, me, target, slot, fights);
                }
                let first = self.info[t].first_strike;
                if try_react
                    && self.info[t].damaging
                    && self.ticks_to_hit.is_some_and(|h| first < h)
                {
                    try_react = false;
                }
            }
            None if !try_react => self.drop_technique(),
            None => {}
        }
        try_react
    }

    /// No technique: get up if down; else walk at the target, if there's a
    /// clear way (else wait — finding a way round is the pathfinder's job).
    fn nothing_to_do(&mut self, me: &View, target: &View, fights: &mut Fights, out: &mut Output) {
        if me.fallen() {
            out.held = key::FORWARD; // get up
            return;
        }
        fights.release(me.index);
        self.no_technique += 1;
        if distance(me, target) > 8.0 {
            if let Some(dev) = steer(me, bearing(me, target)) {
                out.face = Some(bearing(me, target) + dev);
                out.held = key::FORWARD;
            }
        }
    }

    /// Ticks in a row it has found no technique to use.
    pub fn no_technique(&self) -> u32 {
        self.no_technique
    }
    pub fn reset_no_technique(&mut self) {
        self.no_technique = 0;
    }

    fn start_technique(
        &mut self,
        t: usize,
        _me: &View,
        _target: &View,
        _slot: bool,
        fights: &mut Fights,
    ) {
        eprintln!(
            "melee: fighter {} uses {:?}",
            _me.index, self.profile.techniques[t].name
        );
        self.technique = Some(t);
        self.move_index = 0;
        self.committed = false;
        self.positioned = false;
        self.mv = Default::default();
        if self.profile.techniques[t].kind == Kind::Action {
            self.adjust[t] += REPEAT_PENALTY;
        }
        if !self.info[t].needs_slot {
            fights.release(_me.index);
        }
    }

    pub(super) fn finish_technique(&mut self) {
        for a in &mut self.adjust {
            *a = if *a >= ADJUST_ABORTED {
                0.0
            } else {
                *a * ADJUST_DECAY
            };
        }
        self.technique = None;
        self.move_index = 0;
        self.committed = false;
        self.mv = Default::default();
    }

    /// Gives the technique up (it won't be picked again until another
    /// finishes).
    pub(super) fn abort(&mut self) {
        if let Some(t) = self.technique {
            if self.profile.techniques[t].kind == Kind::Action {
                self.adjust[t] = ADJUST_ABORTED;
            }
        }
        self.technique = None;
        self.move_index = 0;
        self.committed = false;
        self.mv = Default::default();
        self.reroll();
    }

    fn drop_technique(&mut self) {
        self.technique = None;
        self.move_index = 0;
        self.committed = false;
        self.mv = Default::default();
    }

    pub(super) fn next_move(&mut self) {
        self.move_index += 1;
        self.mv = Default::default();
        self.reroll();
    }

    /// Notices the target's attack once per attack clip; returns whether the
    /// AI should react this tick (it would be hit).
    fn judge_attack(&mut self, me: &View, target: &View) -> bool {
        let clip = target.motion.current();
        let Some(id) = attack_id(target) else {
            self.seen_attack = None;
            return false;
        };
        let last = clip
            .reach
            .as_ref()
            .and_then(|r| r.strikes.last())
            .map_or(0, |s| s.tick);
        if target.motion.frame > last {
            return false;
        }
        if self.seen_attack != Some(id) {
            self.seen_attack = Some(id);
            let p = &self.profile;
            let (notice, base, extra, threshold) = (
                p.notice_percent,
                p.dodge_base,
                p.dodge_additional,
                p.dodge_damage_threshold,
            );
            let damage = clip
                .attacks
                .iter()
                .map(|a| f32::from(a.damage))
                .fold(0.0, f32::max);
            self.react = self.percent() < notice * self.difficulty.notice;
            let dodge = base + extra * (damage / threshold.max(1.0)).min(1.0);
            self.evade = self.percent() < dodge * self.difficulty.dodge;
        }
        if !self.react {
            return false;
        }
        // Would it hit us, and when?
        let (rel, _) = relative(target, me);
        let vel = Quat::from_rotation_y(-target.facing)
            * me.predicted(self.quirks.colliding_velocity_slip());
        let attacker = Attacker {
            clip,
            tick: target.motion.frame,
            air: None,
            sphere: if target.player { 4.0 } else { 3.0 },
            quirks: self.quirks,
        };
        let victim = Target {
            pos: rel,
            velocity: vel,
            radius: me.full.radius,
            height: me.full.height,
            clip: Some(me.motion.current()),
            tick: me.motion.frame,
        };
        if !geometry::bounds(&attacker, &victim, false) {
            self.ticks_to_hit = None;
            return false;
        }
        match geometry::intersect(&attacker, &victim) {
            Ok(t) => {
                self.ticks_to_hit = Some(t);
                true
            }
            Err(_) => {
                self.ticks_to_hit = None;
                false
            }
        }
    }

    /// Reacting to an incoming hit: an evasion if allowed and one fits, else
    /// a block.
    fn react_now(&mut self, me: &View, target: &View) {
        let state = me.state();
        if self.evade {
            let mut choices: Vec<(usize, f32)> = Vec::new();
            for (i, t) in self.profile.of_kind(Kind::Reaction) {
                if self.delay_until[i] > self.now || self.info[i].start != Some(state) {
                    continue;
                }
                let Some(Move::Evade(e)) = t.moves.first() else {
                    continue;
                };
                let ev = &tables::EVADES[*e];
                let Some(clip) = me.motion.coll.lookup(
                    tables::ty(ev.anim),
                    me.motion.state,
                    me.motion.varient | var::FIGHT,
                ) else {
                    continue;
                };
                // Room to land where the evasion ends?
                let end = me.motion.coll.entries[clip]
                    .clip
                    .body
                    .last()
                    .map_or(Vec3::ZERO, |b| Vec3::new(b[0], 0.0, b[1]));
                let world = Quat::from_rotation_y(me.facing) * end;
                let fearless = self
                    .quirks
                    .fearless(t.fearless, self.info[i].start.map_or(0, |s| s as u8));
                let safe = if fearless || world.length() < 0.5 {
                    1.0
                } else {
                    movement_safety(me, world.normalize(), world.length())
                };
                if safe <= 0.0 {
                    continue;
                }
                choices.push((i, t.weight.max(0.0) * safe));
            }
            let total: f32 = choices.iter().map(|c| c.1).sum();
            if total > 0.0 {
                let mut r = total * (self.seeds.reaction as f32 / 65535.0) - 0.01;
                for (i, w) in choices {
                    r -= w;
                    if r <= 0.0 {
                        self.technique = Some(i);
                        self.move_index = 0;
                        self.committed = false;
                        self.mv = Default::default();
                        return;
                    }
                }
            }
        }
        // Block: stand against high attacks, crouch against low ones.
        let clip = target.motion.current();
        let flags = clip.attacks.iter().fold(0, |f, a| f | a.flags);
        let keys = if flags & strike::HIGH != 0 {
            0
        } else if flags & strike::LOW != 0 || state.blocks_crouching() {
            key::CROUCH
        } else {
            0
        };
        let last = clip
            .reach
            .as_ref()
            .and_then(|r| r.strikes.last())
            .map_or(0, |s| s.tick);
        self.blocking = attack_id(target).map(|attack| BlockHold {
            attack,
            last_strike: last,
            keys,
        });
        self.drop_technique();
    }

    /// Weighs the techniques of the pool we may use and picks one.
    fn choose(
        &mut self,
        me: &View,
        target: &View,
        slot: bool,
        fights: &Fights,
        positions: &[Vec3],
    ) -> Option<usize> {
        let kind = if slot { Kind::Action } else { Kind::Spacing };
        let state = me.state();
        self.ahead = Some(self.look_ahead(me, target));
        let mut weights: Vec<(usize, f32)> = Vec::new();
        let mut best_attack: f32 = 0.0;
        for (i, t) in self.profile.of_kind(kind) {
            let info = &self.info[i];
            if info.broken || self.adjust[i] >= ADJUST_ABORTED {
                continue;
            }
            if self.delay_until[i] > self.now && self.technique != Some(i) {
                continue;
            }
            let mut w = t.weight * (1.0 - self.adjust[i].min(MAX_ADJUST));
            w *= direction_weight(t, info, me, target);
            if w <= 0.0 {
                continue;
            }
            if info.start != Some(state) && !info.allow_transition {
                continue;
            }
            // A technique opening with a move from another state must be able
            // to get there (nothing leads into lying down, say).
            if let Some(s) = info.start {
                if s != state && path_cost(me, state, s).is_none() {
                    continue;
                }
            }
            w *= if kind == Kind::Action {
                self.weigh_action(t, info, me, target)
            } else {
                weigh_spacing(t, info, me, target, fights, positions)
            };
            if self.technique == Some(i) {
                w *= CURRENT_TECHNIQUE_BONUS;
            }
            if w > 0.0 {
                if info.damaging {
                    best_attack = best_attack.max(w);
                }
                weights.push((i, w));
            }
        }
        if let Some(name) = self.force.take() {
            if let Some(&(i, _)) = weights
                .iter()
                .find(|(i, _)| self.profile.techniques[*i].name == name)
            {
                return Some(i);
            }
            self.force = Some(name); // not usable yet: keep asking
        }
        // With a slot, never prefer a harmless technique over the best attack.
        if slot && !me.fallen() {
            if best_attack <= 0.0 {
                return None;
            }
            for (i, w) in &mut weights {
                if !self.info[*i].damaging {
                    *w = w.min(best_attack);
                }
            }
        }
        // Keep the current one while it scores above the bar it was picked at.
        if let Some(cur) = self.technique {
            if let Some(&(_, w)) = weights.iter().find(|(i, _)| *i == cur) {
                if w >= self.threshold {
                    return Some(cur);
                }
            }
        }
        let total: f32 = weights.iter().map(|w| w.1).sum();
        if total <= 0.0 {
            return None;
        }
        let r = total * (self.seeds.technique as f32 / 65535.0) - 0.01;
        let mut sum = 0.0;
        for (i, w) in weights {
            sum += w;
            if sum >= r {
                self.threshold = sum - r;
                return Some(i);
            }
        }
        None
    }

    /// An action's weight factor for the current situation.
    fn weigh_action(&self, t: &Technique, info: &TechInfo, me: &View, target: &View) -> f32 {
        let weigh = Weigh {
            brain: self,
            t,
            info,
            me,
            target,
        };
        weigh.factor().unwrap_or(0.0)
    }

    /// The floor toward the target, looked at once per tick.
    fn look_ahead(&self, me: &View, target: &View) -> Probe {
        if let Some(p) = self.ahead {
            return p;
        }
        let toward = target.feet - me.feet;
        let dir = Vec3::new(toward.x, 0.0, toward.z).normalize_or_zero();
        floor_probe(
            me,
            dir,
            distance(me, target) + DANGER_LOOKAHEAD,
            fall_danger(me),
        )
    }

    /// A throw move's range for our animation set.
    /// (A disarm: only throws whose victim side is for that gun.)
    pub(super) fn throw_range(&self, index: usize, me: &View) -> f32 {
        let th = &THROWS[index];
        let state = if th.running {
            MeleeState::Running
        } else {
            MeleeState::Standing
        };
        let needs = match th.disarm {
            tables::Disarm::Pistol => var::RIGHTY_PISTOL | var::LEFTY_PISTOL,
            tables::Disarm::Rifle => var::RIGHTY_RIFLE | var::LEFTY_RIFLE,
            tables::Disarm::No => 0,
        };
        let coll = &me.motion.coll;
        coll.all(tables::ty(th.anim), state.anim_state())
            .into_iter()
            .filter_map(|c| coll.entries[c].clip.throw)
            .filter(|t| {
                needs == 0
                    || coll
                        .all(t.target_anim_type, MeleeState::Standing.anim_state())
                        .into_iter()
                        .any(|v| coll.entries[v].clip.varient & needs != 0)
            })
            .map(|t| t.range)
            .fold(0.0, f32::max)
    }
}

/// Weighing one technique for the situation ([`Melee::weigh_action`]):
/// each step scales the factor, or rules the technique out (`None`).
struct Weigh<'a, 'v> {
    brain: &'a Melee,
    t: &'a Technique,
    info: &'a TechInfo,
    me: &'a View<'v>,
    target: &'a View<'v>,
}

/// A jump a position move makes: its kind and direction.
#[derive(Clone, Copy)]
struct Jump {
    kind: tables::JumpKind,
    dir: Dir,
}

/// What a technique's moves before its strike say: the run-in its
/// positioning allows, whether that positioning can be skipped (already in
/// its stance), and the jump it makes.
struct Lead {
    run_in: Option<RunIn>,
    skippable: bool,
    jump: Option<Jump>,
}

impl Weigh<'_, '_> {
    fn factor(&self) -> Option<f32> {
        let info = self.info;
        if self.t.moves.is_empty() || (info.disables_shield && self.brain.shield_charging) {
            return None;
        }
        let mut f = 1.0;
        if info.attack.is_some() {
            f *= self.against_block();
        }
        if let Some(ti) = info.throw {
            f *= self.throw_angle(ti)?;
        }
        let (f, lead) = self.lead_in(f)?;
        let Some(reach) = self.reach(&lead) else {
            return Some(f);
        };
        let (mut f, offset) = self.run_in(f, &lead, reach)?;
        if let Some(clip) = info.attack {
            f = self.attack_lands(f, &lead, offset, clip)?;
        }
        if info.throw.is_some() && info.attack.is_none() {
            // A throw that lands its victim over a drop is worth more.
            let beyond = distance(self.me, self.target) + 8.0;
            let ahead = self.brain.look_ahead(self.me, self.target);
            if ahead.ledge.is_some_and(|l| l <= beyond) {
                f *= self.brain.profile.weights.throw_into_danger;
            }
        }
        Some(f)
    }

    /// An attack against how the target can block it.
    fn against_block(&self) -> f32 {
        let (info, w) = (self.info, &self.brain.profile.weights);
        let Blocks {
            high: high_ok,
            low: low_ok,
        } = self.target.could_block;
        if !high_ok && !low_ok {
            w.not_blocking
        } else if (info.high && !high_ok) || (info.low && !low_ok) {
            w.wrong_stance
        } else if info.unblockable {
            w.unblockable
        } else if info.stagger {
            w.staggers
        } else if info.block_stun {
            w.block_stun
        } else {
            w.blocked
        }
    }

    /// A throw: the right side of the target (fading in past square to
    /// it), a victim that can be thrown so, and — a disarm — the gun.
    fn throw_angle(&self, ti: usize) -> Option<f32> {
        let (b, me, target) = (self.brain, self.me, self.target);
        let Move::Throw(index) = self.t.moves[ti] else {
            return None;
        };
        let th = &THROWS[index];
        // A disarm wants the target holding that kind of gun and our
        // hand empty. (Q22: as shipped a rifle disarm checks for a
        // pistol too — then gives up, the target having no rifle out.)
        let (pistol, rifle) = held_gun(target);
        let armed = held_gun(me) != (false, false);
        let rifle_wants = if b.quirks.rifle_disarm_wants_pistol() {
            pistol
        } else {
            rifle
        };
        match th.disarm {
            tables::Disarm::Pistol if !pistol || armed => return None,
            tables::Disarm::Rifle if !rifle_wants || armed => return None,
            _ => {}
        }
        let rel = wrap(target.facing - me.facing).abs();
        let behind = rel < PI / 2.0;
        if th.from_behind != behind {
            return None;
        }
        if th.victim_running && target.state() != MeleeState::Running {
            return None; // the tackle needs a running victim
        }
        if b.quirks.weigh_unthrowable()
            && (target.knockdown_resistant || target.motion.invulnerable())
        {
            return None;
        }
        Some(if behind {
            ((PI / 2.0 - rel) / THROW_RAMP).clamp(0.0, 1.0)
        } else {
            ((rel - PI / 2.0) / THROW_RAMP).clamp(0.0, 1.0)
        })
    }

    /// Walks the moves up to the first attack or throw: the stance changes
    /// positioning costs, and maneuvers that need the target in range.
    fn lead_in(&self, mut f: f32) -> Option<(f32, Lead)> {
        let (me, target) = (self.me, self.target);
        let mut lead = Lead {
            run_in: None,
            skippable: false,
            jump: None,
        };
        for m in &self.t.moves {
            match *m {
                Move::Position { index, run_in } => {
                    let p = &POSITIONS[index];
                    f *= transition_cost(me, p.states);
                    if p.jump == tables::JumpKind::Vertical
                        && target.feet.y - me.feet.y < STANDING_JUMP_HEIGHT
                    {
                        return None; // a jump straight up only for a target well above
                    }
                    if p.jump != tables::JumpKind::None {
                        lead.jump = Some(Jump {
                            kind: p.jump,
                            dir: p.dir,
                        });
                    }
                    let last = *p.states.last().unwrap_or(&MeleeState::Standing);
                    if me.state() == last && (!p.can_delay || run_in.is_none_or(|r| r.min < 1.0)) {
                        lead.skippable = true;
                    }
                    if p.can_delay {
                        lead.run_in = run_in;
                    }
                }
                Move::Maneuver(ManeuverMove { index, a, b, .. }) => {
                    if index == tables::maneuver::RANDOM_STOP {
                        break;
                    }
                    f *= self.maneuver_fits(index, a, b)?;
                }
                Move::Evade(_) => return None,
                Move::Attack(_) | Move::Throw(_) => break,
            }
        }
        Some((f, lead))
    }

    /// A maneuver's fit to where the target is (its `a`, `b` parameters):
    /// advancing needs room, retreating needs it close, circling needs it
    /// within the angles (fading at their edges).
    fn maneuver_fits(&self, index: usize, a: f32, b: f32) -> Option<f32> {
        let (me, target) = (self.me, self.target);
        let dist = distance(me, target);
        let mut f = 1.0;
        match index {
            tables::maneuver::ADVANCE => {
                let m = dist - a - b;
                if m < 0.0 {
                    return None;
                }
                if m < b {
                    f *= m / b;
                }
            }
            tables::maneuver::RETREAT => {
                let m = a + b - dist;
                if m < 0.0 {
                    return None;
                }
                if m < b {
                    f *= m / b;
                }
            }
            tables::maneuver::CIRCLE_LEFT | tables::maneuver::CIRCLE_RIGHT => {
                let rel = wrap(bearing(target, me) - target.facing);
                let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                if rel < lo || rel > hi {
                    return None;
                }
                let edge = (rel - lo).min(hi - rel);
                if edge < CIRCLE_EDGE {
                    f *= edge / CIRCLE_EDGE;
                }
            }
            // Within its reach only (and not while the shield it drops
            // charges: above).
            tables::maneuver::BARABBAS_WAVE if !self.info.has_wave || dist > a => {
                return None;
            }
            _ => {}
        }
        Some(f)
    }

    /// How far the strike reaches without running in: a jump covers the
    /// ground itself; a throw its range. None: neither an attack nor a
    /// throw — nothing more to weigh.
    fn reach(&self, lead: &Lead) -> Option<f32> {
        let jumps = self.brain.jumps;
        match (self.info.attack, self.info.throw) {
            (Some(_), _) => Some(match lead.jump {
                Some(Jump { kind, .. }) => jumps.vel(kind) * 0.5 * (jumps.min + jumps.max),
                None => self.info.ideal_range,
            }),
            (None, Some(ti)) => Some(match self.t.moves[ti] {
                Move::Throw(i) => self.brain.throw_range(i, self.me) * THROW_DIST_SAFETY,
                _ => 0.0,
            }),
            _ => None,
        }
    }

    /// How far there is to run in before striking (within the positioning's
    /// run-in, and not for too long); without a run-in, a throw must be in
    /// range and a jump not too close. The factor, and the run-in.
    fn run_in(&self, mut f: f32, lead: &Lead, reach: f32) -> Option<(f32, f32)> {
        let (b, info, me, target) = (self.brain, self.info, self.me, self.target);
        let target_dist = distance(me, target) - target.planning.radius;
        let mut offset = 0.0;
        if let Some(ri) = lead.run_in {
            if !lead.skippable && ri.min >= 1.0 && target_dist < ri.min {
                return None;
            }
            if target_dist < ri.min + ri.tolerance && ri.tolerance > 0.0 {
                f *= ((target_dist - ri.min) / ri.tolerance).clamp(0.0, 1.0);
            }
            let delay = target_dist
                - reach
                - (b.quirks.run_in_radius_times() - 1.0) * target.planning.radius;
            if !(lead.skippable && delay < -SKIP_POSITIONING) {
                let delay = delay.max(0.0);
                if delay > ri.max {
                    return None;
                }
                if delay > ri.max - ri.tolerance && ri.tolerance > 0.0 {
                    f *= (ri.max - delay) / ri.tolerance;
                }
                let speed = run_speed(me).max(0.1);
                if delay / speed > MAX_RUN_IN_TICKS {
                    return None;
                }
                offset = delay;
            }
        } else if info.throw.is_some()
            && info.attack.is_none()
            && target_dist > reach / THROW_DIST_SAFETY
        {
            return None;
        } else if let Some(Jump { kind, .. }) = lead.jump {
            // Too close to jump at.
            let jumps = b.jumps;
            if target_dist < 0.5 * jumps.vel(kind) * jumps.min + target.planning.radius {
                return None;
            }
        }
        Some((f, offset))
    }

    /// The attack itself must reach, turned toward the target, from
    /// `offset` further on; and the way there (and where the attack carries
    /// it) must be clear.
    fn attack_lands(&self, mut f: f32, lead: &Lead, offset: f32, clip: usize) -> Option<f32> {
        let (b, info, me, target) = (self.brain, self.info, self.me, self.target);
        let jumps = b.jumps;
        let dir = info.dir.and_then(Dir::offset);
        let turn = dir.map_or(0.0, |d| wrap(bearing(me, target) - (me.facing + d)));
        if me.state().can_turn_for_attack() {
            f *= turn.cos().abs();
        }
        if let Some(hit) = b.ticks_to_hit {
            if info.first_strike >= hit {
                f *= HIT_FIRST_WEIGHT;
            }
        }
        let c = &b.planned_coll(me).entries[clip].clip;
        let (rel, _) = relative_turned(me, target, turn);
        let mut vel = Quat::from_rotation_y(-(me.facing + turn))
            * target.predicted(b.quirks.colliding_velocity_slip());
        let along = dir.map_or(Vec3::Z, |d| Vec3::new(d.sin(), 0.0, d.cos()));
        let air = lead.jump.map(|Jump { kind, dir: jdir }| {
            if matches!(
                kind,
                tables::JumpKind::Standing | tables::JumpKind::Vertical
            ) {
                vel = Vec3::ZERO; // these don't lead a moving target
            }
            jumps.air(me, kind, jdir)
        });
        let attacker = Attacker {
            clip: c,
            tick: 0,
            air,
            sphere: 3.0,
            quirks: b.quirks,
        };
        let victim = Target {
            pos: rel - along * offset,
            velocity: vel,
            radius: target.planning.radius,
            height: target.planning.height,
            clip: Some(target.motion.current()),
            tick: target.motion.frame,
        };
        if !geometry::bounds(&attacker, &victim, true) {
            return None;
        }
        if !b
            .quirks
            .fearless(self.t.fearless, info.start.map_or(0, |s| s as u8))
        {
            let carry = c.body.last().map_or(0.0, |b| b[1].abs().max(b[0].abs()));
            let dist = match lead.jump {
                Some(Jump { kind, .. }) => jumps.vel(kind) * 0.5 * (jumps.min + jumps.max),
                None => offset + carry,
            };
            f *= safety(b.look_ahead(me, target), dist);
        }
        Some(f)
    }
}

/// Builds fighter `i`'s view, as seen by fighter `observer` (whether `i`
/// could block `observer`'s attacks).
pub fn view<'a>(
    fighters: &'a [Fighter],
    nav: Option<&'a Navigation>,
    env: &'a Env<'a>,
    i: usize,
    observer: usize,
) -> View<'a> {
    let f = &fighters[i];
    let feet = f.feet();
    let fallen = MeleeState::from_anim_state(f.motion.state) == MeleeState::Prone;
    // Core parts (pelvis, spine, chest, head, feet) — plus hands for an
    // incoming attack; planning our own, feet count only for height (unless
    // lying) and the radius is kept back to 0.75.
    const CORE: [usize; 6] = [
        part::PELVIS,
        part::SPINE,
        part::CHEST,
        part::HEAD,
        part::LEFT_FOOT,
        part::RIGHT_FOOT,
    ];
    const HANDS: [usize; 2] = [part::LEFT_HAND, part::RIGHT_HAND];
    let spheres = f.body_spheres();
    let cylinder = |parts: &[usize], feet_for_height_only: bool| {
        let (mut r, mut lo, mut hi) = (0.0f32, f32::MAX, f32::MIN);
        for &(part, c, rad) in spheres.iter().filter(|(p, _, _)| parts.contains(p)) {
            let is_foot = part == part::LEFT_FOOT || part == part::RIGHT_FOOT;
            if !(feet_for_height_only && is_foot) {
                let d = Vec3::new(c.x - feet.x, 0.0, c.z - feet.z).length();
                r = r.max(d + rad);
            }
            lo = lo.min(c.y - rad - feet.y);
            hi = hi.max(c.y + rad - feet.y);
        }
        if lo > hi {
            Cylinder {
                radius: 3.0,
                height: Span::new(0.0, 15.0),
            }
        } else {
            Cylinder {
                radius: r,
                height: Span::new(lo, hi),
            }
        }
    };
    let mut all: Vec<usize> = CORE.to_vec();
    all.extend(HANDS);
    let full = cylinder(&all, false);
    let own = cylinder(&CORE, !fallen);
    let could_block = {
        let o = &fighters[observer];
        let d = o.feet() - feet;
        let toward = angle::yaw_of(d);
        let facing_it = wrap(toward - f.facing.aim()).abs() <= 20.0f32.to_radians();
        match (f.motion.defensive() && facing_it, f.motion.block_clip()) {
            (true, Some(c)) => {
                let c = f.motion.clip_of(c);
                Blocks {
                    high: c.has_flag(flag::BLOCK_HIGH),
                    low: c.has_flag(flag::BLOCK_LOW),
                }
            }
            _ => Blocks {
                high: false,
                low: false,
            },
        }
    };
    View {
        index: i,
        feet,
        facing: f.facing.facing,
        velocity: f.velocity,
        colliding: f.collisions.any(),
        touching_character: f.collisions.characters > 0,
        motion: &f.motion,
        env,
        nav,
        obstructed: None,
        full,
        planning: Cylinder {
            radius: own.radius * 0.75,
            ..own
        },
        alive: f.alive() && !f.motion.dying,
        airborne: f.airborne(),
        could_block,
        knockdown_resistant: f.motion.tuning.knockdown_resistant,
        player: f.player,
    }
}

/// A class's jumping, for planning jump-ins: how long a jump lasts (ticks,
/// without and with holding jump the whole way) and how fast each kind of
/// jump travels.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Jumps {
    pub min: f32,
    pub max: f32,
    vel: [f32; 7],
    amount: f32,
    gravity: f32,
}

/// How much higher a target must be to jump straight up at it.
const STANDING_JUMP_HEIGHT: f32 = 7.0;

impl Jumps {
    fn of(coll: &AnimCollection, t: ClassTuning) -> Jumps {
        let g = t.jump_gravity.max(1e-3);
        let min = 2.0 * t.jump_amount / g;
        let max = min + 2.0 * t.jump_accel_amount * f32::from(t.num_jump_accel_frames) / g;
        // A running jump keeps the run's speed: the first tick of each run.
        let first = |anim: &str, state: MeleeState, axis: usize, sign: f32| {
            coll.lookup(tables::ty(anim), state.anim_state(), var::FIGHT)
                .and_then(|c| {
                    coll.entries[c]
                        .clip
                        .root_motion
                        .first()
                        .map(|m| m[axis] * sign)
                })
                .unwrap_or(0.0)
        };
        let mut vel = [0.0; 7];
        vel[3] = first("run", MeleeState::Running, 1, 1.0);
        vel[4] = first("runBackwards", MeleeState::RunningBack, 1, -1.0);
        vel[5] = first("runSidestepLeft", MeleeState::RunningLeft, 0, 1.0);
        vel[6] = first("runSidestepRight", MeleeState::RunningRight, 0, -1.0);
        // Any jump goes sideways at least half as fast as it goes up.
        for v in &mut vel[2..] {
            *v = v.max(0.5 * t.jump_amount);
        }
        Jumps {
            min,
            max,
            vel,
            amount: t.jump_amount,
            gravity: g,
        }
    }

    pub fn vel(&self, kind: tables::JumpKind) -> f32 {
        self.vel[kind as usize]
    }

    /// The flight to plan a jump attack with: our current motion plus the
    /// jump, at least the jump's speed along its direction.
    pub fn air(&self, me: &View, kind: tables::JumpKind, dir: Dir) -> geometry::Air {
        let mut v = me.motion.velocity_estimate();
        v.y = self.amount;
        if let Some(off) = dir.offset() {
            let d = Vec3::new(off.sin(), 0.0, off.cos());
            let along = v.dot(d);
            if along < self.vel(kind) {
                v += d * (self.vel(kind) - along);
            }
        }
        geometry::Air {
            velocity: v,
            gravity: self.gravity,
            expected_ticks: (0.5 * (self.min + self.max)).round() as u16,
        }
    }
}

/// Identifies the target's current attack clip (one per started attack).
pub(super) fn attack_id(target: &View) -> Option<u32> {
    let c = target.motion.current();
    (!c.attacks.is_empty() && !c.has_flag(flag::THROW_SOURCE))
        .then_some(target.motion.attacks_started)
}

/// World yaw from `a` to `b`.
pub(super) fn bearing(a: &View, b: &View) -> f32 {
    let d = b.feet - a.feet;
    angle::yaw_of(d)
}

pub(super) fn distance(a: &View, b: &View) -> f32 {
    let d = b.feet - a.feet;
    (d.x * d.x + d.z * d.z).sqrt()
}

/// `of`'s position and velocity in `from`'s frame.
pub(super) fn relative(from: &View, of: &View) -> (Vec3, Vec3) {
    relative_turned(from, of, 0.0)
}

/// As [`relative`], with `from`'s frame turned by `turn` (to point an attack
/// at `of`).
pub(super) fn relative_turned(from: &View, of: &View, turn: f32) -> (Vec3, Vec3) {
    let q = Quat::from_rotation_y(-(from.facing + turn));
    (q * (of.feet - from.feet), q * of.velocity)
}

/// The body's run-in speed (units per tick): the forward motion of the clip
/// a running body keeps playing.
fn run_speed(me: &View) -> f32 {
    let coll = &me.motion.coll;
    let running = MeleeState::Running;
    coll.lookup(
        tables::ty(running.delay_anim()),
        running.anim_state(),
        me.motion.varient | var::FIGHT,
    )
    .map(|c| {
        let rm = &coll.entries[c].clip.root_motion;
        rm.iter().map(|m| m[1]).sum::<f32>() / rm.len().max(1) as f32
    })
    .unwrap_or(1.0)
}

/// How well a technique's direction points at the target: full within 45°,
/// none past 60° (generous: 70°/110°), forward never below 0.35.
fn direction_weight(t: &Technique, info: &TechInfo, me: &View, target: &View) -> f32 {
    let Some(dir) = info.dir else { return 1.0 };
    let Some(off) = dir.offset() else { return 1.0 };
    let delta = wrap(bearing(me, target) - (me.facing + off)).abs();
    let (lo, hi) = if t.generous_direction {
        (70.0f32, 110.0f32)
    } else {
        (45.0, 60.0)
    };
    let (lo, hi) = (lo.to_radians(), hi.to_radians());
    let w = if delta <= lo {
        1.0
    } else if delta >= hi {
        0.0
    } else {
        (hi - delta) / (hi - lo)
    };
    if dir == Dir::Forward {
        w.max(0.35)
    } else {
        w
    }
}

/// A spacing technique's weight factor: harmless moves only; advance /
/// retreat toward a band; circle away from other attackers.
fn weigh_spacing(
    t: &Technique,
    info: &TechInfo,
    me: &View,
    target: &View,
    fights: &Fights,
    positions: &[Vec3],
) -> f32 {
    if info.needs_slot {
        return 0.0;
    }
    let dist = distance(me, target);
    let mut f = 1.0;
    for m in &t.moves {
        match *m {
            Move::Attack(_) | Move::Position { .. } | Move::Throw(_) => return 0.0,
            Move::Maneuver(ManeuverMove { index, a, b, .. }) => match index {
                tables::maneuver::ADVANCE => f *= ((dist - a) / b.max(MIN_TOLERANCE)).max(0.0),
                tables::maneuver::RETREAT => f *= ((a - dist) / b.max(MIN_TOLERANCE)).max(0.0),
                tables::maneuver::CIRCLE_LEFT | tables::maneuver::CIRCLE_RIGHT => {
                    f *= crowd(
                        index == tables::maneuver::CIRCLE_LEFT,
                        a,
                        me,
                        target,
                        fights,
                        positions,
                    );
                }
                tables::maneuver::RANDOM_STOP => break,
                tables::maneuver::BARABBAS_WAVE => return 0.0,
                _ => {}
            },
            Move::Evade(_) => {}
        }
    }
    f
}

/// Looks along the floor (walls, and ledges deeper than `drop`): through
/// the level's grids if it has them (their danger squares), else the
/// collision geometry.
pub(crate) fn floor_probe(me: &View, dir: Vec3, dist: f32, drop: f32) -> Probe {
    match me.nav {
        Some(nav) => nav.look(
            me.feet + Vec3::Y * 2.0,
            Vec2::new(dir.x, dir.z),
            dist,
            me.obstructed,
        ),
        None => {
            let radius = if me.player {
                chrphys::PLAYER_LEAF
            } else {
                chrphys::AI_LEAF
            };
            chrphys::probe(me.env, me.feet, radius, dir, dist, drop)
        }
    }
}

/// How far ahead the AI looks for danger, and the margin it wants from it.
const DANGER_LOOKAHEAD: f32 = 50.0;
const DANGER_SAFETY: f32 = 10.0;

/// A drop deep enough to hurt counts as danger.
pub(crate) fn fall_danger(me: &View) -> f32 {
    let d = me.motion.tuning.damage_start;
    if d > 0.0 {
        d
    } else {
        10.0
    }
}

/// Moving `dist` units along the floor in world direction `dir`: 0 if a wall
/// is in the way or the move would run into danger (a ledge), shading off
/// within 10 units of it, else 1.
pub(crate) fn movement_safety(me: &View, dir: Vec3, dist: f32) -> f32 {
    if dist <= 0.0 || dir == Vec3::ZERO {
        return 1.0;
    }
    safety(
        floor_probe(me, dir, dist.max(DANGER_LOOKAHEAD), fall_danger(me)),
        dist,
    )
}

/// The danger cost of moving `dist` along a probed way.
fn safety(probe: Probe, dist: f32) -> f32 {
    if dist <= 0.0 {
        return 1.0;
    }
    if probe.free < dist {
        return 0.0;
    }
    let danger = probe.ledge.unwrap_or(f32::MAX);
    let safety = danger - dist;
    if safety < 0.0 {
        0.0
    } else if safety < DANGER_SAFETY {
        safety / DANGER_SAFETY
    } else {
        1.0
    }
}

/// A clear direction to move in for a while: the wanted one, else up to four
/// steps of π/16 either side. Returns the deviation from `want` (radians).
pub(super) fn steer(me: &View, want: f32) -> Option<f32> {
    const STEP: f32 = PI / 16.0;
    const LOOK: f32 = 15.0;
    let ok = |dev: f32| {
        let a = want + dev;
        let p = floor_probe(me, Vec3::new(a.sin(), 0.0, a.cos()), LOOK, fall_danger(me));
        p.free >= LOOK && p.ledge.is_none()
    };
    std::iter::once(0.0)
        .chain((1..=4).flat_map(|i| [i as f32 * STEP, -(i as f32) * STEP]))
        .find(|&d| ok(d))
}

/// The cost of getting from `from` to `goal` through the transition graph
/// (the product of the steps' weights), if the body can.
pub(super) fn path_cost(me: &View, from: MeleeState, goal: MeleeState) -> Option<f32> {
    let mo = me.motion;
    let mut cur = from;
    let mut cost = 1.0;
    for _ in 0..4 {
        if cur == goal {
            return Some(cost);
        }
        let usable = |t: &&tables::Transition| {
            t.from == cur
                && t.anims.iter().any(|a| {
                    mo.coll
                        .lookup(tables::ty(a), cur.anim_state(), mo.varient | var::FIGHT)
                        .is_some()
                })
        };
        // Straight to the goal, or else via standing.
        let step = tables::TRANSITIONS
            .iter()
            .filter(usable)
            .find(|t| t.to.contains(&goal))
            .map(|t| (t.weight, goal))
            .or_else(|| {
                tables::TRANSITIONS
                    .iter()
                    .filter(usable)
                    .find(|t| t.to.contains(&MeleeState::Standing))
                    .map(|t| (t.weight, MeleeState::Standing))
            })?;
        cost *= step.0;
        if step.1 == cur {
            return None;
        }
        cur = step.1;
    }
    (cur == goal).then_some(cost)
}

/// The preference cost of getting from the current state through `states`
/// (the product of the transitions' weights; getting up is heavily avoided).
fn transition_cost(me: &View, states: &[MeleeState]) -> f32 {
    let mo = me.motion;
    let mut cur = me.state();
    let mut cost = 1.0;
    for &goal in states {
        let mut hops = 0;
        while cur != goal && hops < 4 {
            hops += 1;
            let step = tables::TRANSITIONS.iter().find(|t| {
                t.from == cur
                    && t.to.contains(&goal)
                    && t.anims.iter().any(|a| {
                        mo.coll
                            .lookup(tables::ty(a), cur.anim_state(), mo.varient | var::FIGHT)
                            .is_some()
                    })
            });
            match step {
                Some(t) => {
                    cost *= t.weight;
                    cur = goal;
                }
                None => return cost,
            }
        }
    }
    cost
}

/// Circling around the target: others ahead in the circling direction (at a
/// similar bearing) count against it, others behind for it.
fn crowd(
    left: bool,
    comfort: f32,
    me: &View,
    target: &View,
    fights: &Fights,
    positions: &[Vec3],
) -> f32 {
    const SAME_DISTANCE: f32 = 10.0;
    let ignore_far = 20.0f32.to_radians();
    let urgent = 30.0f32.to_radians();
    let from = |p: Vec3| {
        let d = p - target.feet;
        (angle::yaw_of(d), (d.x * d.x + d.z * d.z).sqrt())
    };
    let (mine, my_dist) = from(me.feet);
    // Circling left (sidestepping left while facing the target) lowers the
    // bearing from the target, so "ahead" is the lower side.
    let sign = if left { -1.0 } else { 1.0 };
    let mut sum = 0.0;
    for &o in fights.attackers(target.index) {
        let Some(&p) = positions.get(o) else { continue };
        if o == me.index {
            continue;
        }
        let (theirs, their_dist) = from(p);
        if their_dist > my_dist + SAME_DISTANCE && fights.holds_slot(o) {
            continue;
        }
        let rel = wrap(theirs - mine) * sign;
        if rel.abs() > comfort {
            continue;
        }
        let ignore = if (their_dist - my_dist).abs() <= SAME_DISTANCE {
            0.0
        } else {
            ignore_far
        };
        let pull = if rel.abs() <= urgent || comfort <= urgent {
            1.0
        } else {
            (comfort - rel.abs()) / (comfort - urgent)
        };
        if rel > ignore {
            sum -= pull;
        } else if rel < -ignore {
            sum += pull;
        }
    }
    (1.0 + sum).max(0.0)
}

impl TechInfo {
    /// The first attack: its clip, how it strikes (high, low,
    /// unblockable, stunning or staggering a block), and its reach.
    fn first_attack(&mut self, clip: usize, coll: &AnimCollection) {
        let c = &coll.entries[clip].clip;
        self.attack = Some(clip);
        let flags = c.attacks.iter().fold(0, |f, a| f | a.flags);
        self.high = flags & strike::HIGH != 0;
        self.low = flags & strike::LOW != 0;
        self.unblockable = flags & strike::UNBLOCKABLE != 0;
        self.disables_shield = c.has_flag(flag::DISABLE_SHIELD);
        self.block_stun = c
            .attacks
            .iter()
            .any(|a| a.block_stun > BLOCK_STUN_THRESHOLD);
        self.stagger = c.attacks.iter().any(|a| a.stagger > 0);
        if let Some(r) = &c.reach {
            self.ideal_range = r.max_distance - 0.5 * r.farthest.distance;
            self.first_strike = r.first.tick;
        }
    }

    /// A Barabbas wave maneuver: it strikes like an attack.
    fn wave(&mut self, man: &tables::Maneuver, coll: &AnimCollection) {
        let anim = tables::ty(man.anim);
        match coll.lookup(anim, man.from.anim_state(), var::FIGHT) {
            Some(clip) => {
                self.has_wave = true;
                self.damaging = true;
                self.needs_slot = true;
                self.disables_shield |= coll.entries[clip].clip.has_flag(flag::DISABLE_SHIELD);
            }
            None => self.broken = true,
        }
    }
}

/// What's fixed about a technique for `motion`'s animation set.
fn tech_info(t: &Technique, coll: &AnimCollection) -> TechInfo {
    let mut info = TechInfo::default();
    let rules = rules::fighting();
    for (mi, m) in t.moves.iter().enumerate() {
        match *m {
            Move::Attack(a) => {
                let am = &ATTACKS[a];
                if mi == 0 {
                    info.start = Some(am.from);
                }
                if info.dir.is_none() {
                    info.dir = Some(am.dir);
                }
                info.damaging = true;
                info.needs_slot = true;
                let anim = tables::ty(am.anim);
                if am.keys.is_none() && !rules.iter().any(|r| r.anim == anim) {
                    info.broken = true; // no way to ask for it (as in the original)
                }
                if info.attack.is_none() {
                    match coll.lookup(anim, am.from.anim_state(), var::FIGHT) {
                        Some(clip) => info.first_attack(clip, coll),
                        None => info.broken = true,
                    }
                }
            }
            Move::Position { index, .. } => {
                if mi == 0 {
                    info.allow_transition = true;
                }
                if info.dir.is_none() && POSITIONS[index].dir != Dir::None {
                    info.dir = Some(POSITIONS[index].dir);
                }
            }
            Move::Maneuver(ManeuverMove { index, .. }) => {
                if mi == 0 {
                    info.allow_transition = true;
                    let from = MANEUVERS[index].from;
                    info.start = (from != MeleeState::None).then_some(from);
                }
                // (The wave needs no attack or throw to be a technique:
                // `AI2cTechniqueComputedFlag_SpecialCaseMove`.)
                if index == tables::maneuver::BARABBAS_WAVE && !info.has_wave {
                    info.wave(&MANEUVERS[index], coll);
                }
            }
            Move::Evade(e) => {
                if mi == 0 {
                    info.start = Some(tables::EVADES[e].from);
                }
            }
            Move::Throw(i) => {
                if mi == 0 {
                    info.start = Some(if THROWS[i].running {
                        MeleeState::Running
                    } else {
                        MeleeState::Standing
                    });
                }
                info.damaging = true;
                info.needs_slot = true;
                if info.throw.is_none() {
                    info.throw = Some(mi);
                }
                if info.dir.is_none() {
                    info.dir = Some(Dir::Forward);
                }
            }
        }
    }
    if info.start.is_none() && !info.allow_transition {
        info.allow_transition = true;
    }
    info
}

/// Whether fighter `v` holds a pistol, a rifle, out (its animation variant:
/// the gun in its hand).
pub(super) fn held_gun(v: &View) -> (bool, bool) {
    let r = v.motion.varient;
    (
        r & (var::RIGHTY_PISTOL | var::LEFTY_PISTOL) != 0,
        r & (var::RIGHTY_RIFLE | var::LEFTY_RIFLE) != 0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Moving a way the floor probe found: nothing if a wall comes first,
    /// shading off within 10 of a ledge past the move, else full.
    #[test]
    fn a_move_is_as_safe_as_the_floor_ahead() {
        let p = |free: f32, ledge: Option<f32>| crate::world::chrphys::Probe { free, ledge };
        assert_eq!(safety(p(5.0, None), 8.0), 0.0, "a wall first");
        assert_eq!(safety(p(50.0, None), 8.0), 1.0, "clear");
        assert_eq!(
            safety(p(50.0, Some(13.0)), 8.0),
            0.5,
            "a ledge 5 past the move"
        );
        assert_eq!(safety(p(50.0, Some(6.0)), 8.0), 0.0, "over the edge");
        assert_eq!(safety(p(0.0, None), 0.0), 1.0, "no move");
    }
}
