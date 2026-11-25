//! The HUD (`Oni_InGameUI.c`): the two rings at
//! the bottom corners — weapon, ammo, energy cells and the compass on the
//! left; health, shield, phase cloak, hypos and the hit ring on the right —
//! the message area between them, subtitles, the console strip, the
//! letterbox and screen fades. The state lives in the world (scripts and
//! play change it each tick); [`Hud::draw`] lays a frame out as overlay
//! triangles.

pub mod cinematic;
pub mod console;
pub mod help;
pub mod menu;
pub mod pause;
pub mod text;

mod draw;
mod modal;
mod rings;

pub use draw::PartSpec;
use draw::{rect, sprite, timer_draw};

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use glam::Vec3;
use oni_schema::files::{
    GameSettingsFile, MessageTable, MessagesFile, PartSpecsFile, TextureFlagsFile,
};
use text::{Align, Fonts, TextArea};

use crate::json;

/// The HUD's elements (`ONcIGUIElement_*`), as the scripts name them.
pub const ELEMENTS: [&str; 12] = [
    "health",
    "damage",
    "invis",
    "shield",
    "hypo",
    "weapon",
    "ammo",
    "compass",
    "arrow",
    "ballistic",
    "energy",
    "lsi",
];
mod el {
    pub const HEALTH: u32 = 1 << 0;
    pub const DAMAGE: u32 = 1 << 1;
    pub const INVIS: u32 = 1 << 2;
    pub const SHIELD: u32 = 1 << 3;
    pub const HYPO: u32 = 1 << 4;
    pub const WEAPON: u32 = 1 << 5;
    pub const AMMO: u32 = 1 << 6;
    pub const COMPASS: u32 = 1 << 7;
    pub const ARROW: u32 = 1 << 8;
    pub const BALLISTIC: u32 = 1 << 9;
    pub const ENERGY: u32 = 1 << 10;
    pub const LSI: u32 = 1 << 11;
}

/// The most clips, cells and hypos the rings show (`WPcMax*`), the shield's
/// full charge and the cloak's full time (ticks).
const MAX_AMMO: u16 = 6;
const MAX_CELLS: u16 = 6;
const MAX_HYPOS: u16 = 6;
pub const MAX_SHIELD: u16 = 100;
pub const MAX_INVISIBILITY: u16 = 60 * 30;
/// Below this share of health (%), the health ring throbs and the hypo
/// prompt shows (`ONcIGUI_HealthWarnLevel`).
const HEALTH_WARN: i32 = 30;
/// The hit ring fades this much a tick (of 255).
pub const HITS_FADE: u8 = 3;
/// How long a new objective's and a new weapon's messages stay (ticks), and
/// how often an unread objective is prompted again (ticks).
const NEW_OBJECTIVE_FADE: u32 = 240;
const NEW_WEAPON_FADE: u32 = 240;
const PROMPT_EVERY: u64 = 30 * 60;
/// Autoprompts are looked at this often (ticks).
const AUTOPROMPT_EVERY: u64 = 12;
/// The letterbox's depth (at 480 lines) and its slide a tick.
const LETTERBOX_DEPTH: f32 = 75.0;
const LETTERBOX_STEP: f32 = 1.25;
/// Two compass targets this close are the same one.
const SAME_TARGET: f32 = 10.0;

const DEG: f32 = std::f32::consts::PI / 180.0;

/// A meter that shows where it was a moment ago (`ONtInGame_DamageMeter`):
/// a fall leaves a fading after-shadow, a coming rise a fore-shadow.
#[derive(Clone, Copy, Debug, Default)]
struct Meter {
    value: u32,
    target: u32,
    fore: bool,
    after: bool,
    shadow: f32,
}

impl Meter {
    /// One tick (`ONiInGameUI_UpdateDamageMeter`).
    fn update(&mut self, value: u32, target: u32, decay: f32) {
        if self.after {
            self.shadow -= decay;
            if self.shadow <= self.value as f32 {
                self.after = false;
            }
        }
        if target > value {
            self.after = false;
            self.fore = true;
            if self.target != target {
                self.target = target;
                self.shadow = target as f32;
            }
        } else {
            self.target = value;
            self.fore = false;
        }
        if value > self.value {
            self.after = false;
        } else if value < self.value && !self.after && !self.fore {
            self.after = true;
            self.shadow = self.value as f32;
        }
        self.value = value;
    }
}

/// The compass's target (`target_set`): where, and the distances its arc
/// spans (squared).
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub at: Vec3,
    max_d2: f32,
    min_d2: f32,
}

impl Target {
    /// How near counts as there (the script's distance).
    pub fn reach(&self) -> f32 {
        self.min_d2.sqrt()
    }
}

/// A screen fade (`fade_out` / `fade_in`): from one colour and opacity to
/// another over a span of ticks.
#[derive(Clone, Copy, Debug)]
pub struct Fade {
    start: u64,
    end: u64,
    from: [f32; 4],
    to: [f32; 4],
}

/// What the HUD shows of the player this tick (gathered by the world).
#[derive(Clone, Debug, Default)]
pub struct Player {
    pub hp: i32,
    /// Health a hypo still has to give (the meter's fore-shadow).
    pub hypo_remaining: u16,
    pub max_hp: i32,
    pub boosted: f32,
    pub health_shade: u32,
    pub shadow_shade: u32,
    pub hits: [u8; 4],
    pub ammo: u16,
    pub cells: u16,
    pub hypos: u16,
    pub shield: u16,
    /// The shield as shown (it climbs to the shield 2 a tick).
    pub shield_display: u16,
    pub invisibility: u16,
    pub lsi: bool,
    /// The countdown's display this frame (None: none, or blinked off), and
    /// whether one runs at all (the LSI icon dims meanwhile).
    pub timer: Option<String>,
    pub timer_on: bool,
    pub feet: Vec3,
    /// Its aim (radians; what the compass turns with).
    pub facing: f32,
    /// The gun in hand (else the one holstered, for the in-gun ring):
    /// rounds, the most it holds, its HUD textures; whether it is in hand.
    pub gun: Option<Gun>,
}

#[derive(Clone, Debug, Default)]
pub struct Gun {
    pub rounds: u16,
    pub max: u16,
    pub in_hand: bool,
    pub icon: Option<String>,
    pub empty: Option<String>,
    pub fill: Option<String>,
}

/// The HUD's state (`Oni_InGameUI.c`'s globals, the console's text areas,
/// the letterbox and fade).
#[derive(Clone, Debug)]
pub struct Hud {
    textures: PathBuf,
    /// The cutscene inserts showing (`hud/cinematic.rs`), and their frame
    /// (`cinematic_border` in `part_specs.json`).
    pub cinematics: cinematic::Cinematics,
    /// The data console showing its text (`text_console`), modal: the game
    /// stands still while it is up.
    pub text_console: Option<console::Open>,
    /// The level's consoles' pages, and the dialog they show in.
    consoles: HashMap<String, Vec<console::Page>>,
    console_dialog: Option<console::Dialog>,
    /// `part_specs.json`: the part specifications by name.
    part_specs: PartSpecsFile,
    /// The pause screen up (F1), and what it can show.
    pub pause: Option<pause::Pause>,
    pause_data: pause::Data,
    /// The help overlay (`common/hud_help.json`), and whether it shows
    /// (`ONgInGameUI_EnableHelp`: the pause screen's Help page, or
    /// `ui_show_help`; the pause screen closing turns it off).
    help: Option<help::Help>,
    pub help_on: bool,
    /// The cutscene inserts scaled on each axis alone, stretched on a wide
    /// screen as shipped (Q27).
    pub stretch_portraits: bool,
    /// What the player has met — the item kinds (bits by powerup type) and
    /// weapon classes, unlocked for the pause screen for good — and what is
    /// new since it was last looked at.
    pub items_seen: u32,
    pub weapon_classes_seen: Vec<String>,
    pub new_item: Option<u32>,
    pub new_weapon_class: Option<String>,
    pub new_move: bool,
    border: Option<PartSpec>,
    /// The textures flagged additive (`texture_flags.json`).
    additive: HashSet<String>,
    fonts: Fonts,
    texture_sizes: HashMap<String, [f32; 2]>,
    /// The message tables (`messages`, `subtitles`), by lowercase name.
    pub texts: HashMap<String, String>,
    pub subtitle_texts: Subtitles,
    /// Which level (the autoprompts' ranges).
    pub level: u16,
    /// The rings shown (`ui_show_element left/right`).
    pub show: [bool; 2],
    /// Elements drawn full (`ui_fill_element`) and flashing (`ui_flash_element`).
    pub filled: u32,
    pub flashing: u32,
    flash_start: u64,
    health: Meter,
    shield: Meter,
    pub target: Option<Target>,
    pub objective: i64,
    /// An objective not yet read: its message comes back every 30 s (F1
    /// reads it).
    pub new_objective: bool,
    immediate_prompt: bool,
    last_prompt: u64,
    /// The message area, the in-game subtitles and the console strip.
    pub messages: TextArea,
    pub subtitles: TextArea,
    pub console: TextArea,
    /// Show dialogue subtitles (the game's option; off by default where
    /// there is sound).
    pub subtitles_on: bool,
    /// How far the letterbox has slid in (at 480 lines high).
    pub letterbox: f32,
    pub fade: Option<Fade>,
    /// The autoprompt up now (a message name).
    autoprompt: Option<String>,
    /// The autoprompts: event, levels, message.
    autoprompts: Vec<Autoprompt>,
    /// Weapon classes the player has had (their message shows once).
    pub weapons_seen: Vec<String>,
    /// The tick (for flashing, prompts and fades).
    pub now: u64,
    /// When a save was last restored.
    restored_at: Option<u64>,
}

impl Default for Hud {
    fn default() -> Self {
        Hud {
            textures: PathBuf::new(),
            cinematics: Default::default(),
            border: None,
            text_console: None,
            consoles: HashMap::new(),
            console_dialog: None,
            part_specs: Default::default(),
            pause: None,
            help: None,
            help_on: false,
            stretch_portraits: false,
            pause_data: pause::Data::default(),
            items_seen: 0,
            weapon_classes_seen: Vec::new(),
            new_item: None,
            new_weapon_class: None,
            new_move: false,
            additive: Default::default(),
            fonts: Fonts::default(),
            texture_sizes: HashMap::new(),
            texts: HashMap::new(),
            subtitle_texts: Subtitles::default(),
            level: 0,
            show: [true, true],
            filled: 0,
            flashing: 0,
            flash_start: 0,
            health: Meter::default(),
            shield: Meter::default(),
            target: None,
            objective: 0,
            new_objective: false,
            immediate_prompt: false,
            last_prompt: 0,
            // (Message area: centred, 12 at 480 lines; subtitles: left, 7;
            // the console strip: left, 7, fading what overflows.)
            messages: TextArea::new(13, Align::Center, true, 12, false),
            subtitles: TextArea::new(13, Align::Left, true, 7, false),
            console: TextArea::new(4, Align::Left, false, 7, true),
            subtitles_on: false,
            letterbox: 0.0,
            fade: None,
            autoprompt: None,
            autoprompts: Vec::new(),
            weapons_seen: Vec::new(),
            now: 0,
            restored_at: None,
        }
    }
}

/// A prompt for what the player could do (`game_settings.json`): the
/// event, the levels (first, last) it shows on, its message.
#[derive(Clone, Debug)]
struct Autoprompt {
    event: String,
    levels: [u16; 2],
    message: String,
}

/// The dialogue subtitles (`SUBT subtitles`), in the table's order.
#[derive(Clone, Debug, Default)]
pub struct Subtitles(Vec<(String, String)>);

/// A message table by name (`messages`), its names in lower case.
pub fn messages_by_name(doc: &MessagesFile, table: &str) -> HashMap<String, String> {
    match doc.tables.get(table) {
        Some(MessageTable::ByName(m)) => m
            .iter()
            .map(|(n, v)| (n.to_ascii_lowercase(), v.clone()))
            .collect(),
        _ => HashMap::new(),
    }
}

impl Subtitles {
    /// From `messages.json`'s `subtitles`: `[key, text]` pairs in order.
    pub fn from_table(t: Option<&MessageTable>) -> Subtitles {
        match t {
            Some(MessageTable::Ordered(pairs)) => Subtitles(pairs.clone()),
            _ => Subtitles::default(),
        }
    }

    /// A line's subtitle (`SSiSubtitleArray_FindByNumber`): the first entry,
    /// in the table's order, whose key the name begins with (ignoring case)
    /// — a numbered key (`01_02_50`) against the name after its first letter
    /// (`c01_02_50griffin`), any other (`brain07final`) against the whole
    /// name. (First, not best: a key that is the start of another wins if it
    /// comes first, as the shipped table has it once.)
    pub fn find(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| {
                let n = if k.starts_with(|c: char| c.is_ascii_digit()) {
                    name.get(1..).unwrap_or("")
                } else {
                    name
                };
                n.get(..k.len()).is_some_and(|p| p.eq_ignore_ascii_case(k))
            })
            .map(|(_, t)| t.as_str())
    }
}

impl Hud {
    /// The HUD for a level: its textures, fonts and message tables from
    /// `common`.
    pub fn load(common: &Path, level: u16) -> Hud {
        let doc: MessagesFile = json::read_file(common.join("messages.json"));
        let table = |k: &str| messages_by_name(&doc, k);
        let settings: GameSettingsFile = json::read_file(common.join("game_settings.json"));
        let autoprompts = settings
            .autoprompts
            .iter()
            .map(|a| Autoprompt {
                event: a.event.clone(),
                levels: a.levels,
                message: a.message.clone(),
            })
            .collect();
        let flags: TextureFlagsFile = json::read_file(common.join("texture_flags.json"));
        let additive = flags.additive.into_iter().collect();
        let specs: PartSpecsFile = json::read_file(common.join("part_specs.json"));
        let border = PartSpec::from_file(
            specs.part_specs.get("cinematic_border"),
            &common.join("textures"),
        );
        Hud {
            textures: common.join("textures"),
            border,
            consoles: console::load(&common.join(format!("../levels/{level:02}"))),
            pause_data: pause::Data::load(common, &common.join(format!("../levels/{level:02}"))),
            console_dialog: console::load_dialog(common),
            part_specs: specs,
            additive,
            fonts: Fonts::load(common),
            help: help::Help::load(common),
            texts: table("messages"),
            subtitle_texts: Subtitles::from_table(doc.tables.get("subtitles")),
            level,
            autoprompts,
            ..Hud::default()
        }
    }

    /// The health meter's shadow (what its colour follows while it fades).
    pub fn health_shadow(&self) -> f32 {
        if self.health.after {
            self.health.shadow
        } else {
            self.health.value as f32
        }
    }

    /// A message's text by name, as the game looks it up (`SSrMessage_Find`).
    pub fn message_text(&self, name: &str) -> Option<&str> {
        self.texts
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// A dialogue line's subtitle, by the line's name (`SSrSubtitle_Find`;
    /// see [`Subtitles::find`]).
    pub fn subtitle_text(&self, name: &str) -> Option<&str> {
        self.subtitle_texts.find(name)
    }

    /// `message name [ticks]` (`AIiScript_Message`): from the messages table
    /// into the message area; else from the subtitles into the console
    /// strip. False if it is in neither.
    pub fn message(&mut self, name: &str, ticks: u32) -> bool {
        if let Some(t) = self.message_text(name).map(str::to_string) {
            self.messages.print(&t, Some(name), ticks);
            true
        } else if let Some(t) = self
            .subtitle_texts
            .find(name.get(1..).unwrap_or(""))
            .map(str::to_string)
        {
            // (The subtitles, by the name without its first letter — which
            // the lookup then strips again for a numbered entry, so a
            // numbered line is never found this way; as shipped.)
            self.console.print(&t, Some(name), ticks);
            true
        } else {
            false
        }
    }

    /// `message_remove [name]`: that message (all, without one) fades.
    pub fn message_remove(&mut self, name: Option<&str>) {
        self.messages.fade(name);
    }

    /// A dialogue line's subtitle (`OSrSubtitle_Draw`), with the option on:
    /// in the console strip while letterboxed, else the subtitle area.
    pub fn subtitle(&mut self, line: &str, ticks: u32, letterboxed: bool) {
        if !self.subtitles_on {
            return;
        }
        let Some(t) = self.subtitle_text(line).map(str::to_string) else {
            return;
        };
        let tag = (ticks == 0).then_some("dialog");
        if letterboxed {
            self.console.print(&t, tag, ticks);
        } else {
            self.subtitles.print(&t, tag, ticks);
        }
    }

    /// `objective_set n [silent]` (`ONiInGameUI_ObjectiveSet`): a new one,
    /// unless silent, is prompted. Returns whether it is new.
    pub fn objective_set(&mut self, n: i64, silent: bool) -> bool {
        if n == self.objective {
            return false;
        }
        self.objective = n;
        // (Just after a restore: silently.)
        let silent = silent || self.restored_at.is_some_and(|t| self.now < t + 300);
        if !silent {
            self.new_objective = true;
            self.immediate_prompt = true;
        }
        true
    }

    /// A save was restored (`ONrInGameUI_NotifyRestoreGame`): no prompting
    /// for the objective it had, and objectives set in the next 5 s are set
    /// silently.
    pub fn restored(&mut self) {
        self.new_objective = false;
        self.messages.fade(Some("new_objective"));
        self.restored_at = Some(self.now);
    }

    /// The player read the objective (the pause screen's objective page —
    /// F1 here): no more prompting.
    pub fn read_objective(&mut self) {
        self.new_objective = false;
        self.messages.fade(Some("new_objective"));
        self.messages.fade(Some("new_weapon"));
    }

    /// `target_set flag distance` (`ONiInGameUI_TargetSet`): the compass
    /// points at `at`; its arc is widest within `distance` and narrowest at
    /// the distance it is set from. A distance of 0 turns it off. Returns
    /// whether it changed (the compass sound plays).
    pub fn target_set(&mut self, at: Option<Vec3>, distance: f32, from: Vec3) -> bool {
        if distance == 0.0 {
            self.target = None;
            return false;
        }
        let Some(at) = at else {
            self.target = None;
            return true;
        };
        if self
            .target
            .is_some_and(|t| t.at.distance_squared(at) < SAME_TARGET * SAME_TARGET)
        {
            return false;
        }
        self.target = Some(Target {
            at,
            max_d2: (at - from).length_squared(),
            min_d2: distance * distance,
        });
        true
    }

    /// `ui_fill_element` / `ui_flash_element name on`: bits by name (`all`).
    pub fn element_mask(name: &str) -> u32 {
        if name == "all" {
            return (1 << ELEMENTS.len()) - 1;
        }
        ELEMENTS
            .iter()
            .position(|e| *e == name)
            .map_or(0, |k| 1 << k)
    }

    /// `fade_out r g b ticks`.
    pub fn fade_out(&mut self, rgb: [f32; 3], ticks: u32) {
        self.fade = Some(Fade {
            start: self.now,
            end: self.now + u64::from(ticks),
            from: [rgb[0], rgb[1], rgb[2], 0.0],
            to: [rgb[0], rgb[1], rgb[2], 1.0],
        });
    }

    /// `fade_in ticks`: back from where a fade got to (no fade: nothing).
    pub fn fade_in(&mut self, ticks: u32) {
        if let Some(f) = &mut self.fade {
            f.from = f.to;
            f.to[3] = 0.0;
            f.start = self.now;
            f.end = self.now + u64::from(ticks);
        }
    }

    /// The fade's opacity now (0 without one).
    pub fn fade_alpha(&self) -> f32 {
        self.fade_now().map_or(0.0, |c| c[3])
    }

    /// The fade's colour now (RGBA), if one is on (`ONi_GameState_Display_FadeInOut`):
    /// eased by the 1.9th power of the time gone.
    fn fade_now(&self) -> Option<[f32; 4]> {
        let f = self.fade?;
        let span = f.end.saturating_sub(f.start) as f32;
        let t = if self.now < f.end && span > 0.0 {
            ((self.now.min(f.end) - f.start) as f32 / span).powf(1.9)
        } else {
            1.0
        };
        Some(std::array::from_fn(|k| f.from[k] * (1.0 - t) + f.to[k] * t))
    }

    /// A new weapon class in the player's hand: its message, the first time
    /// (`ONrInGameUI_NewWeapon`).
    pub fn new_weapon(&mut self, instance: &str) {
        if self.weapons_seen.iter().any(|w| w == instance) {
            return;
        }
        self.weapons_seen.push(instance.to_string());
        self.messages.fade(Some("new_weapon"));
        if let Some(t) = self.message_text(instance).map(str::to_string) {
            self.messages.print(&t, Some("new_weapon"), NEW_WEAPON_FADE);
        }
    }

    /// One tick (`ONrInGameUI_Update`, the text areas' update, the
    /// letterbox): the meters follow the player, an unread objective is
    /// prompted (returns the sound to play), printed lines run down, the
    /// letterbox slides.
    pub fn tick(&mut self, p: &Player, letterbox: bool, in_cutscene: bool) -> Option<&'static str> {
        self.now += 1;
        if p.max_hp > 0 {
            let hp = p.hp.max(0) as u32;
            self.health.update(
                hp,
                hp + u32::from(p.hypo_remaining),
                p.max_hp as f32 / 180.0,
            );
        }
        self.shield.update(
            u32::from(p.shield_display),
            u32::from(p.shield),
            f32::from(MAX_SHIELD) / 180.0,
        );
        let mut sound = None;
        // (A new move — this level's diary — prompts as a new objective does,
        // with its own message.)
        if (self.new_objective || self.new_move)
            && (self.immediate_prompt || self.now.saturating_sub(self.last_prompt) > PROMPT_EVERY)
        {
            if !in_cutscene && self.now >= 30 {
                sound = Some(if self.immediate_prompt {
                    "objectiveNew"
                } else {
                    "objectivePrompt"
                });
            }
            let name = if self.new_move {
                "new_move"
            } else {
                "new_objective"
            };
            if !self.messages.visible(name) {
                if let Some(t) = self.message_text(name).map(str::to_string) {
                    self.messages.print(&t, Some(name), NEW_OBJECTIVE_FADE);
                }
            }
            self.immediate_prompt = false;
            self.last_prompt = self.now;
        }
        self.messages.tick();
        self.subtitles.tick();
        self.console.tick();
        self.letterbox = if letterbox {
            (self.letterbox + LETTERBOX_STEP).min(LETTERBOX_DEPTH)
        } else {
            (self.letterbox - LETTERBOX_STEP).max(0.0)
        };
        if let Some(c) = self.fade_now() {
            if c[3] <= 0.0 && self.now >= self.fade.map_or(0, |f| f.end) {
                self.fade = None;
            }
        }
        sound
    }

    /// Whether it is time to look at the autoprompt again.
    pub fn autoprompt_due(&self) -> bool {
        self.now.is_multiple_of(AUTOPROMPT_EVERY)
    }

    /// The autoprompt for what the player could do now — events in rising
    /// priority, the last that has a message on this level wins
    /// (`ONrGameState_UpdateAutoPrompt`) — put up in place of the last.
    pub fn autoprompt(&mut self, events: &[&str]) {
        let mut message = None;
        for e in events {
            if let Some(a) = self.autoprompts.iter().find(|a| {
                a.event.eq_ignore_ascii_case(e) && (a.levels[0]..=a.levels[1]).contains(&self.level)
            }) {
                message = Some(a.message.clone());
            }
        }
        if message == self.autoprompt {
            return;
        }
        self.messages.fade(Some("autoprompt"));
        self.autoprompt = message.clone();
        if let Some(t) = message.and_then(|m| self.message_text(&m).map(str::to_string)) {
            self.messages.print(&t, Some("autoprompt"), 0);
        }
    }

    fn texture(&self, name: &str) -> PathBuf {
        self.textures.join(format!("{name}.png"))
    }

    /// A part specification by name (`part_specs.json`).
    fn part(&self, name: &str) -> Option<PartSpec> {
        PartSpec::from_file(self.part_specs.part_specs.get(name), &self.textures)
    }

    /// A texture's size (loaded once).
    fn size_of(&mut self, name: &str) -> [f32; 2] {
        if let Some(s) = self.texture_sizes.get(name) {
            return *s;
        }
        let s = File::open(self.texture(name))
            .ok()
            .and_then(|f| {
                png::Decoder::new(BufReader::new(f))
                    .read_info()
                    .ok()
                    .map(|r| [r.info().width as f32, r.info().height as f32])
            })
            .unwrap_or([128.0, 128.0]);
        self.texture_sizes.insert(name.to_string(), s);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::rings::{arc, Band, Ring};
    use super::*;

    #[test]
    fn subtitles_match_as_the_original_finds_them() {
        let pairs = [
            ("00_01_113", "line 113"),
            ("brain07final", "Deadly Brain: hello"),
            ("00_01_11", "line 11"),
            ("gift_field", "field"),
            ("gift_fields", "fields"),
        ];
        let t = Subtitles::from_table(Some(&oni_schema::files::MessageTable::Ordered(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )));
        // A numbered key against the name after its first letter.
        assert_eq!(t.find("c00_01_113shinatama"), Some("line 113"));
        assert_eq!(t.find("C00_01_11Shinatama"), Some("line 11"));
        // Any other key against the whole name.
        assert_eq!(t.find("brain07final"), Some("Deadly Brain: hello"));
        // The first in the table's order, not the best.
        assert_eq!(t.find("gift_fields"), Some("field"));
        assert_eq!(t.find("nothing"), None);
    }

    #[test]
    fn a_fall_leaves_a_shadow_that_fades() {
        let mut m = Meter::default();
        m.update(100, 100, 1.0);
        m.update(60, 60, 1.0);
        assert!(m.after && m.shadow == 100.0, "{m:?}");
        for _ in 0..40 {
            m.update(60, 60, 1.0);
        }
        assert!(!m.after, "gone once it reaches the value: {m:?}");
    }

    #[test]
    fn an_arc_draws_its_first_segments() {
        let ring = Ring {
            texture: None,
            centre: [0.0, 0.0],
            width: 128.0,
        };
        let band = Band::between(64.0, 51.5)
            .sweep(0.0, std::f32::consts::FRAC_PI_2)
            .pieces(6, 2);
        let a = arc(&ring, band, [1.0; 4]);
        assert_eq!(a.tris.len(), 2 * 6);
        // Its first corner: the inner radius at angle 0, the texture at the
        // matching place on the ring.
        assert!(
            (a.tris[0][0] - 51.5).abs() < 1e-4
                && (a.tris[0][2] - (0.5 + 0.5 * 51.5 / 64.0)).abs() < 1e-4
        );
    }

    #[test]
    fn objectives_prompt_until_read() {
        let mut h = Hud::default();
        h.texts
            .insert("new_objective".into(), "New objective received.".into());
        assert!(h.objective_set(1, false));
        let p = Player {
            hp: 100,
            max_hp: 100,
            ..Player::default()
        };
        for _ in 0..40 {
            h.tick(&p, false, false);
        }
        assert!(h.messages.visible("new_objective"));
        h.read_objective();
        assert!(!h.new_objective);
        assert!(!h.objective_set(1, false), "the same one again: nothing");
    }
}
