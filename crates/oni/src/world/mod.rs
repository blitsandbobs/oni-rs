//! The **world**: the set of [`Fighter`]s sharing one level, plus the shared
//! resources needed to spawn more of them. Both front-ends (play mode and the
//! Lua harness) build a `World` and advance it a tick at a time
//! ([`World::step`]: input, AI, moves, blows, weapons, effects).
//!
//! A spawnable character is a [`CharClass`]: loaded once, shared by every
//! character of that class through an `Rc`. Spawning builds a fresh physics
//! capsule + state machine — cheap, so Lua can spawn a training dummy (or
//! several) at runtime.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use glam::Vec3;
use oni_geom::objanim::ObjectAnimation;

use crate::ai::avoid::With;
use crate::ai::goals::ClassCombat;
use crate::ai::level::LevelAi;
use crate::ai::melee::brain;
use crate::ai::melee::brain::{Difficulty, Melee};
use crate::ai::melee::fight::Fights;
use crate::ai::melee::profile::Profile;
use crate::ai::perception::{Perception, Relation, Stimulus, Team};
use crate::ai::Span;
use crate::ai::{perception, ranged, Brain};
use crate::anim::aim;
use crate::anim::collection::AnimCollection;
use crate::anim::input::key;
use crate::anim::motion::ClassTuning;
use crate::anim::skel::Character;
use crate::app::game::Persist;
use crate::audio::anim_sounds::AnimSounds;
use crate::audio::Audio;
use crate::hud::Hud;
use crate::nav::dynamic::Obstructions;
use crate::nav::Navigation;
use crate::particles::glass::{Blast, Pane};
use crate::particles::Handle;
use crate::quirks::Quirks;
use crate::render::texanim::TexAnim;
use crate::{anim, geom, Mesh};
use agents::AgentView;
use chrphys::Env;
use consoles::Console;
use decal::Shadow;
use doors::Doors;
use fighter::{Fighter, Opponent};
use glass::Glass;
use impacts::{ClassSounds, Impacts};
use neutral::behavior;
use neutral::behavior::Behavior;
use quads::Quads;

pub use hud::hit_quadrant;
pub use voices::{speech, vocal, Line, PainState, Speech};
pub use weapons::{Armory, Item, SightTarget, POWERUPS};

mod agents;
pub mod anim_particles;
mod body_point;
pub mod camera;
pub mod cheats;
pub mod chrphys;
pub mod classes;
mod combat;
pub mod consoles;
pub mod corpses;
pub mod cutscene;
pub mod decal;
pub mod doors;
mod draws;
mod env_particles;
pub mod fighter;
pub mod flow;
pub mod fog;
pub mod glass;
mod hud;
mod hypo;
pub mod impacts;
pub mod input;
pub mod lasers;
mod lens;
pub mod magic;
pub mod neutral;
mod objects;
mod objects_sound;
pub mod objphys;
mod obstructions;
mod orders;
mod particle_sounds;
mod perceive;
mod projectile_alerts;
pub mod quads;
pub mod skip;
pub mod timer;
mod turrets;
mod voices;
pub mod weapons;
pub mod wounds;

/// A noise: its kind, where,
/// how far it carries for a hearer of acuity 1, who made it and whom it
/// concerns.
#[derive(Clone, Copy, Debug)]
pub struct Sound {
    pub stimulus: Stimulus,
    pub at: Vec3,
    pub volume: f32,
    pub maker: Option<usize>,
    pub other: Option<usize>,
}

/// A character class (`ONtCharacterClass`): what every character of the
/// class shares — its body, animations, tuning, AI settings, sounds. Loaded
/// once ([`Classes::char_class`]); each [`Fighter`] holds it in an `Rc`.
pub struct CharClass {
    /// The class's name (`ONCC`).
    pub name: Rc<str>,
    pub model: usize,
    /// Its super particles: class and body part (`ONtCharacterParticle`).
    pub super_particles: Rc<Vec<(String, usize)>>,
    /// All its class's particles (what its animations attach).
    pub class_particles: Rc<Vec<anim_particles::ClassParticle>>,
    /// Its low body's model, for the magic effects (if converted).
    pub magic_model: Option<usize>,
    pub character: Rc<Character>,
    pub anims: Rc<AnimCollection>,
    /// The character class's tuning (fight stance, idle, jump, fall damage).
    pub tuning: ClassTuning,
    /// How its AI fights hand to hand, and how long it lies dazed (ticks).
    pub melee: Option<Rc<Profile>>,
    pub daze: Span<u32>,
    /// How it sees, hears and remembers.
    pub perception: perception::Tuning,
    /// Its combat timings (for goals).
    pub class_combat: ClassCombat,
    /// A non-player body is removed this long after death (0: it stays).
    pub death_delete: u32,
    /// Its aiming screens (upper-body aim poses).
    pub aiming: Rc<Vec<aim::Screen>>,
    /// How its AI shoots: skill per weapon slot, and targeting settings.
    pub shooting: Rc<Vec<ranged::Skill>>,
    pub targeting: ranged::Params,
    /// Its say in its impacts: steps, blows.
    pub sounds: Rc<ClassSounds>,
    /// The class's shadow.
    pub shadow: Option<Rc<Shadow>>,
}

#[cfg(test)]
impl CharClass {
    /// A class with only a body and animations (default tuning, no AI
    /// settings, no sounds), for tests.
    pub fn bare(character: Rc<Character>, anims: Rc<AnimCollection>) -> Rc<CharClass> {
        Rc::new(CharClass {
            name: Rc::from(""),
            model: 0,
            super_particles: Default::default(),
            class_particles: Default::default(),
            magic_model: None,
            character,
            anims,
            tuning: ClassTuning::default(),
            melee: None,
            daze: Span::new(60, 100),
            perception: Default::default(),
            class_combat: Default::default(),
            death_delete: 0,
            aiming: Default::default(),
            shooting: Default::default(),
            targeting: Default::default(),
            sounds: Default::default(),
            shadow: None,
        })
    }
}

/// A dead body settles (`ONcCharacterFlag_Dead_3_Cosmetic`) once it has lain
/// still this many ticks running, or been dying this long (15 s — it then
/// makes no corpse either); falling this long after death, it makes none.
const SETTLE_STILL: u32 = 120;
const SETTLE_DYING: u32 = 60 * 15;
const FALL_NO_CORPSE: u16 = fighter::MAX_AIR_FRAMES + 30;

/// The player's index in [`World::fighters`]: the first fighter spawned is
/// the player, and fighters are never removed (a deleted one is `gone`).
pub const PLAYER: usize = 0;

/// All fighters in the level + the static collision mesh new capsules resolve
/// against. Fighter [`PLAYER`] is the player.
pub struct World {
    pub fighters: Vec<Fighter>,
    /// Reproduce the original's known bugs (`--faithful`)?
    pub quirks: Quirks,
    /// The level's navigation data (rooms, portals, grids), if it has any.
    pub nav: Option<Rc<Navigation>>,
    /// Whether the cheat codes may work (told by whoever opens a level).
    pub cheats_permitted: bool,
    /// The playthrough bot playing her, when a route has started it
    /// (`src/bot/`).
    pub bot: Option<crate::bot::Bot>,
    /// The level's folder (`levels/NN`), if known.
    pub level_dir: PathBuf,
    /// The level's consoles.
    pub consoles: Vec<Console>,
    /// The level's neutral behaviours, by id, and the interactions under
    /// way, by character (`world/neutral/`).
    pub neutrals: HashMap<u16, Rc<Behavior>>,
    /// The level's pre-placed corpses.
    pub corpses: corpses::Corpses,
    /// The frame clock.
    pub clock: cutscene::Clock,
    /// The cheat codes typed and their toggles.
    pub cheats: cheats::Cheats,
    /// The level's doors (`world/doors.rs`).
    pub doors: Doors,
    /// The game camera (`world/camera.rs`), and what it sees through.
    pub camera: camera::GameCamera,
    pub see_through: camera::SeeThrough,
    /// The level parts scripts have hidden or shaded (`env_show`,
    /// `env_shade`).
    pub parts: EnvParts,
    /// Where the level stands (`world/flow.rs`).
    pub progress: flow::Progress,
    /// The HUD (`hud/`, `world/hud.rs`).
    pub hud: Hud,
    /// The overall volume the pause screen will restore.
    pub pause_volume: f32,
    /// The game settings' hypo values (`world/hypo.rs`).
    pub hypo: hypo::HypoSettings,
    /// The countdown timer (`world/timer.rs`), and the script of one just
    /// run out (the mission runs it).
    pub timer: Option<timer::Timer>,
    /// The fog (`world/fog.rs`).
    pub fog: fog::FogState,
    /// The level's placed objects (`world/objects.rs`).
    pub placed: objects::Placed,
    /// The player's input gates (`world/input.rs`).
    pub input: input::InputGate,
    /// The player's name (its level placement's).
    pub player_name: String,
    /// The level's AI data: placed characters, patrol paths, flags, combat
    /// profiles.
    pub level_ai: Rc<LevelAi>,
    pub(crate) now: i64,
    rng: u32,
    /// Guns and their shots' particle classes.
    pub armory: Armory,
    /// The level's breakable glass panes (`world/glass.rs`).
    pub glass: Glass,
    /// The level's turrets.
    pub turrets: Vec<turrets::Turret>,
    /// Sound.
    pub audio: Audio,
    /// The level's quads (decals are laid on them; `levels/NN/quads.bin`).
    pub quads: Quads,
    /// The cutscene on, if any (`world/cutscene.rs`).
    pub cutscene: cutscene::Cutscene,
    /// What the AI shares: fights, noises, obstructions, the agents' view.
    pub ai: SharedAi,
    /// The data loaded once for effects and sound (`common/`, the level's).
    pub(crate) assets: Assets,
    /// What the world hands its caller: script calls, a timer's script,
    /// what to keep between runs.
    pub outbox: Outbox,
    /// The level's laser triggers and their beams.
    pub lasers: lasers::Lasers,
    /// The level's environmental particles.
    pub(crate) env_particles: env_particles::EnvParticles,
    /// The particles' own sounds.
    particle_audio: particle_sounds::ParticleAudio,
    /// The shots followed for the alerts they give AIs they pass.
    projectile_alerts: projectile_alerts::ProjectileAlerts,
    /// The lens flares' fades (`world/lens.rs`).
    pub lens: HashMap<Handle, lens::LensFade>,
}

/// What the AI shares across characters.
#[derive(Default)]
pub struct SharedAi {
    /// Who is fighting whom (attack slots).
    pub fights: Fights,
    /// How sharp the AI is.
    pub difficulty: Difficulty,
    /// The rooms' pathfinding obstructions (`world/obstructions.rs`), and
    /// this tick's snapshot of what decides whether they block.
    pub obstructions: Obstructions,
    obstruction_tick: Option<obstructions::TickSnapshot>,
    /// What agents see of each other during the goals' pass (`run_agents`).
    agent_view: Option<AgentView>,
    /// Noises made since the last perception pass.
    pub sounds: Vec<Sound>,
    /// A boss battle on (`ai2_boss_battle`): bosses go after bosses.
    pub boss_battle: bool,
    /// Every AI made passive (`ai2_allpassive`): turrets hold fire too.
    pub all_passive: bool,
    /// The neutral interactions under way, by character (`world/neutral/`).
    pub(crate) neutral_runs: HashMap<usize, neutral::Run>,
}

/// What a tick's first half leaves its second ([`World::step_minds`]):
/// the player's controls, and the melee AIs' decisions.
pub struct Minds {
    controls: u32,
    decisions: Vec<Option<brain::Output>>,
}

/// The data loaded once for effects and sound.
#[derive(Default)]
pub(crate) struct Assets {
    /// What impacts sound like (`common/impacts.json`), and moves
    /// (`common/anim_sounds.json`).
    pub impacts: Option<Rc<Impacts>>,
    pub anim_sounds: Option<Rc<AnimSounds>>,
    /// The game's event and condition sounds, and the object classes'.
    pub game_sounds: objects_sound::GameSounds,
    /// Health → colour (`game_settings.json`): melee flashes' tint.
    pub health_color: Vec<(f32, u32)>,
    /// The textures drawn glowing (`texture_flags.json`).
    pub additive_textures: HashSet<String>,
    /// The animated textures, by file stem (`texanim`).
    pub texture_anims: HashMap<String, TexAnim>,
    /// The magic effects' textures: shield, super shield, invisibility.
    pub magic_textures: [Option<PathBuf>; 3],
}

/// What the world hands whoever runs it.
#[derive(Default)]
pub struct Outbox {
    /// Script functions to run (consoles' events, neutrals'), with their
    /// arguments.
    pub script_calls: Vec<ScriptCall>,
    /// The script of a countdown timer just run out (the mission runs it).
    pub timer_expired: Option<String>,
    /// What to keep between runs, for whoever runs it to write
    /// (`game::persist`).
    pub persist: Vec<Persist>,
}

/// A script function to run, with its arguments.
#[derive(Clone, Debug)]
pub struct ScriptCall {
    pub name: String,
    pub args: Vec<String>,
}

/// The level parts scripts have changed, by script reference.
#[derive(Clone, Debug, Default)]
pub struct EnvParts {
    /// Hidden (`env_show`).
    pub hidden: HashSet<u32>,
    /// Shaded flat (`env_shade`).
    pub shades: HashMap<u32, [f32; 3]>,
}

impl World {
    /// An empty world over the given level collision mesh.
    pub fn new() -> World {
        World {
            fighters: Vec::new(),
            ai: SharedAi::default(),
            assets: Assets::default(),
            outbox: Outbox::default(),
            lasers: Default::default(),
            env_particles: Default::default(),
            particle_audio: Default::default(),
            projectile_alerts: Default::default(),
            lens: Default::default(),
            quirks: Quirks::FIXED,
            nav: None,
            cheats_permitted: false,
            level_ai: Default::default(),
            player_name: "player".into(),
            level_dir: Default::default(),
            consoles: Vec::new(),
            neutrals: Default::default(),
            corpses: Default::default(),
            cheats: Default::default(),
            doors: Default::default(),
            camera: Default::default(),
            hud: Default::default(),
            hypo: Default::default(),
            timer: None,
            pause_volume: 1.0,
            fog: Default::default(),
            placed: Default::default(),
            now: 0,
            rng: 0x9E37_79B9,
            armory: Armory::default(),
            glass: Default::default(),
            see_through: Default::default(),
            parts: Default::default(),
            progress: Default::default(),
            clock: Default::default(),
            input: Default::default(),
            cutscene: Default::default(),
            turrets: Vec::new(),
            audio: Audio::empty(),
            bot: None,
            quads: Default::default(),
        }
    }

    /// Spawns a fighter of `kind` with its pelvis origin at `pos`, facing
    /// `facing_yaw` (radians). `passive`: it starts passive (a training
    /// dummy). The first fighter spawned is the player ([`PLAYER`]). Returns the new fighter's index.
    pub fn spawn(
        &mut self,
        class: &Rc<CharClass>,
        pos: Vec3,
        facing_yaw: f32,
        passive: bool,
    ) -> usize {
        let player = self.fighters.is_empty();
        let f = Fighter::new(class.clone(), pos, facing_yaw, passive, player, self.quirks);
        self.add_spawned(f, class)
    }

    /// Spawns a fighter of `kind` standing at `feet`, as a level's
    /// placements and flags put characters (`ONrGameState_NewCharacter`:
    /// its location is the feet, then snapped to the floor).
    pub fn spawn_standing(&mut self, class: &Rc<CharClass>, feet: Vec3, facing_yaw: f32) -> usize {
        let player = self.fighters.is_empty();
        let mut f = Fighter::new(class.clone(), feet, facing_yaw, false, player, self.quirks);
        f.teleport(feet);
        self.add_spawned(f, class)
    }

    /// A new fighter joins: on the floor under it, sized, its perception
    /// and movement started.
    fn add_spawned(&mut self, mut f: Fighter, class: &Rc<CharClass>) -> usize {
        let player = f.player;
        // Placed on the floor under it.
        if !self.quads.quads.is_empty() {
            f.snap_to_floor(&self.quads);
        }
        // Its size, drawn from its class's range (`ONrGameState_NewCharacter`;
        // a port choice: a class of one size draws no roll, where the
        // original's `UUmRandomRangeFloat` always takes one).
        let (lo, hi) = (class.tuning.scale_low, class.tuning.scale_high);
        if lo != hi {
            let r = self.roll();
            f.set_scale(lo + (hi - lo) * r);
        } else {
            f.set_scale(lo);
        }
        f.ai.melee_profile = class.melee.clone();
        f.death.delete = class.death_delete;
        if !player {
            f.ai.perception = Some(Perception::new(class.perception, Team::Syndicate));
        }
        self.fighters.push(f);
        let id = self.fighters.len() - 1;
        // An AI's movement starts up: out of any obstruction it stands in
        // (`AI2rMovementState_Initialize`); then its room's obstructions are
        // made again before next used (`ONrGameState_NewActiveCharacter` →
        // `PHrFlushDynamicGrid`).
        if !player {
            self.step_out_of_obstruction(id);
        }
        if let Some(room) = self
            .nav
            .as_ref()
            .and_then(|n| n.room_at(self.fighters[id].feet()))
        {
            self.ai.obstructions.flush(room);
        }
        id
    }

    /// Makes fighter `id` fight fighter `target` with its class's melee AI.
    /// Returns false when its class has no melee profile.
    pub fn fight(&mut self, id: usize, target: usize) -> bool {
        let Some(f) = self.fighters.get_mut(id) else {
            return false;
        };
        let Some(profile) = f.ai.melee_profile.clone() else {
            return false;
        };
        let m = Melee::new(profile, target, f.class.daze, id as u32 * 7919 + 1);
        f.ai.brain = Some(Brain::Melee(Box::new(m)));
        // It knows exactly where its target is (the original's "magic
        // awareness" of an ordered attack).
        let (team, now) = (
            self.fighters.get(target).map(|t| (t.team(), t.feet())),
            self.now as u64,
        );
        if let (Some((team, feet)), Some(p)) = (team, self.fighters[id].ai.perception.as_mut()) {
            p.force_target(target, team, feet, now);
        }
        true
    }

    /// How many ticks to run this frame (`iComputeDeltaTicks`), with
    /// `available` passed on the clock: at most 6 — the rest dropped (the
    /// game slows) unless a cutscene keeps up with the clock, owing them to
    /// the next frame (more than 5 s owed is given up). A `cutscene_sync`
    /// mark clears what is owed.
    pub fn frame_ticks(&mut self, available: u32) -> u32 {
        const MAX_TICKS_PER_FRAME: u32 = 6;
        let mut timing = available;
        if self.clock.sync && self.clock.behind > 0 {
            if self.clock.behind > 60 * 5 {
                eprintln!("frames: {} ticks behind, out of sync", self.clock.behind);
            } else {
                timing += self.clock.behind;
            }
            self.clock.behind = 0;
        }
        let engine = timing.min(MAX_TICKS_PER_FRAME);
        if self.clock.sync {
            self.clock.behind = timing - engine;
        }
        engine
    }

    /// How much slower than the clock the game runs: 2 in slow motion
    /// (`slowmo`, the `carousel` cheat), else 1.
    pub fn time_scale(&self) -> f32 {
        if self.clock.slowmo > 0 || self.cheats.slow_motion {
            2.0
        } else {
            1.0
        }
    }

    /// `env_shade a b r g b`: the level parts with script references `a`–`b`
    /// shaded flat in this colour (each 0–1, kept to 8 bits).
    pub fn env_shade(&mut self, a: u32, b: u32, rgb: [f32; 3]) {
        let (lo, hi) = (a.min(b), a.max(b));
        let shade = rgb.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() / 255.0);
        let refs: BTreeSet<u32> = self
            .quads
            .quads
            .iter()
            .filter_map(|q| q.env_ref)
            .filter(|r| (lo..=hi).contains(r))
            .collect();
        for r in refs {
            self.parts.shades.insert(r, shade);
        }
    }

    /// `particle_temp_kill`: the temporary particles go.
    pub fn kill_temporary_particles(&mut self) {
        self.with_shots(|a, host| a.particles.kill_temporary(host));
    }

    /// The tick now (the clock the traces print: `ONI_TRACE_SHOTS`,
    /// `ONI_TRACE_COMMANDS`).
    pub fn tick(&self) -> u64 {
        self.now as u64
    }

    /// A roll in `[0, 1)` for others (`UUrLocalRandom`'s uses).
    pub fn roll(&mut self) -> f32 {
        self.random()
    }

    /// Reseeds the world's rolls (0: as a new world starts).
    pub fn reseed(&mut self, n: u32) {
        self.rng = (0x9E37_79B9 ^ n.wrapping_mul(0x85EB_CA6B)).max(1);
    }

    /// A roll in `[0, 1)`.
    fn random(&mut self) -> f32 {
        self.percent() / 100.0 + (self.percent() / 10_000.0)
    }

    /// A roll in `[0, 100)`.
    fn percent(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x % 100) as f32
    }

    /// Loads a level's data for its AI and scripts: placed characters,
    /// paths, flags, films, combat profiles, consoles.
    pub fn load_level(&mut self, level_dir: &Path) {
        self.level_dir = level_dir.to_path_buf();
        // (Each level starts from the draw engine's fog.)
        self.fog = Default::default();
        self.level_ai = Rc::new(LevelAi::load(level_dir, &level_dir.join("../../common")));
        self.consoles = consoles::load(level_dir);
        // (Cheats: as whoever opened the level permits — `game::cheats_permitted`.)
        self.cheats.allowed = self.cheats_permitted;
        self.neutrals = behavior::load(level_dir);
        self.corpses = corpses::load(level_dir);
        // (Q21: the shipped array holds 20 bodies in all.)
        if !self.quirks.corpse_limit_20() {
            self.corpses.max = self.corpses.max.max(corpses::FIXED_MAX);
        }
        self.doors = Doors::load(level_dir);
        self.lasers.list = lasers::load(level_dir);
        self.placed.setups = objects::load(level_dir);
        self.placed.list.clear();
        let level = level_dir
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        self.hud = Hud::load(&level_dir.join("../../common"), level);
    }

    /// An object animation by name (exactly, else ignoring case, as the
    /// original's template names go).
    pub fn object_anim(&self, name: &str) -> Option<Rc<ObjectAnimation>> {
        self.placed
            .anims
            .get(name)
            .or_else(|| {
                self.placed
                    .anims
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, a)| a)
            })
            .cloned()
    }

    /// Whether the segment from `a` to `b` meets an animating object
    /// (`AMrRayToObject`): a placed object's sphere, or the leaf of a door
    /// that isn't closed (its leaves are objects then, met by their boxes).
    pub fn segment_meets_object(&self, a: Vec3, b: Vec3) -> bool {
        self.doors
            .boxes
            .iter()
            .any(|d| d.solid && d.meets_segment(a, b))
            || (0..self.placed.list.len()).any(|k| {
                geom::segment_meets_sphere(
                    a,
                    b,
                    self.object_matrix(k).w_axis.truncate(),
                    self.placed.setups[self.placed.list[k].setup].radius,
                )
            })
    }

    /// The nearest placed object along a ray (`AMrRayToObject`, unit `dir`,
    /// out to `max`): the distance to where it meets the first one's sphere
    /// — 0 when it starts inside one, as shipped. (Door leaves are met as
    /// the level's door boxes.)
    pub fn ray_to_object(&self, from: Vec3, dir: Vec3, max: f32) -> Option<f32> {
        (0..self.placed.list.len())
            .filter_map(|k| {
                let c = self.object_matrix(k).w_axis.truncate();
                let r = self.placed.setups[self.placed.list[k].setup].radius;
                match geom::ray_sphere(from, dir, c, r)? {
                    geom::Entry::Inside => Some(0.0),
                    geom::Entry::At(t) => Some(t),
                }
            })
            .filter(|&t| t <= max)
            .min_by(f32::total_cmp)
    }

    /// A level quad's material (its texture's).
    pub(crate) fn quad_material(&self, q: u32) -> Option<u16> {
        let quad = self.quads.quads.get(q as usize)?;
        self.assets
            .impacts
            .as_ref()?
            .texture_material(self.quads.textures.get(quad.texture as usize)?)
    }

    /// The level's glass panes (`crate::glass_parts`): solid until broken.
    pub fn attach_glass(&mut self, panes: Vec<(u32, Option<u32>, Mesh)>) {
        self.glass = Glass::new(panes);
    }

    /// Pane `k` struck hard enough: broken, and burst into shards
    /// (`particles::glass`) — at the original's highest detail (graphics quality
    /// isn't applied yet, #37).
    pub(crate) fn shatter(&mut self, k: usize, damage: f32, blast: Option<Blast>) {
        let Some(quad) = self.glass.panes.get(k).map(|p| p.quad) else {
            return;
        };
        if !self.glass.set(k, true, &mut self.quads) {
            return;
        }
        let Some(class) = self.armory.particles.classes.get("glass_shard") else {
            return;
        };
        let Some(q) = self.quads.quads.get(quad as usize) else {
            return;
        };
        let (normal, d) = self.quads.plane(q.plane);
        let pane = Pane {
            corners: std::array::from_fn(|i| self.quads.corner(q, i)),
            normal,
            d,
        };
        self.with_shots(|a, host| {
            a.particles
                .break_glass(class, &pane, damage, blast, 2, host)
        });
    }

    /// How many of the script references `from..=to` have no unbroken
    /// pane left (`env_broken`).
    pub fn env_broken(&self, from: u32, to: u32) -> u32 {
        self.glass.env_broken(from, to)
    }

    /// `env_show ref on`: shows or hides a level part — drawn, solid and
    /// blocking sight only while shown (the original flags its quads as
    /// broken glass).
    pub fn env_show(&mut self, r: u32, on: bool) {
        if on {
            self.parts.hidden.remove(&r);
        } else {
            self.parts.hidden.insert(r);
        }
        for q in self.quads.quads.iter_mut().filter(|q| q.env_ref == Some(r)) {
            if on {
                q.flags &= !quads::flag::BROKEN_GLASS;
            } else {
                q.flags |= quads::flag::BROKEN_GLASS;
            }
        }
        // (Hiding glass is breaking it, as in the original; showing mends it.)
        self.glass.show_part(r, on, &mut self.quads);
    }

    /// The name scripts know fighter `i` by.
    pub fn name_of(&self, i: usize) -> String {
        match self.fighters.get(i).and_then(|f| f.ai.brain.as_ref()) {
            Some(Brain::Agent(a)) => a.name.clone(),
            _ if i == PLAYER => self.player_name.clone(),
            _ => format!("fighter{i}"),
        }
    }

    /// Switches every fighter (and future spawns) between fixed and faithful
    /// handling of the original's known bugs.
    pub fn set_quirks(&mut self, quirks: Quirks) {
        self.quirks = quirks;
        self.hud.stretch_portraits = quirks.portraits_stretched();
        for f in &mut self.fighters {
            f.quirks = quirks;
        }
    }

    /// The player fighter, if one is spawned yet.
    pub fn player(&self) -> Option<&Fighter> {
        self.fighters.get(PLAYER)
    }

    pub fn player_mut(&mut self) -> Option<&mut Fighter> {
        self.fighters.get_mut(PLAYER)
    }

    /// The indices of every fighter but the player.
    pub fn non_players(&self) -> std::ops::Range<usize> {
        PLAYER + 1..self.fighters.len()
    }

    /// Advances one tick: the player from `controls`, everyone
    /// else idle; then melee hits between them are resolved and the chosen
    /// reactions played.
    pub fn step(&mut self, controls: u32) {
        let minds = self.step_minds(controls);
        self.step_bodies(minds);
    }

    /// A tick's first half: the clocks and consoles, then what everyone
    /// notices and decides (`AI2rUpdateAI`). The level's
    /// scripts run before the second half, as in the original's heartbeat.
    pub fn step_minds(&mut self, controls: u32) -> Minds {
        // The level's environmental particles come at its start, before its
        // scripts first run (`EPrLevelStart`).
        if !self.env_particles.started {
            self.env_particles.started = true;
            self.env_particles_start();
        }
        self.now += 1;
        if self.cutscene.on {
            self.cutscene.ticks += 1;
        }
        self.fog.tick();
        let controls = controls | crate::bot::keys(self);
        let mut controls = self.player_input(controls);
        for i in 0..self.fighters.len() {
            self.console_tick(i);
        }
        if self.player().is_some_and(|p| p.console.is_some()) {
            controls = 0;
        }
        self.perceive();
        self.run_agents();
        self.neutral_tick();
        crate::bot::tick(self);
        self.plan_paths();
        self.lift_places();
        self.track_looks();
        let mut decisions = self.melee_decisions();
        crate::bot::decide(self, &mut decisions);
        self.melee_throw_orders(&decisions);
        Minds {
            controls,
            decisions,
        }
    }

    /// A tick's second half: everyone moves, fights and shoots
    /// (`ONrGameState_UpdateCharacters`), then the rest of the world.
    pub fn step_bodies(&mut self, minds: Minds) {
        let Minds {
            controls,
            mut decisions,
        } = minds;
        // (Those the scripts spawned between the halves decided nothing.)
        decisions.resize(self.fighters.len(), None);
        // The doors, then the characters, then the objects and lasers, as
        // in the original's heartbeat.
        self.doors_tick();
        let moves = self.plan_moves(controls, &decisions);
        self.commit_moves(moves);
        self.objects_tick();
        self.lasers_tick();
        self.start_throws();
        for f in &mut self.fighters {
            f.apply_reaction();
        }
        // Turrets, then guns and shots: the player's buttons, the AIs' triggers.
        self.turrets_tick();
        let mut gun_controls = self.ai_guns();
        if let Some(c) = gun_controls.first_mut() {
            *c = controls;
            // (The AI driving the player pulls her trigger, reloads, stows,
            // draws and drops as her buttons would.)
            if self.input.ai_control {
                if let Some(d) = decisions.get(PLAYER).copied().flatten() {
                    let gun = key::FIRE1 | key::FIRE2 | key::RELOAD | key::SWAP | key::DROP;
                    *c |= (d.held | d.pressed) & gun;
                }
            }
        }
        // (A film's buttons fire its actor's gun.)
        for (c, f) in gun_controls.iter_mut().zip(&self.fighters) {
            if let Some(keys) = f.film_keys {
                *c = keys;
            }
        }
        self.weapons_tick(&gun_controls);
        self.settle_dead();
        self.remove_deleted_dead();
        self.corpses_tick();
        self.fighter_sounds();
        self.listen();
        self.particle_sounds();
        self.voices_tick();
        self.timer_tick();
        self.conditions_tick();
        self.audio.tick(Some(&self.quads));
        self.cheats_tick();
        self.anim_particles_tick();
        self.clock.slowmo = self.clock.slowmo.saturating_sub(1);
        for i in 0..self.fighters.len() {
            self.inventory_tick(i);
            self.super_tick(i);
            self.teleport_tick(i);
            self.magic_tick(i);
        }
        self.hud_tick();
        self.camera_tick();
        self.lens_tick();
    }

    /// The player's controls this tick: unless input is off, what the
    /// locked keys allow; the look, hypo and Action keys acted on (Action in
    /// reach of a console, door or neutral character uses it).
    fn player_input(&mut self, controls: u32) -> u32 {
        // The player's input: unless disabled, what the locked keys allow;
        // Action pressed by a console in reach starts using it.
        let controls = if self.input.enabled {
            controls & self.input.key_mask
        } else {
            0
        };
        // (Talking to a neutral character: what would end it, and what
        // would act, held back.)
        let controls = self.neutral_keys(controls);
        let action = controls & key::ACTION != 0 && self.input.last & key::ACTION == 0;
        self.input.last = controls;
        let mut controls = controls;
        if let Some(p) = self.player_mut() {
            p.look_tick(controls & key::LOOK != 0);
        }
        // Tab pressed: a hypo (`LIc_BitMask_Hypo`).
        if controls & key::HYPO != 0
            && self.input.last_hypo_key == 0
            && self.player().is_some_and(|p| p.alive())
        {
            self.use_hypo(0);
        }
        self.input.last_hypo_key = controls & key::HYPO;
        if action
            && self
                .player()
                .is_some_and(|p| p.console.is_none() && p.alive())
        {
            if let Some(c) = self.console_in_reach(0, false) {
                self.fighters[PLAYER].console = Some(consoles::Use::Stopping(c));
                controls &= !key::ACTION;
            } else if self.door_action(0) || self.neutral_action(0) {
                controls &= !key::ACTION;
            }
        }
        controls
    }

    fn lift_places(&mut self) {
        // Someone lifted by a weapon is pulled toward the lifter (its
        // place: the pelvis over the feet, `actual_position`).
        let places: Vec<Vec3> = self
            .fighters
            .iter()
            .map(|f| {
                let p = f.sight_points().pelvis;
                Vec3::new(p.x, f.feet().y, p.z)
            })
            .collect();
        for f in &mut self.fighters {
            f.lift.owner_at = f.lift.owner.and_then(|o| places.get(o).copied());
        }
    }

    /// Every fighter's move this tick: the player's from `controls`, the
    /// AIs' from their brains (a melee AI's decision), a console user's and
    /// a film's their own.
    fn plan_moves(
        &mut self,
        controls: u32,
        decisions: &[Option<brain::Output>],
    ) -> Vec<Option<Vec3>> {
        let feet: Vec<(usize, Vec3)> = self
            .fighters
            .iter()
            .enumerate()
            .filter(|(_, f)| f.alive())
            .map(|(i, f)| (i, f.feet()))
            .collect();
        // The player's strikes may become throws: tell it who it could throw.
        let sense = self.throw_sense(0);
        if let Some(p) = self.player_mut() {
            p.motion.throw_sense = sense;
        }
        // With a gun, the fire buttons shoot instead of striking: an empty
        // one's fire 1 press marks it so (each by its own input — a film's
        // by this tick's frame, `ONrCharacter_HandleHeartbeatInput`).
        for i in 0..self.fighters.len() {
            match self.fighters[i].film.as_ref().map(|p| p.peek()) {
                Some(keys) => self.check_empty(i, keys.unwrap_or(0)),
                None if i == PLAYER => self.check_empty(PLAYER, controls),
                None => {}
            }
        }
        let teams: Vec<_> = self.fighters.iter().map(|f| f.team()).collect();
        // (Each one's gun, as the player's: its fire buttons strike only
        // unarmed; a gun scales a film's turns.)
        let film_guns: Vec<(bool, bool, Option<f32>)> = (0..self.fighters.len())
            .map(|i| {
                let alternate = self.fighters[i].hand.is_some_and(|w| {
                    self.armory.weapons[w]
                        .class
                        .has(crate::world::weapons::gun::flag::HAS_ALTERNATE)
                });
                (self.armed(i), alternate, self.aiming_speed(i))
            })
            .collect();
        let (armed, alternate, _) = film_guns.first().copied().unwrap_or_default();
        let ai_control = self.input.ai_control;
        let mut moves: Vec<Option<Vec3>> = Vec::with_capacity(self.fighters.len());
        for (i, f) in self.fighters.iter_mut().enumerate() {
            // Who its attacks may turn toward: the living who aren't
            // friends.
            let others: Vec<Opponent> = feet
                .iter()
                .filter(|(j, _)| *j != i && teams[*j].regards(teams[i]) != Relation::Friend)
                .map(|&(j, p)| Opponent {
                    feet: p,
                    hostile: teams[i].regards(teams[j]) == Relation::Hostile,
                })
                .collect();
            // The player's fire buttons become melee while unarmed. A film
            // plays its recorded controls.
            f.film_keys = None;
            if f.console.is_some() {
                // Using a console: the console's walk and animation only.
                moves.push(f.plan(0, 0, &others));
                continue;
            }
            let (armed_i, alternate_i, speed) = film_guns[i];
            if let Some(m) = f.film_move(armed_i, alternate_i, speed, &others) {
                moves.push(m);
                continue;
            }
            let (held, pressed) = if i == PLAYER && ai_control {
                // (The AI driving the player: its melee AI's keys when it
                // fights, else where its movement takes it.)
                match decisions[i] {
                    Some(d) => {
                        f.follow(&d);
                        (d.held | d.pressed, d.pressed)
                    }
                    None => (f.npc_controls(), 0),
                }
            } else if i == PLAYER {
                (anim::input::fire_as_melee(controls, armed, alternate), 0)
            } else if let Some(d) = decisions[i] {
                f.follow(&d);
                (d.held | d.pressed, d.pressed)
            } else {
                (f.npc_controls(), 0)
            };
            moves.push(f.plan(held, pressed, &others));
        }
        moves
    }

    /// The moves carried out against each other and the level: collisions
    /// counted and told to the AI's movement, door leaves touched, loose guns
    /// pushed.
    fn commit_moves(&mut self, mut moves: Vec<Option<Vec3>>) {
        self.collide(&mut moves);
        let mut touches = Vec::new();
        // (The objects' spheres; for an AI the loose guns' too — the player
        // walks over guns, `ONrCharacter_Callback_FindPhyCollisions`.)
        let spheres = self.object_spheres();
        let n_objects = spheres.len();
        let loose: Vec<usize> = (0..self.armory.weapons.len())
            .filter(|&w| {
                self.armory.weapons[w].owner.is_none() && self.armory.weapons[w].body.is_some()
            })
            .collect();
        let with_guns: Vec<(Vec3, f32)> = spheres
            .iter()
            .copied()
            .chain(loose.iter().map(|&w| {
                (
                    self.armory.weapons[w].position,
                    self.armory.weapons[w].class.sphere_radius,
                )
            }))
            .collect();
        let mut env = Env::new(&self.quads, &self.doors.boxes);
        let mut ai_env = Env::new(&self.quads, &self.doors.boxes);
        ai_env.spheres = &with_guns;
        env.spheres = &spheres;
        let mut gun_pushes: Vec<(usize, usize, Vec3)> = Vec::new();
        for (i, (f, m)) in self.fighters.iter_mut().zip(moves).enumerate() {
            if let Some(m) = m {
                let c = f.commit(m, if f.player { &env } else { &ai_env });
                f.collisions.walls = c.walls;
                f.collisions.objects = c.objects;
                // (The AI's own movement is told what it met.)
                if matches!(
                    f.ai.brain,
                    Some(Brain::Agent(_) | Brain::GoTo(_) | Brain::Route(_))
                ) {
                    let feet = f.feet();
                    for t in &c.touches {
                        let with = match (t.wall, t.door, t.object) {
                            (Some(p), _, _) => With::Wall(p),
                            (_, Some(k), _) => With::Door(k),
                            (_, _, Some(k)) => With::Sphere(k),
                            _ => continue,
                        };
                        f.ai.avoid.notify(with, t.point, t.normal, t.d, feet);
                    }
                }
                touches.extend(
                    c.touches
                        .into_iter()
                        .filter(|t| t.door.is_some())
                        .map(|t| (i, t)),
                );
                gun_pushes.extend(
                    c.pushed
                        .iter()
                        .filter(|(k, _)| *k >= n_objects)
                        .map(|&(k, p)| (i, loose[k - n_objects], p)),
                );
            }
        }
        let fighters = &self.fighters;
        self.doors.touched(&touches, |who| fighters[who].feet());
        // Pushed guns (`WPiWeaponPhysics_Callback_ReceiveForce`): once they
        // have touched down, and not by an AI going for that very gun.
        for (who, w, push) in gun_pushes {
            let wanted = matches!(&self.fighters[who].ai.brain, Some(Brain::Agent(a)) if a.gun_wanted() == Some(w));
            let gun = &mut self.armory.weapons[w];
            if gun.hit_ground && !wanted {
                if let Some(b) = gun.body.as_mut() {
                    b.acceleration += push;
                }
            }
        }
    }

    fn settle_dead(&mut self) {
        // The dead settle (`Die_3_Cosmetic`): on the ground for over
        // `SETTLE_STILL` ticks running, or dying for `SETTLE_DYING`.
        // (Falling too long, or dying for 15 s, it makes no corpse.)
        for f in &mut self.fighters {
            // (Falling too long counts from the death on, `Dead_2_Moving`:
            // a body falling out of the world never gets to lie still.)
            // (A body that slid off an edge falls without a flight: its time
            // off the ground counts the same.)
            let air_time = f.motion.air.frames.max(f.motion.air.off_ground);
            if (f.motion.dying || f.motion.corpse) && !f.death.settled && air_time >= FALL_NO_CORPSE
            {
                f.death.no_corpse = true;
                f.death.settled = true;
                continue;
            }
            if f.motion.corpse && !f.death.settled {
                if !f.airborne() && f.motion.air.off_ground == 0 {
                    f.death.still += 1;
                } else {
                    f.death.still = 0;
                }
                f.death.moving += 1;
                f.death.settled = f.death.still > SETTLE_STILL || f.death.moving > SETTLE_DYING;
                f.death.no_corpse = f.death.moving > SETTLE_DYING;
            }
        }
    }

    fn remove_deleted_dead(&mut self) {
        // Bodies of classes that delete their dead go after the delay.
        for i in self.non_players() {
            let f = &mut self.fighters[i];
            // (Death-locked: it dies, but its body stays — `chr_death_lock`.)
            if f.gone || f.death.lock || f.death.delete == 0 || !(f.motion.dying || f.hp <= 0) {
                continue;
            }
            match f.death.timer {
                None => f.death.timer = Some(f.death.delete),
                Some(t) if t <= 1 => self.remove(i),
                Some(t) => f.death.timer = Some(t - 1),
            }
        }
    }

    /// Fighter `who`'s clip `clip` is on `frame`: its animation sound, and
    /// (a main clip's) impulses on that frame — at its feet.
    pub(crate) fn anim_sound(&mut self, who: usize, clip: usize, frame: u16, main: bool) {
        let f = &self.fighters[who];
        let c = f.motion.clip_of(clip);
        let kind = oni_schema::name(&oni_schema::ANIM_TYPES, c.anim_type).unwrap_or("");
        let damage = c.attacks.iter().map(|a| a.damage).max().unwrap_or(0);
        let mut play: Vec<String> = self
            .assets
            .anim_sounds
            .as_ref()
            .and_then(|s| {
                s.sound(
                    f.class.sounds.variant.as_deref(),
                    f.motion
                        .coll
                        .entries
                        .get(clip)
                        .map_or("", |e| e.name.as_str()),
                    kind,
                    damage,
                    frame,
                )
            })
            .map(str::to_string)
            .into_iter()
            .collect();
        if main {
            play.extend(
                c.sounds
                    .iter()
                    .filter(|(_, at)| *at == frame)
                    .map(|(n, _)| n.clone()),
            );
        }
        let at = f.feet();
        for name in play {
            self.audio
                .impulse_play(&name, Some(at), None, Some(&self.quads));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A world with nothing in it steps: every phase copes with no fighters,
    /// no level, no navigation — and asks to keep nothing.
    #[test]
    fn an_empty_world_steps() {
        let mut w = World::new();
        for _ in 0..3 {
            w.step(0);
        }
        assert_eq!(w.now, 3);
        assert!(w.outbox.persist.is_empty());
    }
}
