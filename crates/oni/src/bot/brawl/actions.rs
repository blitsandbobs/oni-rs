//! What she can do in a fight, as a fixed list: the brawl decides among
//! these, and a bred net will (`docs/lua.md`, the playthrough bot). Each is
//! a few keys and where she faces; the game's own rules make a move of
//! them — a punch pressed after a kick a combo's next blow, a punch while
//! running a running punch.

use crate::ai::melee::brain::Output;
use crate::anim::input::key as k;
use crate::anim::rules::Rule;
use crate::anim::types::ty;

/// One of her actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    // Strikes: the key, with a direction held (or crouch); `Combo` keeps the
    // combo going, the others start afresh.
    PunchCombo,
    Punch,
    KickCombo,
    Kick,
    PunchForward,
    KickForward,
    KickForwardCombo,
    PunchBack,
    KickBack,
    PunchLeft,
    KickLeft,
    PunchRight,
    KickRight,
    PunchLow,
    KickLow,
    // Defence: standing (and so blocking) or crouched, facing the threat;
    // rolling away from it, or aside.
    Block,
    CrouchBlock,
    /// A roll ahead (from a run, the slide: a blow).
    RollForward,
    RollBack,
    RollLeft,
    RollRight,
    // Moving.
    StepIn,
    BackOff,
    Stand,
    JumpIn,
    Flip,
    GetUp,
    /// Nothing: in a move she can't leave, let it play.
    Wait,
    // Footwork (no rule takes it: for a net to find a use for): aside,
    // facing her foe (lining the others up behind it); running off, away
    // from them to open floor.
    StepLeft,
    StepRight,
    Evade,
    /// Her gun, at her foe: the trigger pulled as it is ready, a reload
    /// when it is empty (`guns::trigger`).
    Shoot,
    /// Her gun into her holster (Swap), out of a knockdown's or a disarm's
    /// reach; and back out of it.
    Stow,
    Draw,
    /// Her gun let go of (Drop): one with nothing left to shoot.
    Drop,
}

use Action::*;

/// Every action, in the order a net's outputs are.
pub const ALL: [Action; 35] = [
    PunchCombo,
    Punch,
    KickCombo,
    Kick,
    PunchForward,
    KickForward,
    KickForwardCombo,
    PunchBack,
    KickBack,
    PunchLeft,
    KickLeft,
    PunchRight,
    KickRight,
    PunchLow,
    KickLow,
    Block,
    CrouchBlock,
    RollForward,
    RollBack,
    RollLeft,
    RollRight,
    StepIn,
    BackOff,
    Stand,
    JumpIn,
    Flip,
    GetUp,
    Wait,
    StepLeft,
    StepRight,
    Evade,
    Shoot,
    Stow,
    Draw,
    Drop,
];

/// Where she faces for an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Face {
    /// Her foe.
    Foe,
    /// Whoever's blow is coming (else her foe).
    Threat,
    /// As she is.
    Keep,
    /// Away from the foes (`Aim::away`).
    Away,
}

/// Where she may face: to her foe, to the one whose blow is coming, and
/// the way off from them.
#[derive(Clone, Copy, Debug)]
pub struct Aim {
    pub foe: f32,
    pub threat: Option<f32>,
    pub away: f32,
}

impl Action {
    /// Its place in [`ALL`].
    pub fn index(self) -> usize {
        ALL.iter().position(|&a| a == self).unwrap_or(0)
    }

    /// The strike a fighting rule's keys make.
    pub fn of_rule(r: &Rule) -> Action {
        let combo = r.after != ty::NONE;
        match (r.press, r.hold) {
            (k::PUNCH, 0) if combo => PunchCombo,
            (k::PUNCH, 0) => Punch,
            (k::KICK, 0) if combo => KickCombo,
            (k::KICK, 0) => Kick,
            (k::PUNCH, k::FORWARD) => PunchForward,
            (k::KICK, k::FORWARD) if combo => KickForwardCombo,
            (k::KICK, k::FORWARD) => KickForward,
            (k::PUNCH, k::BACKWARD) => PunchBack,
            (k::KICK, k::BACKWARD) => KickBack,
            (k::PUNCH, k::STEP_LEFT) => PunchLeft,
            (k::KICK, k::STEP_LEFT) => KickLeft,
            (k::PUNCH, k::STEP_RIGHT) => PunchRight,
            (k::KICK, k::STEP_RIGHT) => KickRight,
            (k::PUNCH, k::CROUCH) => PunchLow,
            (k::KICK, k::CROUCH) => KickLow,
            // (Rolls: crouch pressed with a direction held, or the other
            // way round.)
            (k::CROUCH, k::FORWARD) | (k::FORWARD, k::CROUCH) => RollForward,
            (k::CROUCH, k::BACKWARD) | (k::BACKWARD, k::CROUCH) => RollBack,
            (k::CROUCH, k::STEP_LEFT) | (k::STEP_LEFT, k::CROUCH) => RollLeft,
            (k::CROUCH, k::STEP_RIGHT) | (k::STEP_RIGHT, k::CROUCH) => RollRight,
            (k::CROUCH, 0) => Flip,
            _ => Wait,
        }
    }

    /// Its keys held and pressed, whether a strike starts afresh, and where
    /// she faces.
    fn keys(self) -> (u32, u32, bool, Face) {
        let strike = |hold, press, fresh, face| (hold, press, fresh, face);
        match self {
            PunchCombo => strike(0, k::PUNCH, false, Face::Foe),
            Punch => strike(0, k::PUNCH, true, Face::Foe),
            KickCombo => strike(0, k::KICK, false, Face::Foe),
            Kick => strike(0, k::KICK, true, Face::Foe),
            PunchForward => strike(k::FORWARD, k::PUNCH, true, Face::Foe),
            KickForward => strike(k::FORWARD, k::KICK, true, Face::Foe),
            KickForwardCombo => strike(k::FORWARD, k::KICK, false, Face::Foe),
            PunchBack => strike(k::BACKWARD, k::PUNCH, true, Face::Keep),
            KickBack => strike(k::BACKWARD, k::KICK, true, Face::Keep),
            PunchLeft => strike(k::STEP_LEFT, k::PUNCH, true, Face::Keep),
            KickLeft => strike(k::STEP_LEFT, k::KICK, true, Face::Keep),
            PunchRight => strike(k::STEP_RIGHT, k::PUNCH, true, Face::Keep),
            KickRight => strike(k::STEP_RIGHT, k::KICK, true, Face::Keep),
            PunchLow => strike(k::CROUCH, k::PUNCH, true, Face::Foe),
            KickLow => strike(k::CROUCH, k::KICK, true, Face::Foe),
            Block => (0, 0, false, Face::Threat),
            CrouchBlock => (k::CROUCH, 0, false, Face::Threat),
            RollForward => (k::FORWARD, k::CROUCH, false, Face::Foe),
            RollBack => (k::BACKWARD, k::CROUCH, false, Face::Threat),
            RollLeft => (k::STEP_LEFT, k::CROUCH, false, Face::Foe),
            RollRight => (k::STEP_RIGHT, k::CROUCH, false, Face::Foe),
            StepIn => (k::FORWARD, 0, false, Face::Foe),
            BackOff => (k::BACKWARD, 0, false, Face::Foe),
            Stand => (0, 0, false, Face::Foe),
            JumpIn => (k::FORWARD, k::JUMP, false, Face::Foe),
            Flip => (0, k::CROUCH, false, Face::Keep),
            GetUp => (0, k::FORWARD, false, Face::Foe),
            Wait => (0, 0, false, Face::Keep),
            StepLeft => (k::STEP_LEFT, 0, false, Face::Foe),
            StepRight => (k::STEP_RIGHT, 0, false, Face::Foe),
            Evade => (k::FORWARD, 0, false, Face::Away),
            Shoot => (k::FIRE1, 0, false, Face::Foe),
            // (Their keys only when they can be done: `guns::swap_keys`.)
            Stow | Draw => (0, 0, false, Face::Foe),
            Drop => (0, k::DROP, false, Face::Foe),
        }
    }

    /// Whether she turns for it (to her foe, a threat, the way off); else
    /// it is done as she faces.
    pub fn turns(self) -> bool {
        self.keys().3 != Face::Keep
    }

    /// Whether it is done with her gun (Shoot, Stow, Draw, Drop).
    pub fn gun(self) -> bool {
        matches!(self, Shoot | Stow | Draw | Drop)
    }

    /// Whether it needs the way off (`Aim::away`).
    pub fn evades(self) -> bool {
        self.keys().3 == Face::Away
    }

    /// Her decision for it, facing as `aim` says.
    pub fn output(self, aim: Aim) -> Output {
        let (held, pressed, fresh, face) = self.keys();
        Output {
            held,
            pressed,
            fresh_attack: fresh,
            face: match face {
                Face::Foe => Some(aim.foe),
                Face::Threat => Some(aim.threat.unwrap_or(aim.foe)),
                Face::Keep => None,
                Face::Away => Some(aim.away),
            },
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_has_its_own_index() {
        for (i, a) in ALL.iter().enumerate() {
            assert_eq!(a.index(), i);
        }
    }

    #[test]
    fn every_fighting_rule_is_an_action_with_its_keys() {
        for r in crate::anim::rules::fighting() {
            let a = Action::of_rule(&r);
            let (hold, press, _, _) = a.keys();
            // (A roll's second form, a direction pressed while crouched,
            // is the roll pressed the first way.)
            let keys = if r.hold == k::CROUCH && r.press != k::PUNCH && r.press != k::KICK {
                (r.press, k::CROUCH)
            } else {
                (r.hold, r.press)
            };
            assert_eq!((hold, press), keys, "{r:?} → {a:?}");
        }
    }
}
