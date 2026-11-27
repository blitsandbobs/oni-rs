//! Goals and jobs: what an AI character
//! does over time. It has a **job** (stand idle, or patrol along a waypoint
//! program) and a **current goal** — the job, or a transient goal that
//! perception starts (**pursuit** of a threat, **combat** with an enemy),
//! which returns to the job when done. The goals produce movement (walking
//! a planned path, via the [`Navigator`]), where to look, and — in combat —
//! the class's melee AI.

use std::f32::consts::PI;
use std::rc::Rc;

use glam::{Mat4, Vec2, Vec3};
use oni_schema::files::ClassPerception;

use super::level::{CombatProfile, LevelAi, PatrolPath, Pursue as PursueSettings};
use super::melee::brain::Melee;
use super::melee::fight::Fights;
use super::melee::profile::Profile;
use super::navigate::{Navigator, State as NavState};
use super::perception::{Alert, Notice, Perception};
use super::{relative, yaw_toward, Direction, Orders, Pace, MAX_TURN};
use crate::ai::ranged;
use crate::ai::Span;
use crate::nav::{LocalProbe, Square};
use crate::quirks::Quirks;
use crate::world::consoles::Console;
use crate::world::quads::flag;
use crate::world::weapons::gun::AiGun;

mod alarm;
mod combat;
mod dodge;
mod maneuver;
mod panic;
mod patrol;
mod pursuit;
mod scan;
mod shoot;

pub use self::alarm::AlarmRun;
pub use self::combat::{Combat, Primary};
pub use self::panic::Panic;
pub use self::patrol::Patrol;
pub use self::pursuit::{Pursuit, PursuitMode};
use self::scan::Rng;

/// A way to go (or not to go), as a yaw, and how strongly: a movement
/// modifier, a retreat's clear way, a dodge's way to avoid.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    pub yaw: f32,
    pub weight: f32,
}

/// A glance aside: the way it looks (yaw) and the ticks left.
#[derive(Clone, Copy, Debug)]
struct Glance {
    yaw: f32,
    ticks: u32,
}

/// An animation it asks its body for: its type, and whether forced (else
/// only as appropriate).
#[derive(Clone, Copy, Debug)]
pub struct AnimRequest {
    pub kind: u16,
    pub force: bool,
}

/// Where a teleport takes it, and facing which way.
#[derive(Clone, Copy, Debug)]
pub struct Teleport {
    pub to: Vec3,
    pub facing: f32,
}

/// A gun's alternate fire: its AI parameters and the shooting skill they
/// name.
#[derive(Clone, Copy, Debug)]
pub struct AltFire {
    pub ai: AiGun,
    pub skill: ranged::Skill,
}

/// Seeing and shooting through the level (`AKcGQ_Flag_LOS_*_AI`).
const SEE: u32 = flag::LOS_SEE_AI;
const SHOOT: u32 = flag::LOS_SHOOT_AI;

// --- constants -----------------------------------

/// A look direction counts as clear with this much open view.
const LOOK_CLEAR: f32 = 30.0;

/// Combat: decisions every this many ticks.
const COMBAT_PERIOD: u64 = 5;

/// Standing still, the body turns to where it looks once that is more than
/// this off its facing (the head covers the rest).
const STANDING_LOOK_RANGE: f32 = 40.0 * PI / 180.0;
const STANDING_GLANCE_RANGE: f32 = 115.0 * PI / 180.0;
const PURSUIT_AIM_RANGE: f32 = 85.0 * PI / 180.0;
const PANIC_AIM_RANGE: f32 = 25.0 * PI / 180.0;

// --- class combat settings ----------------------------------------------------

/// A class's combat timings (`classes.json` `perception.combat`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClassCombat {
    pub investigate_body: u32,
    pub lost_contact: u32,
    pub taunt_percent: u32,
    pub default_profile: u16,
    /// Chance (percent) it goes for a gun when it has none.
    pub gun_pickup_percent: u32,
    /// The chance it goes for a gun with a roll or slide that picks it up
    /// (`gun_runningpickup_percentage`).
    pub gun_running_pickup_percent: u32,
    /// Dodging: at all, while its own gun fires, and whether a dodge stops
    /// it firing; how long a danger must last before it reacts (ticks), and
    /// how its dodges' lifetimes and weights are scaled.
    pub dodge: bool,
    pub dodge_while_firing: bool,
    pub dodge_stops_firing: bool,
    pub dodge_react: u32,
    pub dodge_time_scale: f32,
    pub dodge_weight_scale: f32,
    /// How fast it turns (`ai2_behavior.turning_nimbleness`: times the
    /// standard rate).
    pub turning_nimbleness: f32,
}

impl Default for ClassCombat {
    fn default() -> Self {
        ClassCombat {
            investigate_body: 240,
            lost_contact: 180,
            taunt_percent: 40,
            default_profile: 0,
            gun_pickup_percent: 0,
            gun_running_pickup_percent: 0,
            dodge: false,
            dodge_while_firing: false,
            dodge_stops_firing: false,
            dodge_react: 0,
            dodge_time_scale: 1.0,
            dodge_weight_scale: 1.0,
            turning_nimbleness: 1.0,
        }
    }
}

impl ClassCombat {
    /// A class's (`classes.json`'s `perception`; none: the defaults).
    pub fn from_class(p: Option<&ClassPerception>) -> ClassCombat {
        let d = ClassCombat::default();
        let Some(p) = p else {
            return ClassCombat {
                default_profile: 0,
                gun_pickup_percent: 0,
                gun_running_pickup_percent: 0,
                dodge: false,
                dodge_while_firing: false,
                dodge_stops_firing: false,
                dodge_react: 0,
                dodge_time_scale: 1.0,
                dodge_weight_scale: 1.0,
                ..d
            };
        };
        let c = &p.combat;
        let u = |x: i64| x.max(0) as u32;
        let has = |f: &str| p.flags.iter().any(|x| x == f);
        ClassCombat {
            investigate_body: u(c.investigate_body_ticks),
            lost_contact: u(c.lost_contact_ticks),
            taunt_percent: u(c.dead_taunt_percent),
            default_profile: c.default_combat_profile_id as u16,
            gun_pickup_percent: u(c.gun_pickup_percent),
            gun_running_pickup_percent: u(c.gun_running_pickup_percent),
            dodge: has("dodge"),
            dodge_while_firing: has("dodgeWhileFiring"),
            dodge_stops_firing: has("dodgeStopsFiring"),
            dodge_react: u(p.dodge.react_ticks),
            dodge_time_scale: p.dodge.time_scale,
            dodge_weight_scale: p.dodge.weight_scale,
            turning_nimbleness: p.turning_nimbleness,
        }
    }
}

// --- pace -----------------------------------------------------------------------

/// A movement mode (a patrol's pace).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MoveMode {
    #[default]
    ByAlert,
    Creep,
    WalkNoAim,
    Walk,
    RunNoAim,
    Run,
}

impl MoveMode {
    pub fn from_name(n: &str) -> MoveMode {
        match n {
            "creep" => MoveMode::Creep,
            "walkNoAim" => MoveMode::WalkNoAim,
            "walk" => MoveMode::Walk,
            "runNoAim" => MoveMode::RunNoAim,
            "run" => MoveMode::Run,
            _ => MoveMode::ByAlert,
        }
    }

    /// A movement mode as scripts name it (`ai2_setmovementmode`).
    pub fn from_script(n: &str) -> MoveMode {
        match n.to_ascii_lowercase().as_str() {
            "creep" => MoveMode::Creep,
            "walk_noaim" => MoveMode::WalkNoAim,
            "walk" => MoveMode::Walk,
            "run_noaim" => MoveMode::RunNoAim,
            "run" => MoveMode::Run,
            _ => MoveMode::ByAlert,
        }
    }

    /// The mode itself at `alert`, hurrying or not (`AI2rMovement_Default`:
    /// by alert, the no-aim walk until medium; then walking, or running
    /// when hurrying).
    pub fn resolved(self, alert: Alert, hurry: bool) -> MoveMode {
        use MoveMode::*;
        match self {
            ByAlert if hurry => [WalkNoAim, WalkNoAim, RunNoAim, Run, Run][alert as usize],
            ByAlert => [WalkNoAim, WalkNoAim, Walk, Walk, Walk][alert as usize],
            m => m,
        }
    }

    /// Whether it aims with its gun, unforced
    /// (`AI2rMovementState_ResetAimingVarient`): not in the no-aim modes.
    pub fn aims_weapon(self) -> bool {
        !matches!(self, MoveMode::WalkNoAim | MoveMode::RunNoAim)
    }

    /// The pace at `alert`, hurrying or not.
    pub fn pace(self, alert: Alert, hurry: bool) -> Pace {
        use MoveMode::*;
        match self.resolved(alert, hurry) {
            Creep => Pace::Creep,
            WalkNoAim | Walk => Pace::Walk,
            _ => Pace::Run,
        }
    }
}

/// Flattening a vector onto the ground.
trait Flat {
    fn with_y_zero(self) -> Vec3;
}
impl Flat for Vec3 {
    fn with_y_zero(self) -> Vec3 {
        Vec3::new(self.x, 0.0, self.z)
    }
}

// --- what a goal sees of the world --------------------------------------------

/// Another character, as goals see it.
#[derive(Clone, Copy, Debug)]
pub struct Other {
    pub feet: Vec3,
    pub alive: bool,
    /// Where shots aim (its pelvis), how tall it is, and whether it is no
    /// enemy of this character (shots mustn't pass through it).
    pub pelvis: Vec3,
    pub height: f32,
    pub friend: bool,
    /// Reeling from a stun, or lying on the ground.
    pub dizzy: bool,
    pub fallen: bool,
    /// Wearing invisibility (lost at once, `AI2iCombat_TargetKnowledge…`).
    pub invisible: bool,
    /// Which way it faces (its cosmetic facing).
    pub facing: f32,
    /// No longer in the level (deleted, or handed over as a corpse).
    pub gone: bool,
}

/// An AI's own body, as its goals see it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Body {
    pub hp: i32,
    pub max_hp: i32,
    /// Placed unkillable.
    pub unkillable: bool,
    /// Standing or moving about, doing nothing else
    /// (`ONrCharacter_IsInactiveUpright`).
    pub inactive_upright: bool,
    /// In its powerup clip proper (`ONrCharacter_IsPoweringUp`).
    pub powering_up: bool,
    /// The powerup animation type (`ONcAnimType_Powerup`).
    pub powerup_type: u16,
    /// Its clip: the type, a count of clips begun (a new one shows as a
    /// change), whether this tick is its action frame.
    pub anim_type: u16,
    pub started: u32,
    pub action_frame: bool,
    /// Standing still (`ONrCharacter_IsStandingStill`), down, reeling.
    pub standing_still: bool,
    pub fallen: bool,
    pub victim: bool,
    /// Invisibility left.
    pub invisibility: u16,
    /// Its clip can pick things up as it goes (`ONcAnimFlag_Can_Pickup`,
    /// not `NoAIPickup`), is a pickup clip.
    pub can_pickup: bool,
    pub picking_up: bool,
    /// The clip queued next, whether the current one drops a super shield
    /// (`ONcAnimFlag_DisableShield`), whether it has a thunderbolt to do.
    pub queued: u16,
    pub disables_shield: bool,
    pub has_thunderbolt: bool,
}

/// The gun in an AI's hand, as targeting sees it.
#[derive(Clone, Copy, Debug)]
pub struct GunView {
    /// Its world matrix now (barrel +X).
    pub matrix: Mat4,
    pub ai: AiGun,
    pub skill: ranged::Skill,
    /// Its alternate fire's, if it has one (`ai_parameters_alt`, with the
    /// shooting skill they name).
    pub alternate: Option<AltFire>,
    pub params: ranged::Params,
    /// Loaded, or with something to reload it.
    pub usable: bool,
    /// Firing now (its trigger held).
    pub firing: bool,
    /// A gun that fires one shot a press for the AI, still chambering or
    /// reloading: its trigger isn't pressed meanwhile (`WPrMustWaitToFire`).
    pub must_wait: bool,
    /// The gun stuns, or knocks down (its shots set the AI on to melee the
    /// reeling / fallen target).
    pub stuns: bool,
    pub knocks_down: bool,
}

/// What a goal can see and use this tick.
pub struct Ctx<'a> {
    pub me: usize,
    /// Its own body (what a boss watches).
    pub body: Body,
    pub now: u64,
    pub feet: Vec3,
    pub eye: Vec3,
    pub facing: f32,
    /// Lying on the ground.
    pub fallen: bool,
    pub standing: bool,
    pub pelvis: Vec3,
    /// The level's consoles, and whether this character is using one.
    pub consoles: &'a [Console],
    pub using_console: bool,
    /// Crouched (or going to be).
    pub crouching: bool,
    pub perception: &'a mut Perception,
    pub level: &'a LevelAi,
    /// A clear line between two points.
    /// A clear line through the level, past what the mask's flags let
    /// through (`crate::world::quads::flag::LOS_*`).
    pub sight: &'a dyn Fn(Vec3, Vec3, u32) -> bool,
    /// The escape move that can pick up, way `0`–`3` (forward, back, left,
    /// right): its clip type and where it ends, from the feet. Looked up
    /// only when asked, as the original does at the running pickup.
    pub escape: &'a dyn Fn(usize) -> Option<(u16, Vec3)>,
    /// The length of the way between two points (None: no way).
    pub path_length: &'a dyn Fn(Vec3, Vec3) -> Option<f32>,
    /// The local probe ([`crate::nav::Navigation::probe`]): from, direction,
    /// distance, stop square (None: no navigation data).
    pub probe: &'a dyn Fn(Vec3, Vec2, f32, Square) -> Option<LocalProbe>,
    /// Whether something stops it moving straight from its pelvis to a
    /// point (`AI2rManeuver_CheckBlockage`): the level along the line, a
    /// placed object on it, or a wall its body would meet on the way —
    /// characters not counted.
    pub blockage: &'a dyn Fn(Vec3) -> bool,
    pub others: &'a [Other],
    pub fights: &'a mut Fights,
    pub melee_profile: Option<Rc<Profile>>,
    pub daze: Span<u32>,
    pub quirks: Quirks,
    /// The gun in its hand, and the guns lying about.
    pub gun: Option<GunView>,
    pub guns: &'a [FreeGun],
    /// Dangers to dodge: guns firing (their firing cones) and projectiles.
    pub spreads: &'a [Spread],
    pub projectiles: &'a [Projectile],
}

/// A gun firing, as a cone others dodge: from its muzzle along its shot's
/// line, this long, this wide at the start, widening at this angle.
#[derive(Clone, Copy, Debug)]
pub struct Spread {
    pub owner: usize,
    pub origin: Vec3,
    pub axis: Vec3,
    pub length: f32,
    pub base: f32,
    pub angle: f32,
}

/// A projectile others may dodge: where, its velocity (units/s), how wide a
/// berth it wants.
#[derive(Clone, Copy, Debug)]
pub struct Projectile {
    pub id: u64,
    pub at: Vec3,
    pub velocity: Vec3,
    pub radius: f32,
}

/// A gun lying free: which, where to pick it up, and whether this character
/// could use it (loaded, or it has clips for it; storable).
#[derive(Clone, Copy, Debug)]
pub struct FreeGun {
    pub index: usize,
    pub at: Vec3,
    pub usable: bool,
}

impl Ctx<'_> {
    fn clear_toward(&self) -> impl Fn(f32) -> bool + '_ {
        move |yaw: f32| {
            (self.sight)(
                self.eye,
                self.eye + Vec3::new(yaw.sin(), 0.0, yaw.cos()) * LOOK_CLEAR,
                SEE,
            )
        }
    }
    fn alert(&self) -> Alert {
        self.perception.alert
    }
}

// --- movement orders ------------------------------------------------------------

/// Where to go: a point, the distance that counts as there, whether to stop
/// there, and the facing to end with.
#[derive(Clone, Copy, Debug)]
struct Dest {
    at: Vec3,
    within: f32,
    stop: bool,
    face: Option<f32>,
}

/// Where to look.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    None,
    At(Vec3),
    Dir(f32),
    /// At a character, where it is now (`AI2cAimingMode_LookAtCharacter`):
    /// who, and where it was last seen (its middle).
    Char(usize, Vec3),
}

// --- goals -------------------------------------------------------------------------

/// A character's job.
#[derive(Clone, Debug)]
pub enum Job {
    Idle,
    Patrol(Box<Patrol>),
}

/// What a character is doing now.
#[derive(Clone, Debug)]
pub enum Goal {
    None,
    /// Its job.
    Job,
    /// Standing idle (not its job: a patrol that ended, or too calm for its
    /// job).
    Idle,
    Pursuit(Box<Pursuit>),
    Combat(Box<Combat>),
    /// Cowering in fear (a non-combatant).
    Panic(Box<Panic>),
    /// A patrol a script ordered (`ai2_dopath`): back to the job when done.
    Path(Box<Patrol>),
    /// Running to an alarm console to raise the alarm.
    Alarm(Box<AlarmRun>),
    /// A neutral character's interaction with the player
    /// (`AI2cGoal_Neutral`): the world runs it (`world/neutral/`).
    Neutral,
}

impl Goal {
    pub fn name(&self) -> &'static str {
        match self {
            Goal::None => "none",
            Goal::Job => "job",
            Goal::Idle => "idle",
            Goal::Pursuit(_) => "pursuit",
            Goal::Combat(_) => "combat",
            Goal::Panic(_) => "panic",
            Goal::Path(_) => "path",
            Goal::Alarm(_) => "alarm",
            Goal::Neutral => "neutral",
        }
    }
}

/// An AI character's goals.
#[derive(Clone, Debug)]
pub struct Agent {
    pub name: String,
    pub job: Job,
    pub goal: Goal,
    /// Below this alert it doesn't take up its job (stands idle instead).
    pub job_alert: Alert,
    /// It pursues only at this alert or above.
    pub investigate_alert: Alert,
    pub pursue: PursueSettings,
    pub profile: Rc<CombatProfile>,
    pub class: ClassCombat,
    /// Where its patrol had it last (pursuit limits are measured from here).
    pub job_location: Option<Vec3>,
    pub mode: MoveMode,
    pub nav: Option<Navigator>,
    /// Movement modifiers (`AI2tMovementModifier`): ways added onto its
    /// path's (or moving it with none) — the combat advance's or retreat's
    /// local move, a dodge — each with its weight; the way not to go
    /// (`modifierAvoidAngle`); and how fast they move it.
    modifiers: Vec<Way>,
    modifier_avoid: Option<f32>,
    modifier_pace: Pace,
    /// The pace its mode gave when its goals last ran (an AI made passive
    /// keeps it; `ai2_setmovementmode` sets it anew).
    pub pace: Pace,
    dest: Option<Dest>,
    look: Look,
    glance: Option<Glance>,
    turning_to: Option<f32>,
    /// Buttons pressed this tick (getting up, taunting).
    press: u32,
    /// Where its eyes look (yaw): toward what it looks at, as far as the
    /// head turns from the body (vision looks this way).
    pub eye: Option<f32>,
    /// Scripts its patrol asked to run (the mission takes them).
    pub scripts: Vec<String>,
    /// The alarm console it is going for (kept while it breaks off to
    /// fight), the last one it tried, how often it tried to get there.
    pub alarm_console: Option<usize>,
    last_alarm_console: Option<usize>,
    alarm_repaths: u32,
    /// Fighting on the way to an alarm: back to it when this runs out.
    pub fight_timer: u32,
    /// A console it wants to start using (the world takes it).
    pub use_console: Option<usize>,
    /// Waiting for a patrol script to finish.
    waiting_script: bool,
    pub(super) rng: Rng,
    /// Shooting: the way its gun's barrel should point (aiming with the
    /// gun), how fast the aim may swing (×), and whether to hold the trigger.
    pub aim: Option<Vec3>,
    pub aim_speed: f32,
    pub trigger: bool,
    /// The trigger it pulls is the alternate fire's (Barabbas' grenades).
    pub alt_fire: bool,
    /// What it asks of its body this tick, for the world to do: an
    /// animation type (forced, or as appropriate), health back, the fight
    /// stance (`ONrCharacter_DoAnimation`, `_Heal`, `_FightMode`).
    pub anim_request: Option<AnimRequest>,
    pub heal: i32,
    pub fight_mode: bool,
    /// Health it has given itself regenerating (`regenerated_amount`).
    pub regenerated: i32,
    /// Invisibility it gives itself (the super ninja's), where its teleport
    /// takes it (and facing which way: `teleportDestination`), a teleport
    /// out at once (from a fall), and a height it hangs at.
    pub give_invisibility: u16,
    pub teleport_to: Option<Teleport>,
    pub teleport_now: Option<Teleport>,
    pub hold_height: Option<f32>,
    /// Its super amount, set outright (Mutant Muro's shield), and its stun
    /// cleared (to turtle).
    pub set_super: Option<f32>,
    pub clear_stun: bool,
    /// A gun it wants to bend for now (the world drops its own and starts
    /// the pickup).
    pub want_pickup: Option<usize>,
    /// Its own gun let go (before a running pickup).
    pub drop_gun: bool,
    /// It aims with its gun, rather than just looking
    /// (`AI2tMovementState.aiming_weapon`): in combat as its targeting
    /// forces it (with a gun it aims, else looking), else by its movement
    /// mode. Not: its gun's poses go (`ONcCharacterFlag_DontUseGunVarient`)
    /// and its gun's aiming speed doesn't count.
    pub aiming_weapon: bool,
    /// Extra spread on its shots (degrees; a patrol's shoot-at-flag).
    pub extra_spread: f32,
    /// It left its neutral interaction (for the world to stop it,
    /// `AI2rNeutral_Exit`): Some(true) when a danger made it (the enemy
    /// line, not the call to come back).
    pub neutral_exit: Option<bool>,
}

impl Agent {
    pub fn new(
        name: String,
        job: Job,
        profile: Rc<CombatProfile>,
        class: ClassCombat,
        seed: u32,
    ) -> Agent {
        Agent {
            name,
            job,
            goal: Goal::None,
            job_alert: Alert::Low,
            investigate_alert: Alert::Medium,
            pursue: PursueSettings::default(),
            profile,
            class,
            job_location: None,
            mode: MoveMode::ByAlert,
            nav: None,
            modifiers: Vec::new(),
            modifier_avoid: None,
            modifier_pace: Pace::Run,
            pace: Pace::Walk,
            dest: None,
            look: Look::None,
            glance: None,
            turning_to: None,
            press: 0,
            eye: None,
            scripts: Vec::new(),
            alarm_console: None,
            last_alarm_console: None,
            alarm_repaths: 0,
            fight_timer: 0,
            use_console: None,
            waiting_script: false,
            aim: None,
            aim_speed: 1.0,
            trigger: false,
            alt_fire: false,
            anim_request: None,
            heal: 0,
            fight_mode: false,
            regenerated: 0,
            give_invisibility: 0,
            teleport_to: None,
            teleport_now: None,
            hold_height: None,
            set_super: None,
            clear_stun: false,
            want_pickup: None,
            drop_gun: false,
            aiming_weapon: true,
            extra_spread: 0.0,
            neutral_exit: None,
            rng: Rng(seed.wrapping_mul(2_654_435_761).max(1)),
        }
    }

    /// The melee AI, when combat has it fighting hand to hand.
    pub fn melee_mut(&mut self) -> Option<&mut Melee> {
        match &mut self.goal {
            Goal::Combat(c) if c.primary == Primary::Melee && !c.target_dead => {
                c.melee.as_deref_mut()
            }
            _ => None,
        }
    }
    pub fn melee(&self) -> Option<&Melee> {
        match &self.goal {
            Goal::Combat(c) if c.primary == Primary::Melee && !c.target_dead => c.melee.as_deref(),
            _ => None,
        }
    }

    /// Whom it fights, if anyone.
    /// The gun it is going for in a fight, if any (it doesn't kick that
    /// one about).
    pub fn gun_wanted(&self) -> Option<usize> {
        match &self.goal {
            Goal::Combat(c) => c.gun_target,
            _ => None,
        }
    }

    pub fn opponent(&self) -> Option<usize> {
        match &self.goal {
            Goal::Combat(c) if !c.target_dead => Some(c.target),
            _ => None,
        }
    }

    /// A one-line state for logs and scripts.
    pub fn describe(&self) -> String {
        match &self.goal {
            Goal::Job => match &self.job {
                Job::Idle => "job idle".into(),
                Job::Patrol(p) => format!("job patrol {} @{}", p.path.name, p.current),
            },
            Goal::Pursuit(p) => format!("pursuit {}", p.mode.name()),
            Goal::Combat(c) => format!("combat {:?} → {}", c.primary, c.target),
            Goal::Panic(p) => format!("panic{}", if p.kneeling { " kneeling" } else { "" }),
            Goal::Path(p) => format!("path {} @{}", p.path.name, p.current),
            Goal::Alarm(_) => format!("alarm {}", self.alarm_console.map_or(-1, |c| c as i64)),
            g => g.name().to_string(),
        }
    }

    /// It has taunted over a dead target this fight.
    pub(crate) fn body_taunted(&self) -> bool {
        matches!(&self.goal, Goal::Combat(c) if c.done_taunt)
    }

    pub(crate) fn casual(&self) -> bool {
        match &self.goal {
            Goal::None | Goal::Idle => true,
            Goal::Job => !matches!(&self.job, Job::Patrol(p) if p.locked),
            Goal::Path(p) => !p.locked,
            _ => false,
        }
    }

    /// Whether its goal is an everyday one (`AI2cGoalIsCasual`): not
    /// fighting, pursuing, raising the alarm or panicking. It turns faster
    /// otherwise.
    pub fn goal_casual(&self) -> bool {
        matches!(
            self.goal,
            Goal::None | Goal::Job | Goal::Idle | Goal::Path(_) | Goal::Neutral
        )
    }

    /// Whether it is following a patrol path (its job's or a script's).
    fn patrolling(&self) -> bool {
        matches!(self.goal, Goal::Path(_))
            || (matches!(self.goal, Goal::Job) && matches!(self.job, Job::Patrol(_)))
    }

    /// Follows patrol path `path` now (a script's order); back to the job
    /// when it ends.
    pub fn do_path(&mut self, path: Rc<PatrolPath>, cx: &mut Ctx) {
        self.exit(cx);
        self.goal = Goal::Path(Box::new(Patrol::new(path)));
        eprintln!("ai: {} → {}", self.name, self.describe());
        self.patrol_enter(cx);
    }

    /// What it is doing now becomes its job (`ai2_setjobstate`).
    pub fn make_job(&mut self) {
        match std::mem::replace(&mut self.goal, Goal::Job) {
            Goal::Path(p) => self.job = Job::Patrol(p),
            Goal::Idle | Goal::None => self.job = Job::Idle,
            Goal::Job => {}
            other => self.goal = other,
        }
        self.job_location = None;
    }

    /// Stops what it is doing (made passive): no goal until it is woken.
    pub fn stop(&mut self, cx: &mut Ctx) {
        self.exit(cx);
        self.goal = Goal::None;
    }

    /// Stands idle now (`ai2_idle`), its job kept.
    pub fn idle_now(&mut self, cx: &mut Ctx) {
        self.exit(cx);
        self.enter_idle(cx);
    }

    /// A patrol script it asked to run has finished.
    pub fn script_done(&mut self) {
        self.waiting_script = false;
    }

    /// Whether it is cowering (the panic animation variants).
    pub fn panicking(&self) -> bool {
        matches!(self.goal, Goal::Panic(_))
    }

    /// Whether its alert may ease (idle or patrolling, not locked in).
    pub fn calming(&self) -> bool {
        match &self.goal {
            Goal::Idle => true,
            Goal::Job => !matches!(&self.job, Job::Patrol(p) if p.locked),
            Goal::Path(p) => !p.locked,
            _ => false,
        }
    }

    // --- movement helpers ------------------------------------------------------

    fn go_to(&mut self, at: Vec3, within: f32, stop: bool, face: Option<f32>, cx: &Ctx) {
        self.modifiers.clear();
        self.dest = Some(Dest {
            at,
            within,
            stop,
            face,
        });
        let pace = self.pace(cx);
        self.move_order(at, within, pace, None);
        self.turning_to = None;
    }

    /// A movement order (`AI2rPath_GoToPoint`): its navigator takes the new
    /// destination (and may keep its path), or one is made.
    fn move_order(&mut self, at: Vec3, within: f32, pace: Pace, ignore: Option<usize>) {
        match self.nav.as_mut() {
            Some(n) => {
                n.new_goal(at, within, pace);
                n.follow = None;
                n.ignore = ignore;
            }
            None => {
                let mut n = Navigator::new(at, within, pace);
                n.ignore = ignore;
                self.nav = Some(n);
            }
        }
    }

    /// [`Self::go_to`], free to path through `ignore` (`AI2rPath_GoToPoint`'s
    /// ignore character).
    fn go_to_ignoring(&mut self, at: Vec3, within: f32, ignore: Option<usize>, cx: &Ctx) {
        self.go_to(at, within, true, None, cx);
        if let Some(n) = self.nav.as_mut() {
            n.ignore = ignore;
        }
    }

    /// Whether it may plan a path through character `j` (`AI2rTryToPathfindThrough`):
    /// whom it goes to, its combat target, or the player while it talks to them.
    pub fn paths_through(&self, j: usize, j_is_player: bool) -> bool {
        self.nav.as_ref().is_some_and(|n| n.ignore == Some(j))
            || matches!(&self.goal, Goal::Combat(c) if c.target == j)
            || (matches!(self.goal, Goal::Neutral) && j_is_player)
    }

    /// A script's movement order (`AI2rPath_GoToPoint` from `ai2_lookatchar`
    /// and the like): go to `at` (within `within`), then face `face`; it
    /// looks at `look` meanwhile. Carried out even while passive (the goals
    /// don't run; the movement does).
    pub fn script_move(
        &mut self,
        at: Vec3,
        within: f32,
        face: Option<f32>,
        look: Option<Vec3>,
        alert: Alert,
        ignore: Option<usize>,
    ) {
        self.dest = Some(Dest {
            at,
            within,
            stop: true,
            face,
        });
        let pace = self.mode.pace(alert, false);
        self.move_order(at, within, pace, ignore);
        self.turning_to = None;
        if let Some(p) = look {
            self.look = Look::At(p);
        }
    }

    /// Looks at `at`: its eyes, and its body when they can't turn that far.
    pub fn look_at(&mut self, at: Vec3) {
        self.look = Look::At(at);
    }

    /// Looks at character `who`, now at `at`, and keeps looking at it as it
    /// moves (`AI2rMovement_LookAtCharacter`, as `ai2_lookatme` has it).
    pub fn look_at_char(&mut self, who: usize, at: Vec3) {
        self.look = Look::Char(who, at);
    }

    /// The character it keeps looking at, if any.
    pub fn looking_at_char(&self) -> Option<usize> {
        match self.look {
            Look::Char(who, _) => Some(who),
            _ => None,
        }
    }

    /// Stops looking at anything (`AI2rMovement_StopAiming`).
    pub fn stop_looking(&mut self) {
        self.look = Look::None;
    }

    fn halt(&mut self) {
        self.dest = None;
        self.nav = None;
    }

    // --- the neutral interaction's movement (`world/neutral/`) ---------

    /// Enters its neutral interaction (`AI2rNeutral_Enter`): running, not
    /// aiming, no glances.
    pub fn neutral_enter(&mut self, cx: &mut Ctx) {
        self.exit(cx);
        self.neutral_exit = None;
        self.goal = Goal::Neutral;
        self.mode = MoveMode::RunNoAim;
        self.glance = None;
        self.look = Look::None;
        eprintln!("ai: {} → neutral", self.name);
    }

    /// Stands where it is (`AI2rPath_Halt`), or turns to `face` there.
    pub fn neutral_halt(&mut self, feet: Vec3, face: Option<f32>) {
        self.halt();
        if let Some(f) = face {
            self.dest = Some(Dest {
                at: feet,
                within: 0.0,
                stop: true,
                face: Some(f),
            });
        }
    }

    /// Walks rather than runs from now on (to give its items).
    pub fn neutral_walk(&mut self) {
        self.mode = MoveMode::WalkNoAim;
    }

    /// Its movement order found no way.
    pub fn move_failed(&self) -> bool {
        self.path_failed()
    }

    fn pace(&self, cx: &Ctx) -> Pace {
        self.mode.pace(cx.alert(), self.hurrying())
    }

    fn hurrying(&self) -> bool {
        matches!(&self.goal, Goal::Pursuit(p) if p.mode == PursuitMode::GoTo && p.running)
    }

    /// Whether it aims with its gun now (see `aiming_weapon`): fighting, as
    /// its targeting forces (`AI2iAI_TargetingCallback_ForceAimWithWeapon`:
    /// with a usable gun it aims — not a boss that only looks — else it
    /// looks); otherwise its movement mode says.
    fn aims_weapon_now(&self, cx: &Ctx) -> bool {
        if matches!(self.goal, Goal::Combat(_)) {
            let boss_looks = self.barabbas_targeting().is_some_and(|b| !b.aim)
                || self.ninja_mode().is_some()
                || self.is_muro();
            return cx.gun.is_some_and(|g| g.usable) && !boss_looks;
        }
        self.mode
            .resolved(cx.alert(), self.hurrying())
            .aims_weapon()
    }

    fn arrived(&self, cx: &Ctx) -> bool {
        let Some(d) = self.dest else { return true };
        let there = matches!(self.nav.as_ref().map(|n| &n.state), Some(NavState::Arrived))
            || self.distance_to_dest(cx) <= d.within.max(3.0);
        there
            && d.face
                .is_none_or(|f| relative(f - cx.facing).abs() <= MAX_TURN)
    }

    fn distance_to_dest(&self, cx: &Ctx) -> f32 {
        self.dest.map_or(0.0, |d| {
            let v = d.at - cx.feet;
            Vec3::new(v.x, 0.0, v.z).length()
        })
    }

    fn path_failed(&self) -> bool {
        matches!(
            self.nav.as_ref().map(|n| &n.state),
            Some(NavState::Failed(_))
        )
    }

    fn glance_at(&mut self, at: Vec3, ticks: u32, cx: &Ctx) {
        self.glance = Some(Glance {
            yaw: yaw_toward(cx.feet, at),
            ticks,
        });
    }

    // --- the goal machine ----------------------------------------------------

    /// Leaves the current goal.
    fn exit(&mut self, cx: &mut Ctx) {
        match std::mem::replace(&mut self.goal, Goal::None) {
            Goal::Job => {
                if let Job::Patrol(p) = &mut self.job {
                    p.pause = 0;
                    p.shooting = 0;
                    p.return_to = Some(cx.feet);
                    p.prev_point = cx.feet;
                }
            }
            Goal::Panic(_) => self.mode = MoveMode::ByAlert,
            Goal::Path(_) => self.waiting_script = false,
            Goal::Alarm(_) => self.mode = MoveMode::ByAlert,
            Goal::Neutral => {
                self.mode = MoveMode::ByAlert;
                self.neutral_exit.get_or_insert(false);
            }
            Goal::Combat(c) => {
                cx.fights.leave(cx.me);
                // (A boss behaviour ending: its movement mode back.)
                if !matches!(c.boss, super::bosses::Boss::None) {
                    self.mode = MoveMode::ByAlert;
                }
                // The alert drops to high on leaving combat.
                if cx.perception.alert > Alert::High {
                    cx.perception.alert = Alert::High;
                }
                drop(c);
            }
            _ => {}
        }
        self.halt();
        self.look = Look::None;
        self.glance = None;
        self.turning_to = None;
        cx.perception.locked = false;
    }

    /// Goes back to its job:
    /// idle where it stands if its alert is below its job alert.
    pub fn return_to_job(&mut self, set_idle: bool, even_if_alerted: bool, cx: &mut Ctx) {
        let idle = cx.alert() < self.job_alert;
        if matches!(self.goal, Goal::Job) {
            return;
        }
        if idle && !set_idle && !matches!(self.goal, Goal::None) {
            return;
        }
        if !self.casual() && !even_if_alerted {
            return;
        }
        self.exit(cx);
        if idle {
            self.enter_idle(cx);
        } else {
            self.goal = Goal::Job;
            self.enter_job(cx);
        }
        eprintln!("ai: {} → {}", self.name, self.describe());
    }

    fn enter_idle(&mut self, _cx: &mut Ctx) {
        self.goal = Goal::Idle;
        self.halt();
        self.look = Look::None;
    }

    fn enter_job(&mut self, cx: &mut Ctx) {
        match &self.job {
            Job::Idle => self.halt(),
            Job::Patrol(_) => self.patrol_enter(cx),
        }
    }

    /// Acts on what perception noticed (the knowledge callbacks of the
    /// current goal).
    pub fn notice(&mut self, n: Notice, cx: &mut Ctx) {
        match n {
            Notice::Combat(who) => {
                if !matches!(self.goal, Goal::Combat(_))
                    && cx.others.get(who).is_some_and(|o| o.alive)
                {
                    self.enter_combat(who, cx);
                }
            }
            Notice::Pursue(id) => {
                if !matches!(self.goal, Goal::Pursuit(_) | Goal::Combat(_)) {
                    self.enter_pursuit(id, cx);
                }
            }
            Notice::Glance(at, ticks) => {
                if !matches!(self.goal, Goal::Combat(_)) {
                    self.glance_at(at, ticks, cx);
                }
            }
            Notice::Knowledge { id, degrade, event } if cx.perception.non_combatant => {
                self.noncombatant_knowledge(id, degrade, event, cx)
            }
            Notice::Knowledge { id, degrade, event } => match self.goal {
                Goal::Pursuit(_) => self.pursuit_knowledge(id, degrade, cx),
                Goal::Combat(_) => self.combat_knowledge(id, degrade, event, cx),
                _ => {}
            },
            Notice::Startle(_) => {}
        }
    }

    /// One tick of the current goal.
    pub fn update(&mut self, cx: &mut Ctx) {
        self.press = 0;
        self.aim = None;
        self.trigger = false;
        self.anim_request = None;
        self.heal = 0;
        self.fight_mode = false;
        self.give_invisibility = 0;
        self.teleport_now = None;
        self.hold_height = None;
        self.clear_stun = false;
        self.extra_spread = 0.0;
        self.aiming_weapon = self.aims_weapon_now(cx);
        if let Some(Glance { ticks: t, .. }) = &mut self.glance {
            *t = t.saturating_sub(1);
            if *t == 0 {
                self.glance = None;
            }
        }
        if matches!(self.goal, Goal::None) {
            self.return_to_job(true, false, cx);
        }
        // Fighting on the way to an alarm: back to the alarm in time.
        if self.alarm_console.is_some()
            && !matches!(self.goal, Goal::Alarm(_))
            && self.fight_timer > 0
        {
            self.fight_timer -= 1;
            if self.fight_timer == 0 {
                self.alarm_setup(None, cx);
            }
        }
        // Where its patrol has it.
        if matches!(self.goal, Goal::Job) {
            if let Job::Patrol(p) = &self.job {
                if p.return_to.is_none() && p.on_path {
                    self.job_location = Some(cx.feet);
                }
            }
        }
        match self.goal {
            Goal::Job => {
                if matches!(self.job, Job::Patrol(_)) {
                    self.patrol_update(cx);
                }
            }
            Goal::Pursuit(_) => self.pursuit_update(cx),
            Goal::Combat(_) => self.combat_update(cx),
            Goal::Panic(_) => self.panic_update(cx),
            Goal::Path(_) => self.patrol_update(cx),
            Goal::Alarm(_) => self.alarm_update(cx),
            Goal::Idle | Goal::None | Goal::Neutral => {}
        }
        let hurry =
            matches!(&self.goal, Goal::Pursuit(p) if p.mode == PursuitMode::GoTo && p.running);
        let pace = self.mode.pace(cx.perception.alert, hurry);
        self.pace = pace;
        if let Some(n) = self.nav.as_mut() {
            n.set_pace(pace);
        }
        cx.perception.locked = match (&self.goal, &self.job) {
            (Goal::Job, Job::Patrol(p)) => p.locked,
            (Goal::Path(p), _) => p.locked,
            _ => false,
        };
    }

    /// This tick's movement for a body at `feet` facing `facing`, plus
    /// buttons to press.
    pub fn orders(&mut self, feet: Vec3, facing: f32, now: u64) -> (Orders, u32) {
        // (The movement modifiers are added onto this by the brain, which
        // knows what the body keeps meeting.)
        let mut o = match self.nav.as_mut() {
            Some(n) => n.orders(feet, facing, now),
            None => Orders::default(),
        };
        // (Turning on the spot to set off belongs to the walk.)
        let walking = self
            .nav
            .as_ref()
            .is_some_and(|n| matches!(n.state, NavState::Following | NavState::Planning));
        if o.direction == Direction::Stopped && !walking {
            // Standing, a creeping AI still holds crouch (`AI2rExecutor_Update`
            // adds its mode's key whichever way it moves). (Walk's key, held
            // standing, isn't: a melee fight overrides the keys there, and
            // ours presses on top.)
            if self.pace == Pace::Creep {
                o.pace = Pace::Creep;
            }
            let arrived_facing = self.dest.and_then(|d| d.face).filter(|_| {
                matches!(self.nav.as_ref().map(|n| &n.state), Some(NavState::Arrived))
                    || self
                        .dest
                        .is_some_and(|d| (d.at - feet).with_y_zero().length() <= d.within.max(3.0))
            });
            if let Some(f) = arrived_facing {
                o.face = Some(f);
            } else {
                let (want, range) = match (self.glance, self.look) {
                    (Some(g), _) => (Some(g.yaw), STANDING_GLANCE_RANGE),
                    (None, Look::At(p) | Look::Char(_, p)) => {
                        (Some(yaw_toward(feet, p)), self.look_range())
                    }
                    (None, Look::Dir(d)) => (Some(d), self.look_range()),
                    (None, Look::None) => (None, 0.0),
                };
                self.eye = want.map(|w| facing + relative(w - facing).clamp(-range, range));
                if let Some(w) = want {
                    let from = self.turning_to.unwrap_or(facing);
                    if relative(w - from).abs() > range {
                        self.turning_to = Some(w);
                    }
                }
                if let Some(t) = self.turning_to {
                    o.face = Some(t);
                    if relative(t - facing).abs() <= MAX_TURN {
                        self.turning_to = None;
                    }
                }
            }
        } else {
            self.turning_to = None;
            // On the move it looks where it goes (glancing aside a little).
            let range = STANDING_LOOK_RANGE;
            self.eye = self
                .glance
                .map(|g| facing + relative(g.yaw - facing).clamp(-range, range));
        }
        (o, self.press)
    }

    /// Where it wants to aim now, from `shoulder` (`AI2rMovementState`'s
    /// aiming modes → `AI2rExecutor_AimTarget` / `_AimDirection`): its gun's
    /// barrel when shooting, else a glance, else what it looks at or the way
    /// it looks; none: it stops aiming (`AI2rExecutor_AimStop`). With how
    /// fast the aim may swing (×; pursuing, half — `AI2cPursuit_AimingSpeed`).
    pub fn aim_want(&self, shoulder: Vec3) -> Option<(Vec3, f32)> {
        if let Some(dir) = self.aim {
            return Some((dir, self.aim_speed));
        }
        let speed = if matches!(self.goal, Goal::Pursuit(_)) {
            0.5
        } else {
            1.0
        };
        let yaw = |y: f32| Vec3::new(y.sin(), 0.0, y.cos());
        let dir = match (self.glance, self.look) {
            (Some(g), _) => yaw(g.yaw),
            (None, Look::At(p) | Look::Char(_, p)) => p - shoulder,
            (None, Look::Dir(d)) => yaw(d),
            (None, Look::None) => return None,
        };
        Some((dir, speed))
    }

    fn look_range(&self) -> f32 {
        match &self.goal {
            Goal::Pursuit(_) => PURSUIT_AIM_RANGE,
            Goal::Combat(_) => 10.0 * PI / 180.0,
            Goal::Panic(_) => PANIC_AIM_RANGE,
            _ => STANDING_LOOK_RANGE,
        }
    }

    // --- patrol -----------------------------------

    // --- pursuit ---------------------------------

    // --- combat -----------------------------------

    // --- alarm --------------------------------------
}

impl Agent {
    // --- panic ----------------------------
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_follows_the_alert_and_hurry() {
        assert_eq!(MoveMode::ByAlert.pace(Alert::Lull, true), Pace::Walk);
        assert_eq!(MoveMode::ByAlert.pace(Alert::Medium, true), Pace::Run);
        assert_eq!(MoveMode::ByAlert.pace(Alert::Combat, false), Pace::Walk);
        assert_eq!(MoveMode::Run.pace(Alert::Lull, false), Pace::Run);
        assert_eq!(MoveMode::Creep.pace(Alert::High, true), Pace::Creep);
    }
}
