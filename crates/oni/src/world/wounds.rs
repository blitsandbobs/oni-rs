//! A fighter's wound log, kept only when a scenario asks for it
//! (`log_wounds`): every blow, shot, throw and fall it takes, who from and
//! from which side — how the arena tells what beats Konoko.

use glam::Vec3;

use crate::ai::melee::tables::MeleeState;
use crate::ai::yaw_toward;
use crate::anim::reaction;
use crate::anim::types::st;

use super::fighter::Fighter;

/// How a wound was dealt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Blow,
    /// A blow it blocked (no damage, or a special's half through the guard).
    Blocked,
    Shot,
    Throw,
    Fall,
}

impl How {
    pub fn name(self) -> &'static str {
        match self {
            How::Blow => "blow",
            How::Blocked => "blocked",
            How::Shot => "shot",
            How::Throw => "throw",
            How::Fall => "fall",
        }
    }
}

/// One wound.
#[derive(Clone, Copy, Debug)]
pub struct Wound {
    pub by: Option<usize>,
    pub damage: i32,
    pub how: How,
    /// Where the attacker stood, from where it faced (degrees; 0 ahead,
    /// ±180 behind, positive to its left); none without an attacker.
    pub bearing: Option<f32>,
    /// It was in an attack of its own, not yet past its last damage frame.
    pub striking: bool,
    /// It was on the floor.
    pub floored: bool,
    /// What it was doing: "floored", "reeling" (stunned or in a hit
    /// reaction), "throwing", "striking", "air", "running", "crouching",
    /// "standing" or "other".
    pub doing: &'static str,
    /// A blow it didn't block: why it couldn't ("unblockable", "stunned",
    /// "busy" — not still nor backing off —, "facing" away, "height").
    pub why: Option<&'static str>,
    /// The clip it was playing (its index in its collection).
    pub clip: usize,
}

impl Fighter {
    /// Notes a wound, if its log is kept: `by` the attacker, `from` where
    /// it stands. Call before the hit changes its state.
    pub fn note_wound(
        &mut self,
        by: Option<usize>,
        from: Option<Vec3>,
        damage: i32,
        how: How,
    ) -> Option<&mut Wound> {
        self.wounds.as_ref()?;
        let feet = self.feet();
        let aim = self.facing.aim();
        let bearing = from.map(|at| crate::angle::wrap_pi(yaw_toward(feet, at) - aim).to_degrees());
        let m = &self.motion;
        let striking = m
            .current()
            .attacks
            .iter()
            .any(|a| m.frame <= a.last_damage_frame);
        let floored = matches!(m.state, st::FALLEN_BACK | st::FALLEN_FRONT);
        let doing = self.doing(striking, floored);
        let w = Wound {
            by,
            damage,
            how,
            bearing,
            striking,
            floored,
            doing,
            why: None,
            clip: m.clip,
        };
        let log = self.wounds.as_mut()?;
        log.push(w);
        log.last_mut()
    }

    fn doing(&self, striking: bool, floored: bool) -> &'static str {
        let m = &self.motion;
        let s = m.stun;
        if floored {
            "floored"
        } else if reaction::is_victim(m.kind) || s.hit > 0 || s.stagger > 0 || s.dizzy > 0 {
            "reeling"
        } else if self.throwing.is_some() {
            "throwing"
        } else if striking {
            "striking"
        } else if m.air.frames > 0 {
            "air"
        } else {
            match MeleeState::from_anim_state(m.state) {
                MeleeState::Running
                | MeleeState::RunStart
                | MeleeState::RunningBack
                | MeleeState::RunBackStart
                | MeleeState::RunningLeft
                | MeleeState::RunLeftStart
                | MeleeState::RunningRight
                | MeleeState::RunRightStart => "running",
                MeleeState::Crouching | MeleeState::CrouchStart => "crouching",
                MeleeState::Standing => "standing",
                _ => "other",
            }
        }
    }
}
