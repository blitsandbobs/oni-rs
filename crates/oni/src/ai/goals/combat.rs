//! Combat: fighting an enemy (`AI2_Combat`) — taking it on, keeping track
//! of it, and the decision loop.

use std::cmp::Ordering;
use std::f32::consts::PI;

use glam::Vec3;

use super::dodge::Dodge;
use super::maneuver::{fan_with, AdvanceWay};
use super::Way;
use super::{Agent, Ctx, Flat, FreeGun, Goal, Look, MoveMode, COMBAT_PERIOD};
use crate::ai::level::CombatProfile;
use crate::ai::melee::brain::Melee;
use crate::ai::perception::{Contact, Priority, Stimulus, Strength};
use crate::ai::ranged::Targeting;
use crate::ai::Pace;
use crate::ai::Span;
use crate::angle;
use crate::anim::input::key;
use crate::world::vocal;

/// No technique for this long → advance for a while instead.
const MELEE_NO_TECHNIQUE: u32 = 30;
const TRY_ADVANCE: u32 = 90;

/// Target switching.
const SWITCH_CLOSER: f32 = 0.8;
const DONT_SWITCH_FARTHER: f32 = 3.5;

const SWITCH_IF_NOT_SHOT: u64 = 150;
const SWITCH_IF_NOT_PUNCHED: u64 = 90;

/// How near a route's advance stops (`AI2cManeuver_Advance_StopDist`).
const AI2_ADVANCE_STOP: f32 = 4.0;

/// Primary movements in combat, by precedence (ties go to the earlier).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Hold,
    Advance,
    Retreat,
    FindAlarm,
    Melee,
    GetUp,
    /// Going for a gun.
    Gun,
}

const GUN_REACH: f32 = 12.0;

/// Range bands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Band {
    None,
    Long,
    Medium,
    Short,
    MediumRetreat,
    LongRetreat,
}

impl Band {
    /// The band at `dist` for a profile — a retreat band if it was closer
    /// before (`prev`).
    pub(super) fn at(dist: f32, prev: Band, profile: &CombatProfile) -> Band {
        use Band::*;
        if dist < profile.short_range {
            Short
        } else if dist < profile.medium_range {
            if matches!(prev, Short | MediumRetreat | LongRetreat) {
                MediumRetreat
            } else {
                Medium
            }
        } else if matches!(prev, Short | MediumRetreat | LongRetreat | Medium) {
            LongRetreat
        } else {
            Long
        }
    }

    /// A retreat band's plain band.
    pub(super) fn base(self) -> Band {
        match self {
            Band::MediumRetreat => Band::Medium,
            Band::LongRetreat => Band::Long,
            b => b,
        }
    }
}

/// Fighting an enemy.
#[derive(Clone, Debug)]
pub struct Combat {
    pub target: usize,
    contact: u32,
    target_strength: Strength,
    pub melee: Option<Box<Melee>>,
    pub primary: Primary,
    pub(super) band: Band,
    pub(super) advance: Span<f32>,
    pub(crate) retreat: Span<f32>,
    pub(super) try_advance: u32,
    lost_contact: Option<u32>,
    pub(super) target_dead: bool,
    investigate: u32,
    taunt_enable: bool,
    pub(super) done_taunt: bool,
    last_hit: u64,
    pub(super) last_melee_hit: u64,
    pub(super) daze: Option<u32>,
    pub(super) advance_goal: Option<Vec3>,
    /// When its advance last found no route (it walks without one for 90
    /// ticks before asking again).
    pub(super) route_failed: Option<u64>,
    /// How the last advance check said to move (`AI2iManeuver_CheckAdvance`).
    pub(super) advance_way: Option<AdvanceWay>,
    /// The advance's and retreat's weights as last checked, and the clear
    /// way the retreat found (`primary_movement_modifier_weight`).
    pub(super) advance_weight: f32,
    pub(super) retreat_way: Option<Way>,
    /// Shooting: its aim on the target, whether it has a line of fire, and
    /// whether this is the first sight of this enemy (startle shots).
    pub(super) targeting: Option<Box<Targeting>>,
    pub(crate) have_los: bool,
    pub(super) first_sight: bool,
    /// How much too close for the gun the target is (0–1).
    pub(super) too_close: f32,
    /// Going for a gun: the one it is after, its roll of the class's chance
    /// (once a fight), and the guns it found it couldn't reach.
    pub(super) gun_target: Option<usize>,
    pub(super) gun_roll: Option<bool>,
    pub(super) unreachable: Vec<usize>,
    /// Picking it up on the run: its roll of the class's chance (once a
    /// gun), and whether it is doing so (`gun_running_pickup`).
    pub(super) running_roll: Option<bool>,
    pub(super) gun_running: bool,
    /// Decisions left of the melee its gun earned (the target is down).
    pub(super) weapon_melee: u32,
    /// What it is dodging, and the way to go now (weighted; none below a
    /// trace).
    pub(super) dodges: Vec<Dodge>,
    /// The strongest dodge's weight and the way it says not to go
    /// (`dodge_max_weight`, `dodge_avoid_angle`).
    pub(super) dodge_avoid: Option<Way>,
    pub(super) dodge: Option<DodgeWay>,
    /// A boss's own state.
    pub boss: crate::ai::bosses::Boss,
    /// How far it will look for a gun (a boss's; none: anywhere).
    pub gun_search: Option<Span<f32>>,
}

/// The way to dodge (a flat direction), and how strongly.
#[derive(Clone, Copy, Debug)]
pub struct DodgeWay {
    pub dir: Vec3,
    pub weight: f32,
}

/// Points a combat at a new target (its contact).
fn set_new_target(c: &mut Combat, contact: &Contact) {
    c.contact = contact.id;
    c.target_dead = false;
    c.target_strength = contact.strength;
    c.investigate = 0;
    c.done_taunt = false;
    c.taunt_enable = false;
    c.lost_contact = None;
    c.last_hit = 0;
    c.last_melee_hit = 0;
    if matches!(contact.stimulus, Stimulus::HitWeapon | Stimulus::HitMelee) {
        c.last_hit = contact.time;
        if contact.stimulus == Stimulus::HitMelee {
            c.last_melee_hit = contact.time;
        }
    }
    c.band = Band::None;
}

/// A range band's behaviour in the combat profile (long, medium, short,
/// medium retreat, long retreat).
pub(super) fn band_index(b: Band) -> usize {
    match b {
        Band::Long | Band::None => 0,
        Band::Medium => 1,
        Band::Short => 2,
        Band::MediumRetreat => 3,
        Band::LongRetreat => 4,
    }
}

impl Agent {
    pub(super) fn enter_combat(&mut self, who: usize, cx: &mut Ctx) {
        let Some(c) = cx.perception.about(who).cloned() else {
            return;
        };
        self.exit(cx);
        self.mode = MoveMode::ByAlert;
        let melee = cx
            .melee_profile
            .clone()
            .map(|p| Box::new(Melee::new(p, who, cx.daze, cx.me as u32 * 7919 + 1)));
        let mut combat = Combat {
            target: who,
            contact: c.id,
            target_strength: c.strength,
            melee,
            primary: Primary::Hold,
            band: Band::None,
            advance: Span::new(15.0, 20.0),
            retreat: Span::new(100.0, 1000.0),
            try_advance: 0,
            lost_contact: None,
            target_dead: false,
            investigate: 0,
            taunt_enable: false,
            done_taunt: false,
            last_hit: 0,
            last_melee_hit: 0,
            daze: None,
            advance_goal: None,
            route_failed: None,
            advance_way: None,
            advance_weight: 0.0,
            retreat_way: None,
            targeting: None,
            have_los: true,
            first_sight: true,
            too_close: 0.0,
            gun_target: None,
            running_roll: None,
            gun_running: false,
            gun_roll: None,
            unreachable: Vec::new(),
            weapon_melee: 0,
            dodges: Vec::new(),
            dodge_avoid: None,
            dodge: None,
            boss: Default::default(),
            gun_search: None,
        };
        set_new_target(&mut combat, &c);
        self.goal = Goal::Combat(Box::new(combat));
        eprintln!(
            "ai: {} → combat with {who} (profile {})",
            self.name, self.profile.name
        );
    }

    pub(crate) fn combat(&mut self) -> &mut Combat {
        match &mut self.goal {
            Goal::Combat(c) => c,
            _ => unreachable!("not fighting"),
        }
    }

    pub(crate) fn combat_ref(&self) -> Option<&Combat> {
        match &self.goal {
            Goal::Combat(c) => Some(c),
            _ => None,
        }
    }

    fn target_died(&mut self, cx: &mut Ctx) {
        // The original's search for another target always finds none (a
        // bug); fixed, it takes up the best other live threat.
        if !cx.quirks.no_new_target() {
            let me = cx.me;
            let target = self.combat().target;
            let other = cx
                .perception
                .contacts
                .iter()
                .find(|c| {
                    c.who.is_some_and(|w| {
                        w != target && w != me && cx.others.get(w).is_some_and(|o| o.alive)
                    }) && c.priority >= Priority::HostileNoThreat
                        && c.strength >= Strength::Strong
                })
                .cloned();
            if let Some(o) = other {
                let who = o.who.expect("someone");
                if o.strength == Strength::Definite {
                    let c = self.combat();
                    c.target = who;
                    if let Some(m) = c.melee.as_mut() {
                        m.target = who;
                    }
                    set_new_target(c, &o);
                } else {
                    self.exit(cx);
                    self.enter_pursuit(o.id, cx);
                }
                return;
            }
        }
        let investigate = self.class.investigate_body;
        let c = self.combat();
        c.target_dead = true;
        c.investigate = investigate;
        c.taunt_enable = c.primary == Primary::Melee;
        cx.fights.leave(cx.me);
        eprintln!("ai: {}: target dead", self.name);
    }

    /// News of a contact while fighting (`AI2iCombat_TargetKnowledgeChanged`
    /// and the combat's notifications): the target's knowledge fading
    /// (`degrade`), being hurt, or someone else it might switch to.
    pub(super) fn combat_knowledge(
        &mut self,
        id: u32,
        degrade: bool,
        event: Option<(Stimulus, i32)>,
        cx: &mut Ctx,
    ) {
        let Some(mut c) = cx.perception.contact(id).cloned() else {
            return;
        };
        // (What this news was, not what the contact last heard.)
        let damage = event.map_or(0, |e| e.1);
        if let Some((stimulus, _)) = event {
            c.stimulus = stimulus;
        }
        if degrade {
            self.target_fading(id, &c, cx);
            return;
        }
        let (target, contact) = (self.combat().target, self.combat().contact);
        if matches!(c.stimulus, Stimulus::HitWeapon | Stimulus::HitMelee) {
            self.hurt_in_combat(damage.max(0) as u32, cx);
            if c.who == Some(target) {
                let k = self.combat();
                k.last_hit = cx.now;
                if c.stimulus == Stimulus::HitMelee {
                    k.last_melee_hit = cx.now;
                }
            }
        }
        if id == contact {
            let k = self.combat();
            k.target_strength = c.strength;
            if c.strength == Strength::Definite {
                k.lost_contact = None;
            }
            return;
        }
        if let Some(who) = self.switch_to(&c, cx) {
            eprintln!("ai: {}: switches target {target} → {who}", self.name);
            let k = self.combat();
            k.target = who;
            if let Some(m) = k.melee.as_mut() {
                m.target = who;
            }
            cx.fights.leave(cx.me);
            set_new_target(k, &c);
        }
    }

    /// Its knowledge of the target fading: dead, out of sight (lost at once
    /// if invisible, else it pursues after the class's delay), or seen again.
    fn target_fading(&mut self, id: u32, c: &Contact, cx: &mut Ctx) {
        let (target, contact) = (self.combat().target, self.combat().contact);
        if c.who != Some(target) || id != contact {
            return;
        }
        if c.strength == Strength::Dead {
            if !self.combat().target_dead {
                self.target_died(cx);
            }
        } else if c.strength >= Strength::Definite {
            self.combat().lost_contact = None;
        } else if self.combat().target_strength == Strength::Definite {
            // Lost sight of an invisible one: lost at once.
            if cx.others.get(target).is_some_and(|o| o.invisible) {
                let k = self.combat();
                k.lost_contact = Some(0);
                k.target_strength = Strength::Strong;
                return;
            }
            // Lost sight of it: remember where it really is, and after a
            // while pursue.
            if let Some(o) = cx.others.get(target) {
                cx.perception.set_location(id, o.feet);
            }
            let delay = self.class.lost_contact;
            let k = self.combat();
            k.lost_contact = Some(delay);
            k.target_strength = Strength::Strong;
        }
    }

    /// Hurt while fighting: on the way to an alarm the fight goes on; a boss
    /// reacts (`AI2cCombatMessage_Hurt`).
    fn hurt_in_combat(&mut self, damage: u32, cx: &mut Ctx) {
        if self.fight_timer > 0 {
            self.fight_timer = self.profile.alarm.fight_ticks;
        }
        if self.boss_mode().is_some() {
            self.barabbas_hurt(damage, cx);
        } else if self.ninja_mode().is_some() {
            self.ninja_hurt(damage);
        } else if self.is_muro() {
            self.muro_hurt(damage);
        }
    }

    /// Someone else it knows of, alive and not a friend: whom to switch to —
    /// one that ranks ahead of the target, or as high and much closer, or
    /// that hurt it while the target hasn't for a while.
    fn switch_to(&mut self, c: &Contact, cx: &Ctx) -> Option<usize> {
        if c.priority == Priority::Friendly {
            return None;
        }
        let who = c
            .who
            .filter(|&w| cx.others.get(w).is_some_and(|o| o.alive))?;
        if who == cx.me {
            return None;
        }
        let mut change = false;
        if let Some(cur) = cx.perception.contact(self.combat().contact) {
            match cx.perception.compare(c, cur) {
                Ordering::Less => change = true, // ranks ahead
                Ordering::Greater => return None,
                Ordering::Equal => {}
            }
            if c.strength == Strength::Definite {
                let d_new = cx.feet.distance_squared(c.location);
                let d_old = cx.feet.distance_squared(cur.location);
                if d_new < SWITCH_CLOSER * SWITCH_CLOSER * d_old {
                    change = true;
                } else if d_new > DONT_SWITCH_FARTHER * DONT_SWITCH_FARTHER * d_old {
                    change = false;
                }
            }
        } else {
            change = true;
        }
        let last_hit = self.combat().last_hit;
        match c.stimulus {
            Stimulus::HitWeapon if c.time > last_hit + SWITCH_IF_NOT_SHOT => change = true,
            Stimulus::HitMelee if c.time > last_hit + SWITCH_IF_NOT_PUNCHED => change = true,
            _ => {}
        }
        change.then_some(who)
    }

    /// A tick of combat: keep track of the target, choose a primary movement
    /// every 5 ticks, carry it out, dodge, and shoot.
    pub(super) fn combat_update(&mut self, cx: &mut Ctx) {
        let Some((target, target_feet)) = self.check_target(cx) else {
            return;
        };
        if !self.boss_tick(cx) {
            return;
        }
        let fighting = if self.combat().target_dead {
            self.investigate_body(cx)
        } else {
            self.keep_track(target_feet, cx)
        };
        if !fighting || !self.alarm_or_fight(target_feet, cx) {
            return;
        }

        // Every 5 ticks: choose a primary movement.
        if (cx.me as u64 + cx.now).is_multiple_of(COMBAT_PERIOD) || self.combat().band == Band::None
        {
            self.choose_primary(target_feet, cx);
        }

        // Carry it out.
        let primary = self.combat().primary;
        if primary != Primary::Melee {
            cx.fights.leave(cx.me);
        }
        self.look_at_target(target, target_feet, cx);
        // (Secondary movement: the modifiers are made again each tick.)
        self.modifiers.clear();
        self.modifier_avoid = None;
        let pace = self.mode.pace(cx.alert(), true);
        match primary {
            Primary::Melee => {
                self.halt();
                let k = self.combat();
                if let Some(m) = k.melee.as_mut() {
                    if m.no_technique() >= MELEE_NO_TECHNIQUE {
                        m.reset_no_technique();
                        k.try_advance = TRY_ADVANCE;
                    }
                }
            }
            Primary::Advance => self.advance(target_feet, pace, cx),
            Primary::Retreat => {
                // Away along the clear way the check found (path halted).
                self.halt();
                if let Some(Way { yaw: way, weight }) = self.combat().retreat_way {
                    self.modifier(way, weight, pace);
                }
            }
            Primary::Hold => self.halt(),
            Primary::FindAlarm => self.halt(),
            Primary::GetUp => {
                self.halt();
                self.press |= key::FORWARD;
            }
            Primary::Gun => self.go_for_gun(cx),
        }
        if primary != Primary::Melee && primary != Primary::GetUp && !cx.fallen {
            self.apply_dodge(pace, cx);
        }
        // Knocked down, a boss reacts (`AI2cCombatMessage_Fallen`).
        if cx.fallen && self.boss_mode().is_some() {
            self.barabbas_fallen(cx);
        }
        if primary != Primary::Melee {
            self.count_daze(cx);
        }
        self.shoot(target, cx);
    }

    /// The target and where it stands — none if it left combat: its target
    /// died and it has nothing more to fight, or the body is gone (deleted,
    /// or a corpse now: nothing to look at).
    fn check_target(&mut self, cx: &mut Ctx) -> Option<(usize, Vec3)> {
        let target = self.combat().target;
        let alive = cx.others.get(target).is_some_and(|o| o.alive);
        if !self.combat().target_dead && !alive {
            self.target_died(cx);
            if !matches!(self.goal, Goal::Combat(_)) {
                return None;
            }
        }
        let target = self.combat().target;
        if self.combat().target_dead && cx.others.get(target).is_none_or(|o| o.gone) {
            self.return_to_job(true, true, cx);
            return None;
        }
        Some((target, cx.others.get(target).map_or(cx.feet, |o| o.feet)))
    }

    /// A boss's own tick: a super ninja's clips' news (false if a fall takes
    /// his update over), Mutant Muro's shield.
    fn boss_tick(&mut self, cx: &mut Ctx) -> bool {
        if self.ninja_mode().is_some() {
            self.ninja_tick(cx);
            if self.ninja_fell(cx) {
                return false;
            }
        }
        if self.is_muro() {
            self.muro_tick(cx);
            let charging = self.muro_shield_charging();
            if let Some(m) = self.combat().melee.as_mut() {
                m.shield_charging = charging;
            }
        }
        true
    }

    /// Its target dead: it looks at the body a while — maybe taunting over
    /// it — then goes back to its job (false then).
    fn investigate_body(&mut self, cx: &mut Ctx) -> bool {
        let (half, chance) = (self.class.investigate_body / 2, self.class.taunt_percent);
        let roll = self.rng.next() % 100;
        let standing = cx.standing;
        let k = self.combat();
        let mut taunt = false;
        if k.primary != Primary::Advance && k.investigate > 0 {
            k.investigate -= 1;
            if k.taunt_enable && !k.done_taunt && standing && k.investigate < half {
                k.done_taunt = true;
                k.taunt_enable = false;
                taunt = roll < chance;
                // In any case, its check-body line.
                cx.perception.vocals.push(vocal::CHECK_BODY);
            }
        }
        if taunt {
            eprintln!("ai: {}: taunts", self.name);
            self.press |= key::ACTION;
        }
        if self.combat().investigate == 0 {
            self.return_to_job(true, true, cx);
            return false;
        }
        true
    }

    /// In combat it knows where its target is; having lost it, it pursues
    /// (false then).
    fn keep_track(&mut self, target_feet: Vec3, cx: &mut Ctx) -> bool {
        let contact = self.combat().contact;
        cx.perception.set_location(contact, target_feet);
        // SHIPPED BALANCE (Q11, kept in both modes): losing sight of its
        // target arms the class's lost-contact delay, but a debug `if (1)`
        // in `AI2iCombat_CheckTarget` pursues on the very next tick
        // anyway. The game's fights — and the level 1 training's combat
        // demo, which stalls without it (#62) — rely on that.
        if self.combat().lost_contact.is_some() {
            self.exit(cx);
            self.enter_pursuit(contact, cx);
            return false;
        }
        true
    }

    /// Going for an alarm meanwhile: a target close enough keeps it
    /// fighting; one far enough off sends it back to the alarm (false then).
    fn alarm_or_fight(&mut self, target_feet: Vec3, cx: &mut Ctx) -> bool {
        if self.alarm_console.is_none() || self.combat().target_dead {
            return true;
        }
        let d = (target_feet - cx.feet).length();
        let a = self.profile.alarm;
        if d < a.chase_distance {
            self.fight_timer = a.fight_ticks;
        } else if d > a.ignore_distance {
            self.alarm_setup(None, cx);
            return false;
        }
        true
    }

    /// It looks at its target's middle (`AI2rMovement_LookAtCharacter`),
    /// but not while it lies dazed (`AI2cCombatMessage_Fallen`: it stops
    /// aiming) — else, eyes on the floor, it looks away from its target.
    fn look_at_target(&mut self, target: usize, target_feet: Vec3, cx: &Ctx) {
        let k = self.combat();
        let dazed = cx.fallen
            && (k.daze.is_some_and(|n| n > 0) || k.melee.as_ref().is_some_and(|m| m.daze > 0));
        self.look = match cx.others.get(target) {
            _ if dazed => Look::None,
            Some(o) => Look::At(o.pelvis),
            None => Look::At(target_feet),
        };
    }

    /// Advancing: along the way the check found clear, toward where the
    /// target is now — but not on into it before the next check — or by a
    /// route.
    fn advance(&mut self, target_feet: Vec3, pace: Pace, cx: &Ctx) {
        let dist = (target_feet - cx.feet).with_y_zero().length();
        let min = self.combat().advance.min;
        match self.combat().advance_way {
            Some(AdvanceWay::Steer(_)) if dist <= AI2_ADVANCE_STOP => self.halt(),
            Some(AdvanceWay::Steer(heading)) => {
                self.nav = None;
                self.dest = None;
                let weight = self.combat().advance_weight;
                self.modifier(heading, weight, pace);
            }
            _ => self.advance_move(target_feet, min.max(AI2_ADVANCE_STOP), cx),
        }
    }

    /// Going for a gun: rolling or sliding for it (no new clip, just aim at
    /// it, and take it when it is near), or walking to it and bending for
    /// it — one it can't reach it remembers, to find another.
    fn go_for_gun(&mut self, cx: &Ctx) {
        let k = self.combat();
        let gun = k
            .gun_target
            .and_then(|g| cx.guns.iter().find(|f| f.index == g))
            .copied();
        let flat_dist = |f: &FreeGun| f.at.with_y_zero().distance(cx.feet.with_y_zero());
        if k.gun_running && cx.body.can_pickup {
            self.halt();
            if let Some(f) = gun.filter(|f| flat_dist(f) < 16.0) {
                self.want_pickup = Some(f.index);
            }
            return;
        }
        match gun {
            Some(f) if flat_dist(&f) <= GUN_REACH => {
                self.halt();
                self.want_pickup = Some(f.index);
            }
            Some(f) => {
                if self.path_failed() {
                    let k = self.combat();
                    k.unreachable.push(f.index);
                    k.gun_target = None;
                } else if self.nav.is_none() || self.arrived(cx) {
                    self.go_to(f.at, 8.0, true, None, cx);
                }
            }
            None => self.halt(),
        }
    }

    /// Dodging (`AI2rManeuver_ApplyDodge`): a clear way near the dodge's,
    /// 20 out, ±8.75° at a time, at three times its weight; and the way not
    /// to go while it weighs over half. (Not in melee: the melee AI moves
    /// itself.)
    fn apply_dodge(&mut self, pace: Pace, cx: &Ctx) {
        let Some(DodgeWay {
            dir: heading,
            weight,
        }) = self.combat().dodge
        else {
            return;
        };
        let from = cx.feet + Vec3::Y * 2.0;
        let way = angle::yaw_of(heading);
        if let Some((h, _)) = fan_with(way, from, 20.0, (35.0 * PI / 180.0) / 4.0, 4, cx) {
            self.modifier(h, 3.0 * weight, pace);
        }
        if weight > 0.5 {
            self.modifier_avoid = self.combat().dodge_avoid.map(|a| a.yaw);
        }
    }

    /// Lying down outside melee: dazed a while, then get up.
    fn count_daze(&mut self, cx: &Ctx) {
        let Span { min: lo, max: hi } = cx.daze;
        let roll = lo + self.rng.next() % hi.saturating_sub(lo).max(1);
        let fallen = cx.fallen;
        let k = self.combat();
        k.daze = match (fallen, k.daze) {
            (false, _) => None,
            (true, None) => Some(roll),
            (true, Some(n)) => Some(n.saturating_sub(1)),
        };
    }
}
