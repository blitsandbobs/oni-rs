//! Shooting in combat: line of fire and pulling the trigger.

use glam::Vec3;

use super::combat::{band_index, Primary};
use super::scan::Rng;
use super::{Agent, Ctx, Goal, Job, SHOOT};
use crate::ai::ranged;
use crate::ai::ranged::Targeting;

/// Whether the gun in hand has a clear line of fire at the target
/// (`AI2iCombat_PerformLOS`): within its range, and through no wall and past
/// no friend (a cylinder round each) — a lobbed shot along its arc, in
/// sections 20 across (none that reaches: no line of fire).
pub(super) fn line_of_fire(target_feet: Vec3, cx: &Ctx) -> bool {
    let Some(g) = cx.gun else { return true };
    let from = g.matrix.w_axis.truncate();
    let Some(t) = cx.others.iter().find(|o| o.feet == target_feet) else {
        return true;
    };
    let to = t.pelvis;
    if g.ai.max_range > 0.0 && from.distance(to) > g.ai.max_range {
        return false;
    }
    let clear =
        |a: Vec3, d: Vec3| (cx.sight)(a, a + d, SHOOT) && no_friend_on(a, d, target_feet, cx);
    let Some(ranged::Ballistic { speed, gravity }) = g.ai.aim.ballistic else {
        return clear(from, to - from);
    };
    match ranged::arc_segments(from, to, speed, gravity * 98.0) {
        Some(segments) => segments.into_iter().all(|(a, d)| clear(a, d)),
        None => false, // out of reach
    }
}

/// Whether no friend stands across the segment from `from` along `d`
/// (`AI2iCombat_CheckLOS`: a vertical cylinder of radius 4 round each, up to
/// 8 over its head), the target aside.
fn no_friend_on(from: Vec3, d: Vec3, target_feet: Vec3, cx: &Ctx) -> bool {
    let flat = Vec3::new(d.x, 0.0, d.z);
    cx.others
        .iter()
        .enumerate()
        .filter(|(i, o)| *i != cx.me && o.alive && o.friend && o.feet != target_feet)
        .all(|(_, o)| {
            let rel = Vec3::new(from.x - o.feet.x, 0.0, from.z - o.feet.z);
            let a = flat.length_squared();
            if a < 1e-6 {
                return true;
            }
            let b = 2.0 * rel.dot(flat);
            let c = rel.length_squared() - 16.0;
            let disc = b * b - 4.0 * a * c;
            if disc < 0.0 {
                return true;
            }
            let s = (-b - disc.sqrt()) / (2.0 * a);
            if !(0.0..=1.0).contains(&s) {
                return true;
            }
            let y = from.y + d.y * s;
            !(o.feet.y..=o.feet.y + o.height + 8.0).contains(&y)
        })
}

impl Agent {
    /// The gun this tick: lead the target, aim
    /// the barrel (the shot's line through the aim point, with the skill's
    /// error), and hold the trigger while the gun points close enough.
    pub(super) fn shoot(&mut self, target: usize, cx: &mut Ctx) {
        self.aim = None;
        self.trigger = false;
        let behavior = {
            let band = self.combat().band;
            self.profile.behavior[band_index(band)].clone()
        };
        let Some(g) = cx.gun.filter(|g| g.usable) else {
            self.combat().targeting = None;
            return;
        };
        // A boss's own targeting: whether it aims, fires, and which trigger.
        let boss = self.barabbas_targeting();
        if boss.is_some_and(|b| !b.aim) {
            self.alt_fire = false;
            return;
        }
        let stops_firing = self.class.dodge_stops_firing;
        let k = self.combat();
        let melee_kind = matches!(
            behavior.as_str(),
            "melee" | "barabbasMelee" | "superNinjaMelee" | "mutantMuroMelee"
        );
        if k.target_dead || k.primary == Primary::Melee || melee_kind || cx.fallen {
            return;
        }
        let Some(t) = cx.others.get(target) else {
            return;
        };
        let (at, shoulder) = (t.pelvis, cx.pelvis);
        let first = std::mem::replace(&mut k.first_sight, false);
        // Its alternate fire aims by that fire's parameters and skill
        // (`AI2iCombat_UpdateTargeting` → `AI2rTargeting_ChangeWeapon`).
        let alternate = boss.is_some_and(|b| b.alternate);
        let (ai, skill) = match g.alternate {
            Some(alt) if alternate => (alt.ai, alt.skill),
            _ => (g.ai, g.skill),
        };
        let targeting = k.targeting.get_or_insert_with(|| {
            Box::new(Targeting::new(g.params, ai.aim, skill, first, at, shoulder))
        });
        if targeting.alternate != alternate {
            targeting.change_weapon(ai.aim, skill, alternate);
        }
        targeting.predict(at, shoulder);
        // (Staring, it looks with the gun lowered and never fires.)
        let shooting = behavior != "stare" && boss.is_none_or(|b| b.shoot);
        let dir = targeting.aim(shoulder, g.matrix, shooting);
        // (Backing off hard — or dodging, for a class whose dodges stop its
        // firing — it doesn't fire.)
        let dodging = k.dodge.is_some() && stops_firing;
        let backing = (k.primary == Primary::Retreat && k.too_close > 0.2) || dodging;
        // (A one-shot gun still chambering isn't pressed — before the boss
        // hears whether it fired, `AI2iCombat_Trigger`.)
        let fire = targeting.execute(shooting && k.have_los && !backing, g.matrix) && !g.must_wait;
        let speed = targeting.aim_speed;
        if shooting || boss.is_some() {
            self.aim = Some(dir);
        }
        self.aim_speed = speed;
        self.trigger = fire;
        // (A boss hears that it pulled the trigger, `AI2cCombatMessage_Fire`.)
        if let Some(b) = boss {
            self.alt_fire = b.alternate;
            self.barabbas_fired(&behavior, fire, b.alternate);
        }
    }

    /// A patrol's shoot-at-flag: aim at the spot and fire as targeting
    /// allows (no startle, nothing to lead), for the waypoint's time.
    pub(super) fn shoot_at_spot(&mut self, cx: &mut Ctx) {
        let shoulder = cx.pelvis;
        let p = self.patrol();
        let (Some(at), Some(g)) = (p.shoot_at, cx.gun.filter(|g| g.usable)) else {
            return;
        };
        if p.shooting == 0 {
            p.shot = None;
            return;
        }
        let t = p.shot.get_or_insert_with(|| {
            Box::new(Targeting::new(
                g.params, g.ai.aim, g.skill, false, at, shoulder,
            ))
        });
        t.predict(at, shoulder);
        let dir = t.aim(shoulder, g.matrix, true);
        let fire = t.execute(true, g.matrix);
        let (speed, spread) = (t.aim_speed, p.shoot_spread);
        self.aim = Some(dir);
        self.aim_speed = speed;
        self.trigger = fire;
        self.extra_spread = spread;
    }

    /// Its gun fired a shot: targeting moves on (new error, the pause).
    pub fn fired(&mut self) {
        let mut rng = std::mem::replace(&mut self.rng, Rng(1));
        if let Goal::Combat(k) = &mut self.goal {
            if let Some(t) = k.targeting.as_mut() {
                t.fired(&mut rng);
            }
        }
        let patrol = match (&mut self.goal, &mut self.job) {
            (Goal::Path(p), _) => Some(p),
            (_, Job::Patrol(p)) => Some(p),
            _ => None,
        };
        if let Some(t) = patrol.and_then(|p| p.shot.as_mut()) {
            t.fired(&mut rng);
        }
        self.rng = rng;
    }
}
