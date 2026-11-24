//! Each tick, turn a character's controls into animation requests.
//!
//! The decision runs in stages and stops at the first stage that settles
//! what the character does:
//!
//! 1. **React** — landing, a long fall, stuns, recovering from a stun.
//! 2. **Act** — sliding out of a run, strikes / rolls / the air flip, jumps.
//! 3. **Commit** — an action already queued is not overridden by movement.
//! 4. **Locomote** — run / walk / crouch-move, sidestep, crouch or stand up,
//!    turn in place, stop.
//! 5. **Settle** — keep flying while airborne, fidget when idle, else rest.
//!
//! Afterwards: a press that only queued something is dropped unless the clip
//! is about to end (so inputs buffer just before a clip finishes), holding
//! jump early in a jump adds lift, the fight-stance variant is upgraded, and
//! the body turns toward where the player wants to face.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use crate::anim::facing::{Facing, TURN_DEADZONE};
use crate::anim::input::{key, Buttons};
use crate::anim::motion::{Motion, Urge};
use crate::anim::reaction;
use crate::anim::rules::{self, Rule};
use crate::anim::skel::Character;
use crate::anim::types::{flag, st, ty, var};
use crate::quirks::Quirks;

/// Queued requests only stick this close (in frames) to the clip's end.
const BUFFER_FRAMES: u16 = 8;
/// Airborne ticks after which the character starts flailing.
const FLAIL_AFTER: u16 = 90;

/// What the decision knows besides the character itself.
pub struct Controls<'a> {
    pub buttons: &'a Buttons,
    pub quirks: Quirks,
    /// A player character (late attack presses allowed; turns only via turn clips
    /// while standing).
    pub player: bool,
    /// Movement restricted to walking (no attacks or jumps).
    pub restricted: bool,
    /// Maximum body turn this tick (radians).
    pub turn_cap: f32,
}

/// Runs one tick of decisions for `m`.
pub fn think(m: &mut Motion, ch: &Character, facing: &mut Facing, c: &Controls) {
    if m.lock_frames > 0 || m.corpse {
        return;
    }
    if m.dying {
        // The dead ignore their controls: let the death reaction play out,
        // then settle (lying down) on whatever the body is doing.
        if !reaction::is_victim(m.kind) {
            let none = Buttons::default();
            let still = Controls {
                buttons: &none,
                ..*c
            };
            Decide {
                m,
                ch,
                facing,
                c: &still,
            }
            .settle();
        }
        return;
    }
    Decide { m, ch, facing, c }.tick();
}

/// One character's decision this tick: its animation state, body, facing
/// and controls.
struct Decide<'a> {
    m: &'a mut Motion,
    ch: &'a Character,
    facing: &'a mut Facing,
    c: &'a Controls<'a>,
}

impl Decide<'_> {
    /// The stages in order, then what follows them (see the module doc).
    fn tick(&mut self) {
        self.m.expire_combo();
        if self.c.player {
            self.facing.set_modifier(0.0);
        }

        let (clip_before, queued_before) = (self.m.clip, self.m.queued);
        let _ = self.react() || self.act() || self.committed() || self.locomote() || self.settle();

        let m = &mut *self.m;
        // A request that merely queued is forgotten unless the clip ends soon.
        if m.clip == clip_before && m.frame + BUFFER_FRAMES + 1 < m.length() {
            m.queued = queued_before;
        }

        // Holding jump early in a jump carries the character higher.
        if m.air.frames > 0
            && self.c.buttons.holding(key::JUMP)
            && m.air.frames < m.tuning.num_jump_accel_frames
        {
            m.air.velocity.y += m.tuning.jump_accel_amount;
        }

        m.upgrade_varient(self.ch);
        self.steer();
    }

    /// Requests animation type `kind` (no late press); whether it resolved.
    fn ask(&mut self, urge: Urge, kind: u16) -> bool {
        self.m.request(self.ch, urge, false, kind).is_some()
    }

    /// Tries `list` in order; the first rule whose controls match and whose
    /// animation resolves wins. `fighting` looks moves up in the fight stance
    /// (and enters it when the clip found is a fight-stance one).
    fn play(&mut self, list: &[Rule], urge: Urge, fighting: bool) -> Option<usize> {
        let m = &mut *self.m;
        let saved = m.varient;
        if fighting {
            m.varient |= var::FIGHT;
        }
        let b = self.c.buttons;
        let mut got = None;
        for r in list {
            if !b.holding(r.hold) || !b.just_pressed(r.press) {
                continue;
            }
            if r.after != ty::NONE && m.last_attack != r.after {
                continue;
            }
            let late = fighting && r.late_ok && self.c.player;
            got = m.request(self.ch, urge, late, r.anim);
            if got.is_some() {
                break;
            }
        }
        m.varient = saved;
        if fighting {
            if let Some(clip) = got {
                if m.clip_of(clip).varient & var::FIGHT != 0 {
                    m.fight_mode();
                }
            }
        }
        got
    }

    /// [`Self::play`] the usual way (out of the fight stance, as appropriate):
    /// whether a rule played.
    fn plays(&mut self, list: &[Rule]) -> bool {
        self.play(list, Urge::Appropriate, false).is_some()
    }

    /// The clip the first matching rule would resolve to, without playing it.
    fn peek(&self, list: &[Rule]) -> Option<usize> {
        let (m, b) = (&*self.m, self.c.buttons);
        list.iter()
            .filter(|r| b.holding(r.hold) && b.just_pressed(r.press))
            .filter(|r| r.after == ty::NONE || m.last_attack == r.after)
            .find_map(|r| m.coll.lookup(r.anim, m.state, m.varient))
    }

    // --- 1. react ------------------------------------------------------------

    fn react(&mut self) -> bool {
        if self.m.please_land && self.land() {
            return true;
        }

        let air = self.m.air;
        if (air.lifted || air.frames > FLAIL_AFTER)
            && air.frames > 0
            && self.ask(Urge::Force, ty::FALLING_FLAIL)
        {
            return true;
        }

        if self.stunned() {
            return true;
        }

        matches!(
            self.m.kind,
            ty::STAGGER | ty::STAGGER_BEHIND | ty::STUN | ty::BLOCK
        ) && self.play(&rules::recover(), Urge::Force, false).is_some()
    }

    /// Lands, as the physics asked: a hard landing from the state the body
    /// is in, falling or flying, else a soft one. Whether one played.
    fn land(&mut self) -> bool {
        let mut found = false;
        if self.m.please_land_hard {
            let state = self.m.state;
            for s in [state, st::FALLING, st::FLYING] {
                self.m.state = s;
                if self.play(&rules::land(true), Urge::Force, false).is_some() {
                    found = true;
                    break;
                }
            }
            if !found {
                self.m.state = state;
            }
        }
        if !found {
            found = self.play(&rules::land(false), Urge::Force, false).is_some();
        }
        self.m.please_land = false;
        self.m.please_land_hard = false;
        found
    }

    /// Holds the character in its block / stun / stagger while those last.
    fn stunned(&mut self) -> bool {
        let mut held = false;
        if self.m.block_stun > 0 {
            self.m.fight_mode();
            held |= self.ask(Urge::Appropriate, ty::BLOCK);
        }
        if self.m.hit_stun > 0 {
            // Reeling from a hit: no control until the reaction clip ends.
            self.m.fight_mode();
            if reaction::is_victim(self.m.kind) && self.m.frame + 1 < self.m.length() {
                held = true;
            }
        }
        if self.m.dizzy_stun > 0 {
            self.m.fight_mode();
            let urge = match self.m.kind {
                ty::STUN => Urge::Queue,
                ty::STAGGER | ty::STAGGER_BEHIND if self.m.stagger_stun > 0 => Urge::Queue,
                _ => Urge::Force,
            };
            if self.ask(urge, ty::STUN) {
                held = true;
            } else {
                self.m.dizzy_stun = 0;
            }
        }
        if self.m.stagger_stun > 0 {
            self.m.fight_mode();
            // Only an ongoing stagger is extended (Q2 in docs/deviations.md).
            let kind = self.m.kind;
            let ok =
                matches!(kind, ty::STAGGER | ty::STAGGER_BEHIND) && self.ask(Urge::Queue, kind);
            if ok {
                held = true;
            } else {
                self.m.stagger_stun = 0;
            }
        }
        held
    }

    // --- 2. act --------------------------------------------------------------

    fn act(&mut self) -> bool {
        if self.c.restricted {
            return false;
        }
        if is_running(self.m.kind)
            && self
                .play(&rules::slide(), Urge::Appropriate, true)
                .is_some()
        {
            return true;
        }
        if self.c.buttons.pressed != 0
            && self
                .play(&rules::fighting(), Urge::Appropriate, true)
                .is_some()
        {
            return true;
        }
        self.jump() || self.plays(&rules::taunt())
    }

    fn jump(&mut self) -> bool {
        if !self.c.buttons.just_pressed(key::JUMP) {
            return false;
        }
        let q = self.c.quirks;
        let taking_off = [
            ty::JUMP_FORWARD,
            ty::JUMP_LEFT,
            q.jump_right(),
            ty::JUMP_BACKWARD,
            ty::JUMP,
        ];
        if taking_off.contains(&self.m.kind) {
            return false;
        }
        self.m.air.build = Some(self.m.velocity_estimate());
        let found = self.plays(&rules::jump(q));
        if !found {
            self.m.air.build = None;
        }
        found
    }

    // --- 3. commit -----------------------------------------------------------

    fn committed(&self) -> bool {
        is_committed(self.m.queued)
    }

    // --- 4. locomote ---------------------------------------------------------

    fn locomote(&mut self) -> bool {
        self.advance() || self.sidestep() || self.stance() || self.turn_in_place() || self.halt()
    }

    /// Moving forward or back (diagonally when a step key is held too).
    fn advance(&mut self) -> bool {
        let b = self.c.buttons;
        if b.held & (key::FORWARD | key::BACKWARD) == 0 || self.m.air.frames > 0 {
            return false;
        }
        let crouch = b.holding(key::CROUCH);
        let list = if self.c.restricted {
            if crouch {
                return false;
            }
            rules::move_restricted()
        } else if crouch {
            rules::move_crouched()
        } else {
            rules::move_upright()
        };

        if let Some(clip) = self.play(&list, Urge::Appropriate, false) {
            // Forward diagonals lean toward the step key; backward ones away.
            let lean = if b.holding(key::FORWARD) {
                FRAC_PI_4
            } else {
                -FRAC_PI_4
            };
            if self.c.player && takes_diagonal(self.m.clip_of(clip).anim_type) {
                if b.holding(key::STEP_RIGHT) {
                    self.facing.set_modifier(-lean);
                } else if b.holding(key::STEP_LEFT) {
                    self.facing.set_modifier(lean);
                }
            }
            return true;
        }
        // Knocked down: the get-up clips live in the fight stance.
        matches!(self.m.state, st::FALLEN_BACK | st::FALLEN_FRONT)
            && self.play(&list, Urge::Appropriate, true).is_some()
    }

    /// Stepping sideways — or, when the current stance has no sidestep that
    /// fits as well as its forward gait, running forward with the body
    /// turned 90°.
    fn sidestep(&mut self) -> bool {
        let b = self.c.buttons;
        let (left, right) = (b.holding(key::STEP_LEFT), b.holding(key::STEP_RIGHT));
        if !(left || right) || self.m.air.frames > 0 {
            return false;
        }
        let list = if self.c.restricted {
            rules::sidestep_walk(true)
        } else if b.holding(key::WALK) {
            rules::sidestep_walk(false)
        } else {
            rules::sidestep_run()
        };

        let mut side = self.peek(&list);
        if let Some(s) = side {
            if self.m.clip_of(s).varient == self.m.varient {
                if self.plays(&list) {
                    return true;
                }
                side = None;
            }
        }

        let mut moved = false;
        if let Some((clip, gait)) = self.turned_gait() {
            let m = &*self.m;
            let better = side.is_none_or(|s| m.clip_of(clip).varient > m.clip_of(s).varient);
            if better {
                moved = self.ask(Urge::Appropriate, gait);
            }
        }
        if !moved && side.is_some() {
            return self.plays(&list);
        }
        if moved && self.c.player && runs_turned(self.m.kind) {
            self.facing
                .set_modifier(if left { FRAC_PI_2 } else { -FRAC_PI_2 });
        }
        moved
    }

    /// The forward gait to run sideways in, turned, by stance preference:
    /// its clip and type (or its start's, when only that leads in from here).
    fn turned_gait(&self) -> Option<(usize, u16)> {
        let b = self.c.buttons;
        let (walk, crouch) = (b.holding(key::WALK), b.holding(key::CROUCH));
        let gaits: &[u16] = if self.c.restricted {
            &[ty::WALK]
        } else if walk && crouch {
            &[ty::CROUCH_WALK, ty::CROUCH_RUN, ty::WALK, ty::RUN]
        } else if crouch {
            &[ty::CROUCH_RUN, ty::CROUCH_WALK, ty::RUN, ty::WALK]
        } else if walk {
            &[ty::WALK, ty::RUN]
        } else {
            &[ty::RUN, ty::WALK]
        };
        let m = &*self.m;
        gaits.iter().find_map(|&g| {
            let direct = m.coll.lookup(g, m.state, m.varient).map(|clip| (clip, g));
            direct.or_else(|| {
                let s = start_of(g)?;
                m.coll.lookup(s, m.state, m.varient).map(|clip| (clip, s))
            })
        })
    }

    /// Crouching down or standing back up.
    fn stance(&mut self) -> bool {
        let crouch = self.c.buttons.holding(key::CROUCH);
        match self.m.state {
            st::STANDING if crouch => self.plays(&rules::duck()),
            st::CROUCH_START => self.plays(&rules::duck()) || self.plays(&rules::rise()),
            st::CROUCH if !crouch => self.plays(&rules::rise()),
            _ => false,
        }
    }

    /// A big enough gap between where the body faces and where the player
    /// wants it plays a step-turn; once started, the turn is followed
    /// through. A turn key turns the same way (lying down: rolling up).
    fn turn_in_place(&mut self) -> bool {
        let want = self.facing.desired_offset();
        let (key_left, key_right) = (
            self.c.buttons.holding(key::TURN_LEFT),
            self.c.buttons.holding(key::TURN_RIGHT),
        );
        let left = if key_left || key_right {
            key_left
        } else if want > TURN_DEADZONE || self.m.turn_left {
            true
        } else if want < -TURN_DEADZONE || self.m.turn_right {
            false
        } else {
            return false;
        };
        let found = self.plays(&rules::turn_in_place(left));
        if left {
            self.m.turn_left = true;
        } else {
            self.m.turn_right = true;
        }
        found
    }

    fn halt(&mut self) -> bool {
        is_moving(self.m.kind) && self.plays(&rules::stop())
    }

    // --- 5. settle -----------------------------------------------------------

    fn settle(&mut self) -> bool {
        let bad = self.m.bad_varient();
        let urge = if bad && !self.m.current().is_atomic(self.m.frame) {
            Urge::Force
        } else {
            Urge::Queue
        };

        if self.m.air.frames > 0 && is_ground_gait(self.m.kind) {
            self.m.fall_into_flight(self.ch, self.c.quirks);
            return false;
        }
        let jumping = matches!(
            self.m.kind,
            ty::FLY
                | ty::JUMP
                | ty::JUMP_FORWARD
                | ty::JUMP_BACKWARD
                | ty::JUMP_LEFT
                | ty::JUMP_RIGHT
        );
        if jumping && self.ask(Urge::Queue, ty::FLY) {
            return true;
        }
        if self.m.air.frames > 0 {
            if self.ask(Urge::Queue, ty::FLY) || self.ask(Urge::Queue, ty::FALLING_FLAIL) {
                return true;
            }
            self.m.fall_into_flight(self.ch, self.c.quirks);
            return false;
        }

        if self.m.idle_due() {
            let found = self.ask(urge, ty::IDLE);
            self.m.after_idle_request();
            if found {
                return true;
            }
        }

        // Cheap paths: already resting in the stance the controls ask for.
        if !bad {
            let m = &mut *self.m;
            let crouch = self.c.buttons.holding(key::CROUCH);
            if m.kind == ty::CROUCH && m.state == st::CROUCH && crouch {
                m.queued = ty::CROUCH;
                return true;
            }
            if m.kind == ty::STAND && m.state == st::STANDING && !crouch {
                m.queued = ty::STAND;
                return true;
            }
        }

        if self.play(&rules::settle(), urge, false).is_some()
            || self.play(&rules::settle(), urge, true).is_some()
        {
            return true;
        }
        self.m.force_stand(self.ch);
        false
    }

    // --- turning -------------------------------------------------------------

    /// Slews the body toward the desired facing by at most the turn cap.
    /// During a step-turn clip the body only turns in the direction the turn
    /// started.
    fn steer(&mut self) {
        let m = &mut *self.m;
        let cap = self.c.turn_cap;
        let want = self.facing.desired_offset();
        let (was_left, was_right) = (m.turn_left, m.turn_right);
        if want < -cap {
            m.turn_left = false;
        } else if want > cap {
            m.turn_right = false;
        } else {
            m.turn_left = false;
            m.turn_right = false;
        }

        let step_turn = matches!(
            m.kind,
            ty::CROUCH_TURN_LEFT
                | ty::CROUCH_TURN_RIGHT
                | ty::STANDING_TURN_LEFT
                | ty::STANDING_TURN_RIGHT
        );
        let (can_left, can_right) = if step_turn {
            (was_left, was_right)
        } else {
            let free = !cannot_turn(m, self.c.player);
            (free, free)
        };
        let amount = if want > 0.0 && can_left {
            want.min(cap)
        } else if want < 0.0 && can_right {
            want.max(-cap)
        } else {
            0.0
        };
        self.facing.rotate(amount);
    }
}

/// Whether the current clip keeps the body from turning on its own
/// (`ONrCharacter_IsUnableToTurn`; `player`: turned by its own controls,
/// not by the AI).
pub fn cannot_turn(m: &Motion, player: bool) -> bool {
    let by_kind = match m.kind {
        ty::STAND | ty::CROUCH => {
            // Players turn only through the step-turn clips while at rest.
            player
                || matches!(
                    m.state,
                    st::FALLEN_BACK
                        | st::FALLEN_FRONT
                        | st::SLIDING
                        | st::RUN_SLIDE
                        | st::RUN_BACK_SLIDE
                        | st::LIE_BACK
                )
        }
        ty::BLOCK | ty::PRONE => true,
        k => reaction::is_victim(k),
    };
    let c = m.current();
    by_kind || c.has_flag(flag::THROW_SOURCE) || c.has_flag(flag::THROW_TARGET)
}

// --- the clip families the stages test for -----------------------------------

/// Run-family clips a crouch press turns into a slide.
fn is_running(t: u16) -> bool {
    matches!(
        t,
        ty::RUN
            | ty::RUN_START
            | ty::RUN_BACKWARDS
            | ty::RUN_BACKWARDS_START
            | ty::RUN_SIDESTEP_LEFT
            | ty::RUN_SIDESTEP_LEFT_START
            | ty::RUN_SIDESTEP_RIGHT
            | ty::RUN_SIDESTEP_RIGHT_START
    )
}

/// Actions that, once queued, movement input must not replace.
fn is_committed(t: u16) -> bool {
    matches!(
        t,
        ty::SLIDE
            | ty::JUMP
            | ty::JUMP_FORWARD
            | ty::JUMP_BACKWARD
            | ty::JUMP_LEFT
            | ty::JUMP_RIGHT
            | ty::KICK
            | ty::PUNCH
            | ty::KICK_FORWARD
            | ty::KICK_LEFT
            | ty::KICK_RIGHT
            | ty::KICK_BACK
            | ty::KICK_LOW
            | ty::PUNCH_FORWARD
            | ty::PUNCH_LEFT
            | ty::PUNCH_RIGHT
            | ty::PUNCH_BACK
            | ty::PUNCH_LOW
            | ty::KICK2
            | ty::KICK3
            | ty::KICK3_FORWARD
            | ty::PUNCH2
            | ty::PUNCH3
            | ty::PUNCH4
            | ty::PPKKKK
            | ty::PPKKK
            | ty::PPKK
            | ty::PPK
            | ty::PKK
            | ty::PKP
            | ty::KPK
            | ty::KPP
            | ty::KKP
            | ty::PK
            | ty::KP
            | ty::RUN_KICK
            | ty::RUN_PUNCH
            | ty::RUN_BACK_PUNCH
            | ty::RUN_BACK_KICK
            | ty::SIDESTEP_LEFT_KICK
            | ty::SIDESTEP_LEFT_PUNCH
            | ty::SIDESTEP_RIGHT_KICK
            | ty::SIDESTEP_RIGHT_PUNCH
            | ty::LAND_DEAD
            | ty::TAUNT
            | ty::BLOWNUP
            | ty::BLOWNUP_BEHIND
            | ty::POWERUP
            | ty::MURO_THUNDERBOLT
            // The repeated strikes (PF_PF … KD_KD_KD).
            | 172..=191
            // The hit and knockdown reactions (Hit_Head … Knockdown_Crouch_Behind).
            | 76..=92
            // Thrown 1–17.
            | 96..=101
            | 114..=119
            | 128..=132
            // Pickups (from the floor, from mid height), holster, draw.
            | 157..=162
            | 227..=229
    )
}

/// Clips that let a held step key angle the run diagonally.
fn takes_diagonal(t: u16) -> bool {
    matches!(
        t,
        ty::WALK_BACKWARDS
            | ty::WALK_BACKWARDS_START
            | ty::RUN_BACKWARDS
            | ty::RUN_BACKWARDS_START
            | ty::RUN_SIDESTEP_LEFT_START
            | ty::RUN_SIDESTEP_RIGHT_START
            | ty::WALK
            | ty::WALK_START
            | ty::RUN
            | ty::RUN_START
            | ty::WALK_STOP
            | ty::RUN_STOP
    )
}

/// The start clip that leads into a gait loop, if any.
fn start_of(gait: u16) -> Option<u16> {
    match gait {
        ty::RUN => Some(ty::RUN_START),
        ty::RUN_BACKWARDS => Some(ty::RUN_BACKWARDS_START),
        ty::WALK => Some(ty::WALK_START),
        ty::WALK_BACKWARDS => Some(ty::WALK_BACKWARDS_START),
        _ => None,
    }
}

/// Gaits run sideways with the body turned (the facing then leans 90°).
fn runs_turned(t: u16) -> bool {
    matches!(
        t,
        ty::CROUCH_WALK
            | ty::CROUCH_RUN
            | ty::WALK
            | ty::RUN
            | ty::RUN_START
            | ty::WALK_START
            | ty::WALK_BACKWARDS_START
            | ty::RUN_BACKWARDS_START
    )
}

/// Locomotion clips that come to a stop when the move keys are released.
fn is_moving(t: u16) -> bool {
    matches!(
        t,
        ty::STANDING_TURN_LEFT
            | ty::STANDING_TURN_RIGHT
            | ty::RUN
            | ty::RUN_START
            | ty::RUN_BACKWARDS
            | ty::RUN_BACKWARDS_START
            | ty::RUN_SIDESTEP_LEFT
            | ty::RUN_SIDESTEP_LEFT_START
            | ty::RUN_SIDESTEP_RIGHT
            | ty::RUN_SIDESTEP_RIGHT_START
            | ty::WALK
            | ty::WALK_START
            | ty::WALK_BACKWARDS
            | ty::WALK_BACKWARDS_START
            | ty::WALK_SIDESTEP_LEFT
            | ty::WALK_SIDESTEP_RIGHT
            | ty::CROUCH_RUN
            | ty::CROUCH_RUN_BACKWARDS
            | ty::CROUCH_RUN_SIDESTEP_LEFT
            | ty::CROUCH_RUN_SIDESTEP_RIGHT
            | ty::CROUCH_WALK
            | ty::CROUCH_WALK_BACKWARDS
            | ty::CROUCH_WALK_SIDESTEP_LEFT
            | ty::CROUCH_WALK_SIDESTEP_RIGHT
    )
}

/// Ground-locomotion clips: being airborne in one means a ledge was walked off.
fn is_ground_gait(t: u16) -> bool {
    is_moving(t) && !matches!(t, ty::STANDING_TURN_LEFT | ty::STANDING_TURN_RIGHT)
        || matches!(t, ty::RUN_STOP | ty::WALK_STOP | ty::ONE_STEP_STOP)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `HandlePriorAction`'s list: reactions, throws, pickups, holster and
    /// draw, the repeated strikes, blown up — but not plain movement.
    #[test]
    fn committed_actions_match_the_original() {
        for t in [
            ty::HIT_HEAD,
            ty::KNOCKDOWN_CROUCH_BEHIND,
            96,
            132,
            157,
            162,
            172,
            191,
            227,
            229,
            ty::BLOWNUP_BEHIND,
        ] {
            assert!(is_committed(t), "{t}");
        }
        for t in [ty::STAND, ty::RUN, ty::RUN_START, ty::IDLE, 102, 192, 230] {
            assert!(!is_committed(t), "{t}");
        }
    }
}
