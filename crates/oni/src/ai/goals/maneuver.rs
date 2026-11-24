//! Combat movement (`AI2_Maneuver`): the primary movement and its advance.

use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Vec2, Vec3};

use super::combat::{band_index, Band, Primary};
use super::shoot::line_of_fire;
use super::AnimRequest;
use super::{Agent, Ctx, Flat, MoveMode, Way, COMBAT_PERIOD, SHOOT};
use crate::ai::bosses::pm::{ADVANCE, FIND_ALARM, GETUP, GUN, HOLD, MELEE, RETREAT};
use crate::ai::bosses::Boss;
use crate::ai::Span;
use crate::ai::{relative, Pace};
use crate::angle;
use crate::nav::Square;

/// Melee is only an option within this of the target.
const MELEE_RANGE: f32 = 80.0;

/// Recently punched by the target (for "fight back if punched").
const RECENTLY_HURT: u64 = 240;

/// Never advance closer than this.
/// Within this an advance has always closed in
/// (`AI2cManeuver_Advance_AbsoluteMinDist`).
const ADVANCE_MIN: f32 = 6.0;

/// Going for a gun: how far it looks, and how near it bends for it.
const GUN_SEARCH: f32 = 200.0;

/// The primary movements' weights, by `bosses::pm` index.
type Weights = [f32; 7];

/// The primary movement at each `bosses::pm` index.
const BY_WEIGHT_INDEX: [Primary; 7] = [
    Primary::Hold,
    Primary::Advance,
    Primary::Retreat,
    Primary::FindAlarm,
    Primary::Melee,
    Primary::GetUp,
    Primary::Gun,
];

/// The target, as the combat decision sizes it up: where it stands, and
/// how far that is on the level.
struct Foe {
    feet: Vec3,
    dist: f32,
}

/// How an advance moves: by a route through the rooms, or walking a heading
/// (the local move: straight at the target, or the clearest way near it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum AdvanceWay {
    Route,
    Steer(f32),
}

/// The local move's urgency by the worst square on it
/// (`AI2cManeuver_Primary_LocalWeights`: clear, near a wall, border 1, border 2,
/// semi-passable; the rest 0).
fn local_weight(sq: Square) -> f32 {
    use crate::nav::Square::*;
    match sq {
        Clear => 1.0,
        NearWall => 0.85,
        Border1 => 0.7,
        Border2 => 0.6,
        SemiPassable => 0.3,
        _ => 0.0,
    }
}

/// A local move along `heading`: its weight scaled by the worst square on
/// the way — taken only if it still outweighs the `second` choice.
fn steer(weight: f32, worst: Square, heading: f32, second: f32) -> (f32, Option<AdvanceWay>) {
    let weight = weight * local_weight(worst);
    if weight < second {
        (weight, None)
    } else {
        (weight, Some(AdvanceWay::Steer(heading)))
    }
}

/// The local path search toward `heading` (`AI2rFindLocalPath`): the
/// heading, then ±15°, ±30°, ±45°, ±60°, each probed 15 ahead stopping at
/// border 3 (3 squares of escape); the first that gets there, and its worst
/// square.
fn fan(heading: f32, from: Vec3, cx: &Ctx) -> Option<(f32, Square)> {
    fan_with(heading, from, 15.0, 15.0 * PI / 180.0, 4, cx)
}

/// [`fan`] probing `distance` ahead, `steps` tries of `step` either side.
pub(super) fn fan_with(
    heading: f32,
    from: Vec3,
    distance: f32,
    step: f32,
    steps: u32,
    cx: &Ctx,
) -> Option<(f32, Square)> {
    std::iter::once(0.0)
        .chain((1..=steps).flat_map(|k| [k as f32 * step, -(k as f32) * step]))
        .map(|off| heading + off)
        .find_map(|h| {
            let p = (cx.probe)(from, Vec2::new(h.sin(), h.cos()), distance, Square::Border3)?;
            p.stopped.is_none().then_some((h, p.worst))
        })
}

impl Agent {
    /// The advance's viability check (`AI2iManeuver_CheckAdvance`):
    /// its weight now — and how it moves,
    /// or None if it doesn't. `weight` is its weight so far, `second` the
    /// best other choice's.
    ///
    /// Within 50 it first probes straight at the target (stopping only at
    /// danger; an escape out of a bad area must have a clear line). Close in
    /// (urgency 0: within the advance's near distance) it stops when
    /// within 6, or the straight walk is good, or nothing blocks the line.
    /// Its weight takes the urgency (at least half); below the second
    /// choice, no. Then: a straight walk no worse than border 2 is taken;
    /// else a route through the rooms, unless it would be a simple one (the
    /// straight walk reached it, over rough ground) — then, as with no
    /// route, the first of the target's direction and ±15°…±60° clear for
    /// 15 short of border 3. The walk's worst square scales the weight
    /// (clear 1 … semi-passable 0.3); below the second choice, no.
    fn check_advance(
        &mut self,
        target: Vec3,
        dist: f32,
        weight: f32,
        second: f32,
        cx: &Ctx,
    ) -> (f32, Option<AdvanceWay>) {
        const LOCAL_TRY: f32 = 50.0;
        const ADVANCE_AVOID: f32 = 45.0 * PI / 180.0; // AI2cManeuver_Advance_AvoidAngle
        const DODGE_MIN_AVOID: f32 = 0.5; // AI2cDodge_MinimumAvoidWeight
        let Span { min, max } = self.combat().advance;
        let urgency = if dist > max {
            1.0
        } else if dist < min {
            0.0
        } else {
            (dist - min) / (max - min).max(1e-3)
        };
        let to = (target - cx.feet).with_y_zero();
        let heading = angle::yaw_of(to);
        // Dodging a hazard: no advancing toward it (within 45° of the way the
        // strongest dodge says not to go, at over half weight).
        if let Some(Way {
            weight: w,
            yaw: avoid,
        }) = self.combat().dodge_avoid
        {
            if w > DODGE_MIN_AVOID && relative(heading - avoid).abs() < ADVANCE_AVOID {
                return (0.0, None);
            }
        }
        let from = cx.feet + Vec3::Y * 2.0;
        // The way from the pelvis to the target's middle
        // (`AI2rManeuver_CheckBlockage`: characters skipped).
        let target_mid = target + Vec3::Y * (cx.pelvis.y - cx.feet.y);
        let blocked = || (cx.blockage)(target_mid);
        let straight = if dist < LOCAL_TRY {
            (cx.probe)(
                from,
                Vec2::new(heading.sin(), heading.cos()),
                dist,
                Square::Danger,
            )
        } else {
            None
        };
        let mut reached = straight.is_some_and(|p| p.stopped.is_none());
        if reached && straight.is_some_and(|p| p.escaped) {
            reached = !blocked();
        }
        let close_enough = if urgency > 0.0 {
            false
        } else if dist < ADVANCE_MIN || reached {
            true
        } else {
            !blocked()
        };
        if close_enough {
            return (0.0, None);
        }
        let weight = weight * urgency.max(0.5);
        if weight < second {
            return (0.0, None);
        }
        let worst = straight.map_or(Square::Impassable, |p| p.worst);
        if reached && worst < Square::Border3 {
            return steer(weight, worst, heading, second);
        }
        // A route — if there is one and it isn't simple.
        let simple = reached;
        if !simple && (cx.path_length)(cx.feet, target).is_some() {
            return (weight, Some(AdvanceWay::Route));
        }
        match fan(heading, from, cx) {
            Some((h, worst)) => steer(weight, worst, h, second),
            None => (0.0, None),
        }
    }

    /// The advance by a route (the check chose one): followed while it
    /// holds, a fresh one when the target has moved on. One the planner
    /// can't find (a door it can't open shuts the way) is known at once: it
    /// walks the clearest way toward the target instead
    /// (`AI2rFindLocalPath`) and asks again after 90 ticks.
    pub(super) fn advance_move(&mut self, target: Vec3, min: f32, cx: &Ctx) {
        const RETRY: u64 = 90;
        if self.path_failed() || self.nav.as_ref().is_some_and(|n| n.plan_failed) {
            self.combat().route_failed = Some(cx.now);
            self.nav = None;
            self.dest = None;
        }
        let may_route = self
            .combat()
            .route_failed
            .is_none_or(|t| cx.now >= t + RETRY);
        if may_route {
            let stale = self
                .combat()
                .advance_goal
                .is_none_or(|g| g.distance(target) > 10.0);
            if stale || self.nav.is_none() {
                self.combat().advance_goal = Some(target);
                self.combat().route_failed = None;
                self.go_to(target, min, true, None, cx);
            }
            return;
        }
        self.combat().advance_goal = None;
        let to = (target - cx.feet).with_y_zero();
        let pace = self.mode.pace(cx.alert(), true);
        let weight = self.combat().advance_weight;
        if let Some((h, _)) = fan(angle::yaw_of(to), cx.feet + Vec3::Y * 2.0, cx) {
            self.modifier(h, weight, pace);
        }
    }

    /// Adds a movement modifier (`AI2rMovement_MovementModifier`).
    pub(super) fn modifier(&mut self, way: f32, weight: f32, pace: Pace) {
        const MAX_MODIFIERS: usize = 8; // AI2cMovement_MaxModifiers
        if self.modifiers.len() < MAX_MODIFIERS && weight > 1e-3 {
            self.modifiers.push(Way { yaw: way, weight });
            self.modifier_pace = pace;
        }
    }

    /// Its movement modifiers this tick, the way not to go, and the pace.
    pub fn movement_modifiers(&self) -> (&[Way], Option<f32>, Pace) {
        (&self.modifiers, self.modifier_avoid, self.modifier_pace)
    }

    /// The combat layer's decision (every 5 ticks): the range band, the
    /// profile's behaviour for it, and the highest viable primary movement.
    pub(super) fn choose_primary(&mut self, target_feet: Vec3, cx: &mut Ctx) {
        let alarm = self.find_alarm(cx);
        let to = Foe {
            feet: target_feet,
            dist: (target_feet - cx.feet).with_y_zero().length(),
        };
        let locked = self.band_locked();
        let k = self.combat();
        k.try_advance = k.try_advance.saturating_sub(COMBAT_PERIOD as u32);
        let mut w = [0.0f32; 7];
        if k.target_dead {
            // Go and look at the body.
            w[ADVANCE] = 1.2;
            w[HOLD] = 0.8;
            k.advance = Span::new(12.0, 30.0);
        } else {
            self.weigh_primaries(&mut w, &to, locked, cx);
        }
        let pick = self.highest_viable(w, &to, alarm.is_some(), cx);
        // (Barabbas doesn't dodge.)
        if self.boss_mode().is_none() {
            self.find_dodges(cx);
        } else {
            let k = self.combat();
            k.dodges.clear();
            k.dodge = None;
            k.dodge_avoid = None;
        }
        if pick == Primary::FindAlarm {
            self.alarm_setup(alarm, cx);
            return;
        }
        self.switch_primary(pick, to.dist);
        self.maybe_run_for_gun(pick, cx);
    }

    /// Mutant Muro held in his thunderbolt keeps his band
    /// (`AI2cCombatMessage_SwitchBehavior`).
    fn band_locked(&mut self) -> bool {
        let band = self.combat().band;
        band != Band::None && self.muro_locked(&self.profile.behavior[band_index(band)])
    }

    /// The weights of the primary movements for the target's range band
    /// and the profile's behaviour there, a boss's own on top, then what
    /// the gun in hand asks for.
    fn weigh_primaries(&mut self, w: &mut Weights, to: &Foe, locked: bool, cx: &mut Ctx) {
        let profile = self.profile.clone();
        let k = self.combat();
        let prev = k.band;
        k.band = if locked {
            prev
        } else {
            Band::at(to.dist, prev, &profile)
        };
        let band = k.band;
        let behavior = profile.behavior[band_index(band)].as_str();
        let fight_back = match profile.melee_when.as_str() {
            "always" => true,
            "never" => false,
            "ifShortRange" => band.base() == Band::Short,
            "ifMediumRange" => matches!(band.base(), Band::Short | Band::Medium),
            "ifPunched" => k.last_melee_hit > 0 && cx.now < k.last_melee_hit + RECENTLY_HURT,
            _ => band.base() == Band::Short,
        };
        let armed = cx.gun.is_some_and(|g| g.usable);
        // (A behaviour that isn't a boss's: no boss state.)
        let boss = behavior.starts_with("barabbas")
            || behavior.starts_with("superNinja")
            || behavior.starts_with("mutantMuro");
        if !boss && !matches!(k.boss, Boss::None) {
            k.boss = Boss::None;
            self.mode = MoveMode::ByAlert;
        }
        if boss {
            // A boss's: its own mode machine (`ai/bosses.rs`).
            if behavior.starts_with("barabbas") {
                self.barabbas_primary(behavior, to.dist, w, cx);
            } else if behavior.starts_with("superNinja") {
                self.ninja_primary(behavior, to.dist, w, cx);
            } else {
                self.muro_primary(behavior, to.dist, w, cx);
            }
        } else {
            self.behavior_weights(w, behavior, armed, fight_back);
        }
        // (A boss may not mind being too close for its gun.)
        let ignores_too_close = self.boss_mode().is_some() && self.barabbas_ignores_too_close();
        let may_finish = armed && self.combat().melee.is_some() && profile.melee_when != "never";
        let finishing = self.finish_hand_to_hand(w, may_finish, cx);
        self.combat().too_close = 0.0;
        if armed && !finishing {
            self.keep_gun_distance(w, to.dist, fight_back, ignores_too_close, cx);
            self.close_in_for_line_of_fire(w, to, cx);
        }
        if cx.fallen && self.combat().daze == Some(0) {
            w[GETUP] = 1.5;
        }
    }

    /// A behaviour's weights (not a boss's).
    fn behavior_weights(&mut self, w: &mut Weights, behavior: &str, armed: bool, fight_back: bool) {
        let no_gun = self.profile.no_gun.clone();
        let k = self.combat();
        match behavior {
            "stare" => w[HOLD] = 1.0,
            "melee" => w[MELEE] = 1.0,
            "runForAlarm" => {
                w[FIND_ALARM] = 1.2;
                w[RETREAT] = 0.8;
            }
            // Shooting, armed: hold and fire, or charge while firing.
            "firingCharge" if armed => {
                w[ADVANCE] = 1.0;
                w[HOLD] = 0.2;
                k.advance = Span::new(20.0, 80.0);
            }
            _ if armed => w[HOLD] = 1.0,
            // Shooting behaviours, unarmed: fight back hand to hand if the
            // profile says so, else go for a gun — if the roll says so and
            // one is near — or the profile's no-gun option.
            _ if fight_back => w[MELEE] = 1.0,
            _ => {
                w[GUN] = 1.0;
                match no_gun.as_str() {
                    "retreat" => {
                        w[RETREAT] = 0.8;
                        k.retreat = Span::new(100.0, 1000.0);
                    }
                    "alarm" => {
                        w[FIND_ALARM] = 1.0;
                        w[MELEE] = 0.8;
                    }
                    _ => w[MELEE] = 0.8,
                }
            }
        }
    }

    /// Its gun put the target down: in to finish it hand to hand, for as
    /// long as the gun's melee assist lasts (earned only if `may`). True
    /// while it does.
    fn finish_hand_to_hand(&mut self, w: &mut Weights, may: bool, cx: &Ctx) -> bool {
        let k = self.combat();
        let t = cx.others.get(k.target);
        if let Some(g) = cx.gun.filter(|_| may) {
            let earned = t
                .is_some_and(|t| (g.stuns && (t.dizzy || t.fallen)) || (g.knocks_down && t.fallen));
            if earned && k.weapon_melee == 0 {
                k.weapon_melee = g.ai.melee_assist / COMBAT_PERIOD as u32;
            }
        }
        if k.weapon_melee == 0 {
            return false;
        }
        k.weapon_melee -= 1;
        w[MELEE] = 1.2;
        w[HOLD] = w[HOLD].max(0.2);
        k.have_los = true;
        true
    }

    /// Too close for the gun: back off — or, if it would fight back hand to
    /// hand, melee.
    fn keep_gun_distance(
        &mut self,
        w: &mut Weights,
        dist: f32,
        fight_back: bool,
        ignores_too_close: bool,
        cx: &Ctx,
    ) {
        let min_safe = cx.gun.map_or(0.0, |g| g.ai.min_safe_distance);
        if min_safe <= 0.0 || dist >= min_safe {
            return;
        }
        let k = self.combat();
        let tc = (1.5 * (1.0 - dist / min_safe)).min(1.0);
        k.too_close = tc;
        if tc >= 0.75 && !ignores_too_close {
            w[HOLD] *= 1.0 - tc;
            w[ADVANCE] *= 1.0 - tc;
            if fight_back {
                w[MELEE] = w[MELEE].max(tc);
            } else {
                w[RETREAT] = tc;
                k.retreat = Span::new(min_safe, 1.5 * min_safe);
            }
        }
    }

    /// A gun with no line of fire (or out of range): close in.
    fn close_in_for_line_of_fire(&mut self, w: &mut Weights, to: &Foe, cx: &Ctx) {
        let k = self.combat();
        k.have_los = line_of_fire(to.feet, cx);
        if !k.have_los && w[MELEE] < 1.0 {
            w[ADVANCE] = 1.2;
            w[HOLD] = 0.4;
            k.advance = Span::new(12.0, 30.0);
            if to.dist < 18.0 {
                w[MELEE] = w[MELEE].max(0.7);
            }
        }
    }

    /// The heaviest movement that holds up once checked: each in turn is
    /// checked once (which may lower its weight) until the heaviest is one
    /// already checked.
    fn highest_viable(&mut self, mut w: Weights, to: &Foe, has_alarm: bool, cx: &Ctx) -> Primary {
        let mut checked = [false; 7];
        let goes_for_guns = self.rng.next() % 100 < self.class.gun_pickup_percent;
        loop {
            // The first of the heaviest.
            let (best, &weight) =
                w.iter().enumerate().fold(
                    (0, &w[0]),
                    |(bi, bw), (i, v)| if *v > *bw { (i, v) } else { (bi, bw) },
                );
            if weight <= 0.0 {
                return Primary::Hold;
            }
            if checked[best] {
                return BY_WEIGHT_INDEX[best];
            }
            checked[best] = true;
            match best {
                ADVANCE => {
                    let second = w
                        .iter()
                        .enumerate()
                        .filter(|&(i, _)| i != ADVANCE)
                        .map(|(_, v)| *v)
                        .fold(0.0, f32::max);
                    let (weight, way) =
                        self.check_advance(to.feet, to.dist, w[ADVANCE], second, cx);
                    w[ADVANCE] = weight;
                    self.combat().advance_way = way;
                    self.combat().advance_weight = weight;
                }
                RETREAT => {
                    w[MELEE] = 0.0;
                    w[RETREAT] = self.check_retreat(w[RETREAT], to, cx);
                }
                FIND_ALARM if !has_alarm => w[FIND_ALARM] = 0.0,
                GUN => w[GUN] = self.check_gun(w[GUN], goes_for_guns, cx),
                MELEE => self.check_melee(&mut w, to, cx),
                _ => {}
            }
        }
    }

    /// A retreat's weight (`AI2iManeuver_CheckRetreat`): a clear way away from
    /// the target, ±22.5° at a time up to ±90°, 15 out; its urgency by
    /// distance and its ground scale the weight.
    fn check_retreat(&mut self, weight: f32, to: &Foe, cx: &Ctx) -> f32 {
        let Span { min, max } = self.combat().retreat;
        let away = angle::yaw_of((cx.feet - to.feet).with_y_zero());
        let way = fan_with(away, cx.feet + Vec3::Y * 2.0, 15.0, PI / 8.0, 4, cx);
        match way {
            Some((h, worst)) if to.dist < max => {
                let urgency = if to.dist <= min {
                    1.0
                } else {
                    1.0 - (to.dist - min) / (max - min)
                };
                let weight = weight * urgency * local_weight(worst);
                self.combat().retreat_way = Some(Way { yaw: h, weight });
                weight
            }
            _ => {
                self.combat().retreat_way = None;
                0.0
            }
        }
    }

    /// Going for a gun's weight: none unless it goes for guns this fight
    /// (rolled once) and one is near enough; less the further it is.
    fn check_gun(&mut self, weight: f32, roll: bool, cx: &Ctx) -> f32 {
        let k = self.combat();
        let goes = *k.gun_roll.get_or_insert(roll);
        let still = k
            .gun_target
            .and_then(|g| cx.guns.iter().find(|f| f.index == g))
            .filter(|f| f.usable);
        // (How far it looks: a boss's own radii, else these.)
        let Span {
            min: near,
            max: far,
        } = k.gun_search.take().unwrap_or(Span::new(30.0, GUN_SEARCH));
        let pick = still.or_else(|| {
            cx.guns
                .iter()
                .filter(|f| f.usable && !k.unreachable.contains(&f.index))
                .filter(|f| f.at.distance(cx.feet) <= far)
                .min_by(|a, b| a.at.distance(cx.feet).total_cmp(&b.at.distance(cx.feet)))
        });
        match pick.filter(|_| goes) {
            Some(f) => {
                k.gun_target = Some(f.index);
                let d = f.at.distance(cx.feet);
                weight * (1.0 - ((d - near) / (far - near)).max(0.0))
            }
            None => {
                k.gun_target = None;
                0.0
            }
        }
    }

    /// Melee needs a melee AI, the target in reach and in sight, and no
    /// advance it was told to try: else advance instead.
    fn check_melee(&mut self, w: &mut Weights, to: &Foe, cx: &Ctx) {
        let k = self.combat();
        let clear = (cx.sight)(cx.feet + Vec3::Y * 5.0, to.feet + Vec3::Y * 5.0, SHOOT);
        if k.melee.is_none() || to.dist > MELEE_RANGE || k.try_advance > 0 || !clear {
            w[MELEE] = 0.0;
            w[ADVANCE] = w[ADVANCE].max(1.0);
            k.advance = Span::new(15.0, 20.0);
            w[HOLD] = w[HOLD].max(0.2);
        }
    }

    /// Takes up the chosen primary movement.
    fn switch_primary(&mut self, pick: Primary, dist: f32) {
        let name = self.name.clone();
        let k = self.combat();
        if pick != k.primary {
            eprintln!(
                "ai: {name}: combat {:?} → {pick:?} (at {dist:.0})",
                k.primary
            );
            k.primary = pick;
            k.advance_goal = None;
        }
    }

    /// Going for a gun: maybe on the run (its chance rolled once a gun).
    fn maybe_run_for_gun(&mut self, pick: Primary, cx: &Ctx) {
        if pick == Primary::Gun && self.combat().gun_target.is_some() {
            if self.combat().running_roll.is_none() {
                let roll = self.rng.next() % 100 < self.class.gun_running_pickup_percent;
                self.combat().running_roll = Some(roll);
            }
            let running = self.combat().running_roll == Some(true) && self.try_running_pickup(cx);
            self.combat().gun_running = running;
        } else {
            let k = self.combat();
            k.running_roll = None;
            k.gun_running = false;
        }
    }

    /// A gun picked up on the run (`AI2rManeuver_TryRunningGunPickup`):
    /// already in a clip that picks up, it takes the gun within 16; standing,
    /// with the gun 5–70 off on the level (within 5 up or down) and straight
    /// ahead, behind or to a side (within 20°), it starts the roll or slide
    /// that way that can pick up — once the move would carry it 10 past the
    /// gun and the way is clear. True while this is how it goes for it.
    fn try_running_pickup(&mut self, cx: &Ctx) -> bool {
        const MIN: f32 = 5.0;
        const MAX: f32 = 70.0;
        const OVERSHOOT: f32 = 10.0;
        const VERTICAL: f32 = 5.0;
        const DELTA: f32 = 20.0 * PI / 180.0;
        const RADIUS: f32 = 16.0;
        let Some(gun) = self
            .combat()
            .gun_target
            .and_then(|g| cx.guns.iter().find(|f| f.index == g))
            .copied()
        else {
            return false;
        };
        let b = cx.body;
        let d = gun.at - cx.feet;
        let dist = d.with_y_zero().length();
        if !b.inactive_upright {
            if b.picking_up || !b.can_pickup {
                return false;
            }
            if dist < RADIUS {
                self.want_pickup = Some(gun.index);
            }
            return true;
        }
        if d.y.abs() > VERTICAL || !(MIN..=MAX).contains(&dist) {
            return false;
        }
        let angle = angle::yaw_of(d);
        let rel = (angle - cx.facing + PI).rem_euclid(2.0 * PI) - PI;
        let way = if rel.abs() < DELTA {
            0
        } else if (rel - FRAC_PI_2).abs() < DELTA {
            2
        } else if (rel + FRAC_PI_2).abs() < DELTA {
            3
        } else if rel.abs() > PI - DELTA {
            1
        } else {
            return false;
        };
        let Some((kind, end)) = (cx.escape)(way) else {
            return false;
        };
        // The way must be clear.
        let flat = end.with_y_zero();
        let clear = match (flat.try_normalize(), self.nav.is_some()) {
            (Some(dir), true) => (cx.probe)(
                cx.feet,
                Vec2::new(dir.x, dir.z),
                flat.length(),
                Square::Border3,
            )
            .is_some_and(|p| p.stopped.is_none()),
            _ => true,
        };
        if !clear {
            return false;
        }
        // Not far enough yet: keep going for it, it will be.
        let along = angle.sin() * end.x + angle.cos() * end.z;
        if along < dist + OVERSHOOT {
            return true;
        }
        eprintln!("ai: {}: running pickup", self.name);
        self.anim_request = Some(AnimRequest { kind, force: true });
        // (Its own empty gun goes.)
        self.drop_gun = true;
        true
    }
}
