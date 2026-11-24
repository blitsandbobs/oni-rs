//! The out-of-game menus (`Oni_OutGameUI.c`): the main menu
//! and its dialogs — new game, load game, options, quit — built from level
//! 0's dialog data (`common/menus.json`) and drawn in its skin
//! (`psui_oniUI`), with the window manager's controls as the original draws
//! and works them (`BFW_WindowManager`: buttons, text, pictures, boxes,
//! checkboxes, sliders, popup menus, list boxes with their scroll bars).
//!
//! A [`Window`] is one dialog up: its controls, what has the focus, what the
//! mouse is doing; it turns mouse and keys into [`Command`]s as the window
//! manager does (`WMcMessage_Command`). A [`MainMenu`] is the stack of
//! dialogs, and does what the original's callbacks do with the commands —
//! the [`Action`]s the game carries out.

mod main_menu;
mod window;
mod window_draw;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Instant;

use oni_schema::files::{MenusFile, PartSpecsFile};

use super::text::{self, Fonts};
use super::PartSpec;
use crate::app::settings::Settings;
use crate::json;
use crate::quirks::Quirks;

// --- window types and styles (`BFW_WindowManager_Public.h`, `WM_*.h`) -----

const BOX: u16 = 3;
const BUTTON: u16 = 4;
const CHECKBOX: u16 = 5;
const LISTBOX: u16 = 8;
const PICTURE: u16 = 11;
const POPUP: u16 = 12;
const PROGRESSBAR: u16 = 13;
const SLIDER: u16 = 17;
const TEXT: u16 = 20;

const FLAG_VISIBLE: u32 = 0x1;
const FLAG_DISABLED: u32 = 0x2;
const FLAG_MOUSE_TRANSPARENT: u32 = 0x4;

const BUTTON_DEFAULT: u32 = 0x10 << 16;
const BOX_TITLE: u32 = 0x4 << 16;
const CHECKBOX_TITLE: u32 = 0x1 << 16;
const LIST_SCROLLBAR: u32 = 0x1 << 16;
const PICTURE_SCALE: u32 = 0x1 << 16;
const POPUP_RUNTIME: u32 = 0x2 << 16;
const TEXT_HCENTER: u32 = 0x2 << 16;
const TEXT_HRIGHT: u32 = 0x4 << 16;
const TEXT_VCENTER: u32 = 0x10 << 16;

/// The dialogs' OK and Cancel items (`WMcDialogItem_OK`, `_Cancel`).
pub const OK: i64 = 1;
pub const CANCEL: i64 = 2;
/// `IMcShade_Gray50`: a disabled control's text.
const GRAY50: u32 = 0xFF80_8080;
/// `WMcCheckBox_Buffer`; `LBcDefaultTextOffset_X`; `WMcMenu_Buffer_*`.
const CHECKBOX_GAP: f32 = 2.0;
const LIST_TEXT_X: f32 = 3.0;
const MENU_LEFT: f32 = 12.0;
const MENU_RIGHT: f32 = 10.0;
/// Two clicks this close make a double click (the platform's).
const DOUBLE_CLICK: f32 = 0.5;
/// A slider's timer (`WMcSlider_TimerFrequency`: 10 sixtieths): held down
/// on its track, it pages again each time it fires.
const SLIDER_REPEAT: f32 = 10.0 / 60.0;

// --- the data ------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontDef {
    pub size: u16,
    /// 0 plain, 1 bold, 2 italic.
    pub style: u8,
    /// ARGB.
    pub shade: u32,
}

/// A dialog item (`WMtDialogItemData`).
#[derive(Clone, Debug, Default)]
pub struct ItemDef {
    pub id: i64,
    pub kind: u16,
    pub title: String,
    pub flags: u32,
    pub style: u32,
    /// x, y, width, height, within the dialog.
    pub rect: [f32; 4],
    pub font: FontDef,
}

/// A dialog (`WMtDialogData`): its size and items, front to back.
#[derive(Clone, Debug, Default)]
pub struct DialogDef {
    pub size: [f32; 2],
    pub items: Vec<ItemDef>,
}

/// What the dialogs are drawn with: the fonts, the part specifications and
/// the skin naming which part draws what, the textures.
#[derive(Clone, Debug, Default)]
pub struct Look {
    fonts: Fonts,
    specs: PartSpecsFile,
    skin: HashMap<String, String>,
    textures: PathBuf,
    sizes: RefCell<HashMap<PathBuf, Option<[f32; 2]>>>,
}

impl Look {
    /// A skin part (`button_off`, `outline`, …) by its name in the skin.
    fn part(&self, key: &str) -> Option<PartSpec> {
        let name = self.skin.get(key)?;
        PartSpec::from_file(self.specs.part_specs.get(name), &self.textures)
    }

    fn font(&self, f: FontDef) -> Option<&text::Font> {
        self.fonts.best_styled(
            f.size,
            ["plain", "bold", "italic"][usize::from(f.style.min(2))],
        )
    }

    /// A line's height in a font (14 without fonts).
    fn line_height(&self, f: FontDef) -> f32 {
        self.font(f).map_or(14.0, |f| f.line_height().max(1) as f32)
    }

    fn texture(&self, name: &str) -> (PathBuf, Option<[f32; 2]>) {
        let path = self.textures.join(format!("{name}.png"));
        let size = *self
            .sizes
            .borrow_mut()
            .entry(path.clone())
            .or_insert_with(|| {
                let f = File::open(&path).ok()?;
                let r = png::Decoder::new(BufReader::new(f)).read_info().ok()?;
                Some([r.info().width as f32, r.info().height as f32])
            });
        (path, size)
    }

    /// How wide a string is in a font.
    fn width(&self, f: FontDef, s: &str) -> f32 {
        self.font(f).map_or(0.0, |font| {
            s.chars()
                .filter_map(|c| font.glyph(c))
                .map(|g| g[3])
                .sum::<i32>() as f32
        })
    }
}

/// A level as the Load Game list names it.
#[derive(Clone, Debug)]
pub struct LevelName {
    pub level: u16,
    pub name: String,
}

/// Everything the menus are made of (`common/menus.json`).
#[derive(Clone, Debug, Default)]
pub struct Data {
    dialogs: HashMap<String, DialogDef>,
    /// The level descriptors: number and name, in their order.
    pub levels: Vec<LevelName>,
    popups: HashMap<String, Vec<(i64, String)>>,
    pub look: Look,
}

fn shade(v: &str) -> u32 {
    u32::from_str_radix(v.trim_start_matches('#'), 16).unwrap_or(0xFFFF_FFFF)
}

impl Data {
    pub fn load(common: &Path) -> Data {
        let doc: MenusFile = json::read_file(common.join("menus.json"));
        let dialogs = doc
            .dialogs
            .iter()
            .map(|(name, d)| {
                let items = d
                    .items
                    .iter()
                    .map(|i| ItemDef {
                        id: i.id,
                        kind: i.kind as u16,
                        title: i.title.clone(),
                        flags: i.flags as u32,
                        style: i.style as u32,
                        rect: i.rect.map(|v| v as f32),
                        font: FontDef {
                            size: i.font.size as u16,
                            style: i.font.style as u8,
                            shade: shade(&i.font.shade),
                        },
                    })
                    .collect();
                let size = d.size.map(|v| v as f32);
                (name.clone(), DialogDef { size, items })
            })
            .collect();
        let levels = doc
            .levels
            .iter()
            .map(|l| LevelName {
                level: l.level as u16,
                name: l.name.clone(),
            })
            .collect();
        let popups = doc
            .popups
            .iter()
            .map(|(name, items)| {
                (
                    name.clone(),
                    items.iter().map(|i| (i.id, i.title.clone())).collect(),
                )
            })
            .collect();
        Data {
            dialogs,
            levels,
            popups,
            look: Look {
                fonts: Fonts::load(common),
                specs: json::read_file(common.join("part_specs.json")),
                skin: doc.skin.unwrap_or_default().into_iter().collect(),
                textures: common.join("textures"),
                sizes: Default::default(),
            },
        }
    }

    pub fn has(&self, dialog: &str) -> bool {
        self.dialogs.contains_key(dialog)
    }
}

// --- the controls --------------------------------------------------------

/// A control's own state.
#[derive(Clone, Debug)]
pub enum Ctl {
    Static,
    /// Pressed (the mouse went down on it and is over it).
    Button {
        hilite: bool,
        down: bool,
    },
    Check(bool),
    /// `drag`: the thumb held, the mouse's offset from it; `held`: the
    /// left button down on it (its timer presses again).
    Slider {
        min: i32,
        max: i32,
        value: i32,
        drag: Option<f32>,
        held: bool,
    },
    /// A progress bar's percent (`WMtProgressBar`).
    Progress(u32),
    /// Rows (string, data), the one selected, the first showing.
    List {
        rows: Vec<(String, u32)>,
        selected: Option<usize>,
        start: usize,
    },
    /// Items (id, string), the one chosen; its menu open (and just opened:
    /// released over the popup, it stays open), the item under the mouse.
    Popup {
        items: Vec<(i64, String)>,
        selected: usize,
        open: bool,
        fresh: bool,
        hover: Option<usize>,
    },
}

#[derive(Clone, Debug)]
pub struct Control {
    pub def: ItemDef,
    pub visible: bool,
    pub enabled: bool,
    pub ctl: Ctl,
}

impl Control {
    fn contains(&self, at: [f32; 2], x: f32, y: f32) -> bool {
        let [rx, ry, rw, rh] = self.def.rect;
        let (l, t) = (at[0] + rx, at[1] + ry);
        x >= l && x < l + rw && y >= t && y < t + rh
    }
}

/// How a control reports (`WMcNotify_*`, `SLcNotify_NewPosition`,
/// `WMcMessage_MenuCommand`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notify {
    Click,
    DoubleClick,
    NewPosition,
    Menu(i64),
}

/// A control's report: its id and what happened; `button` when a button
/// was clicked (its click sounds, `WMcButton_ClickSound`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Command {
    pub id: i64,
    pub notify: Notify,
    pub button: bool,
}

/// The keys the dialogs answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

/// A click on a list's row: the control, the row, when (for a double
/// click).
#[derive(Clone, Copy, Debug)]
struct Click {
    control: usize,
    row: usize,
    at: Instant,
}

/// One dialog up.
#[derive(Clone, Debug)]
pub struct Window {
    pub name: String,
    size: [f32; 2],
    pub controls: Vec<Control>,
    focus: Option<usize>,
    /// The list row last clicked, and when (double clicks).
    last_click: Option<Click>,
    /// The line height of each list (by control index).
    line: HashMap<usize, f32>,
    /// When the sliders' timer fires next (`WMrTimer_Start` at their
    /// creation: it runs from the dialog's making).
    timer: Instant,
}

// --- the out-of-game menus -----------------------------------------------

/// The main menu's buttons (`ONcMainMenu_Btn_*`).
const NEW_GAME: i64 = 100;
const LOAD_GAME: i64 = 101;
const OPTIONS: i64 = 102;
const QUIT: i64 = 103;
const RESUME: i64 = 104;
/// The load game list (`ONcLoadGame_LB_Levels`).
const LEVELS: i64 = 100;
/// The options' controls (`ONcOptions_*`).
const QUALITY: i64 = 100;
const RESOLUTION: i64 = 101;
const VOLUME: i64 = 102;
const SUBTITLES: i64 = 107;
const DIFFICULTY: i64 = 108;
const INVERT_MOUSE: i64 = 109;
const GAMMA: i64 = 110;
/// The port's own box on the options' Graphics panel (#58): characters
/// hide the lens flares behind them.
const HIDE_FLARES: i64 = 112;
/// The port's own box beside the resolution (#97): fullscreen.
const FULLSCREEN: i64 = 113;
/// The new game prompt's faithful checkbox (the port's own; not in the
/// data).
pub const FAITHFUL: i64 = 3;
/// The resolutions the options offer without the display's own list,
/// named without the original's bit depth (`%d x %d x %d bit`: the port
/// has none to choose, and the longest wouldn't fit the popup).
const RESOLUTIONS: [(u32, u32); 5] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 1024),
    (1600, 1200),
];
const DIFFICULTIES: [&str; 3] = ["easy", "normal", "hard"];

/// What the menus ask the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// A new game: level 1 from its start, with the original's bugs or not.
    NewGame {
        faithful: bool,
    },
    /// A level from a save point (0: its start).
    Load {
        level: u16,
        save_point: i64,
    },
    /// Back to the game.
    Resume,
    Quit,
    /// An option changed (kept at once, `ONrPersist_Set*`).
    Options(Settings),
    /// The window's size or fullscreen changed (#97), with the options.
    Display(Settings),
}

/// A row of the load game list: the level's, or one of its continues.
pub struct LoadRow {
    pub text: String,
    pub level: u16,
    pub save_point: i64,
}

/// The main menu up (`ONrOutGameUI_MainMenu_Display`) and the dialogs over
/// it, innermost last.
pub struct MainMenu {
    pub stack: Vec<Window>,
    /// Over a level being played (Resume instead of Options; Escape
    /// resumes).
    pub in_game: bool,
    pub settings: Settings,
    /// The original's slips kept (Q19).
    pub quirks: Quirks,
    /// The window sizes the display offers (empty: the original's list).
    pub resolutions: Vec<(u32, u32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64, kind: u16, rect: [f32; 4], style: u32) -> ItemDef {
        ItemDef {
            id,
            kind,
            title: String::new(),
            flags: FLAG_VISIBLE,
            style,
            rect,
            font: FontDef::default(),
        }
    }

    fn data() -> Data {
        let mut d = Data::default();
        let dialog = |items: Vec<ItemDef>| DialogDef {
            size: [640.0, 480.0],
            items,
        };
        d.dialogs.insert(
            "mainmenu".into(),
            dialog(vec![
                item(NEW_GAME, BUTTON, [350.0, 230.0, 180.0, 40.0], 0),
                item(LOAD_GAME, BUTTON, [350.0, 290.0, 180.0, 40.0], 0),
                item(OPTIONS, BUTTON, [350.0, 350.0, 180.0, 40.0], 0),
                item(RESUME, BUTTON, [350.0, 350.0, 180.0, 40.0], 0),
                item(QUIT, BUTTON, [350.0, 410.0, 180.0, 40.0], 0),
            ]),
        );
        d.dialogs.insert(
            "NewGame".into(),
            DialogDef {
                size: [350.0, 150.0],
                items: vec![
                    item(OK, BUTTON, [35.0, 70.0, 130.0, 40.0], 0),
                    item(CANCEL, BUTTON, [185.0, 70.0, 130.0, 40.0], 0),
                ],
            },
        );
        d.dialogs.insert(
            "loadgame".into(),
            dialog(vec![
                item(LEVELS, LISTBOX, [140.0, 30.0, 375.0, 360.0], 0),
                item(OK, BUTTON, [120.0, 425.0, 130.0, 40.0], BUTTON_DEFAULT),
                item(CANCEL, BUTTON, [410.0, 425.0, 130.0, 40.0], 0),
            ]),
        );
        d.dialogs.insert(
            "options".into(),
            dialog(vec![
                item(VOLUME, SLIDER, [160.0, 215.0, 120.0, 20.0], 0),
                item(SUBTITLES, CHECKBOX, [115.0, 330.0, 50.0, 20.0], 0),
                item(DIFFICULTY, POPUP, [115.0, 305.0, 150.0, 20.0], 0),
                item(CANCEL, BUTTON, [175.0, 405.0, 130.0, 40.0], 0),
            ]),
        );
        d.popups.insert(
            String::new(),
            vec![(0, "Easy".into()), (1, "Normal".into()), (2, "Hard".into())],
        );
        d
    }

    fn click(m: &mut MainMenu, d: &Data, x: f32, y: f32) -> Option<Action> {
        let w = m.top_mut().unwrap();
        let mut cmds = w.mouse_down(&d.look, 640.0, 480.0, x, y);
        cmds.extend(m.top_mut().unwrap().mouse_up(&d.look, 640.0, 480.0, x, y));
        let rows = || {
            (
                vec![
                    LoadRow {
                        text: "TCTF Training".into(),
                        level: 1,
                        save_point: 0,
                    },
                    LoadRow {
                        text: "Syndicate Warehouse".into(),
                        level: 1,
                        save_point: 1,
                    },
                ],
                Some((1, 1)),
            )
        };
        cmds.into_iter()
            .filter_map(|c| m.command(d, c, &rows))
            .last()
    }

    #[test]
    fn the_main_menu_starts_games_and_resumes_as_the_original() {
        let d = data();
        // At the start: Options shows, Resume doesn't; Escape does nothing.
        let mut m = MainMenu::open(&d, false, Settings::default());
        assert!(
            m.top().unwrap().control(OPTIONS).unwrap().visible
                && !m.top().unwrap().control(RESUME).unwrap().visible
        );
        let esc = m.top_mut().unwrap().key(Key::Escape);
        assert_eq!(m.command(&d, esc[0], &|| (Vec::new(), None)), None);
        // New Game → the prompt; its faithful box off → a game as fixed.
        assert_eq!(click(&mut m, &d, 400.0, 250.0), None);
        assert_eq!(m.top().unwrap().name, "NewGame");
        // (The prompt is centred: 350 × 150 on 640 × 480 at 145, 165.)
        let (ox, oy) = (145.0, 165.0);
        assert_eq!(
            click(&mut m, &d, ox + 50.0, oy + 120.0),
            None,
            "the faithful box toggles"
        );
        assert!(m.top().unwrap().check(FAITHFUL));
        assert_eq!(
            click(&mut m, &d, ox + 60.0, oy + 90.0),
            Some(Action::NewGame { faithful: true })
        );
        // Cancel goes back to the main menu.
        click(&mut m, &d, ox + 200.0, oy + 90.0);
        assert_eq!(m.top().unwrap().name, "mainmenu");
        // Load Game: the warehouse selected (the place last played); Load.
        click(&mut m, &d, 400.0, 310.0);
        assert_eq!(
            m.top().unwrap().rows(LEVELS),
            ["TCTF Training", "Syndicate Warehouse"]
        );
        assert_eq!(
            click(&mut m, &d, 150.0, 445.0),
            Some(Action::Load {
                level: 1,
                save_point: 1
            })
        );
        // The level's row (the list focused again), then Down and Up the
        // arrows, and Enter (the default button): the level's start.
        click(&mut m, &d, 200.0, 35.0);
        m.top_mut().unwrap().key(Key::Down);
        assert_eq!(m.top().unwrap().selected_data(LEVELS), Some((1 << 8) | 1));
        m.top_mut().unwrap().key(Key::Up);
        let enter = m.top_mut().unwrap().key(Key::Enter);
        assert_eq!(
            m.command(&d, enter[0], &|| (Vec::new(), None)),
            Some(Action::Load {
                level: 1,
                save_point: 0
            })
        );
        // In a game: Resume, and Escape resumes.
        let mut m = MainMenu::open(&d, true, Settings::default());
        assert!(m.top().unwrap().control(RESUME).unwrap().visible);
        assert_eq!(click(&mut m, &d, 400.0, 370.0), Some(Action::Resume));
        let esc = m.top_mut().unwrap().key(Key::Escape);
        assert_eq!(
            m.command(&d, esc[0], &|| (Vec::new(), None)),
            Some(Action::Resume)
        );
    }

    #[test]
    fn options_change_the_settings() {
        let d = data();
        let mut m = MainMenu::open(&d, false, Settings::default());
        click(&mut m, &d, 400.0, 370.0);
        assert_eq!(m.top().unwrap().name, "options");
        assert_eq!(m.top().unwrap().slider(VOLUME), Some(100));
        // The track left of the thumb: a page down (a tenth).
        let a = click(&mut m, &d, 165.0, 225.0);
        assert!(
            matches!(a, Some(Action::Options(ref s)) if (s.overall_volume - 0.9).abs() < 1e-6),
            "{a:?}"
        );
        // The subtitles box.
        let a = click(&mut m, &d, 120.0, 340.0);
        assert!(matches!(a, Some(Action::Options(ref s)) if s.subtitles));
        // The difficulty popup: open, then Hard (the third row; 14 a row
        // without fonts).
        assert_eq!(click(&mut m, &d, 120.0, 310.0), None);
        let a = click(&mut m, &d, 120.0, 305.0 + 2.0 * 14.0 + 5.0);
        assert!(
            matches!(a, Some(Action::Options(ref s)) if s.difficulty == "hard"),
            "{a:?}"
        );
        // Cancel (Close) back to the main menu.
        click(&mut m, &d, 180.0, 410.0);
        assert_eq!(m.top().unwrap().name, "mainmenu");
    }

    #[test]
    fn a_slider_held_on_its_track_pages_on_its_timer() {
        let d = data();
        let mut w = Window::new(&d, "options");
        w.set_slider(VOLUME, 0, 100, 0);
        let value = |w: &Window| w.slider(VOLUME).unwrap();
        // (The options dialog fills the screen: its slider at 160, 215.)
        let (x, y) = (160.0 + 110.0, 225.0);
        let cmds = w.mouse_down(&d.look, 640.0, 480.0, x, y);
        assert_eq!(
            cmds,
            vec![Command {
                id: VOLUME,
                notify: Notify::NewPosition,
                button: false
            }]
        );
        assert_eq!(value(&w), 10, "a page: a tenth of the range");
        // Its timer: a page each firing, not more often than every 10/60 s.
        let t0 = w.timer + std::time::Duration::from_millis(1);
        assert_eq!(w.tick(&d.look, 640.0, 480.0, x, y, t0).len(), 1);
        assert!(
            w.tick(
                &d.look,
                640.0,
                480.0,
                x,
                y,
                t0 + std::time::Duration::from_millis(100)
            )
            .is_empty(),
            "not yet"
        );
        assert_eq!(
            w.tick(
                &d.look,
                640.0,
                480.0,
                x,
                y,
                t0 + std::time::Duration::from_millis(200)
            )
            .len(),
            1
        );
        assert_eq!(value(&w), 30);
        // Let go: no more.
        w.mouse_up(&d.look, 640.0, 480.0, x, y);
        assert!(w
            .tick(
                &d.look,
                640.0,
                480.0,
                x,
                y,
                t0 + std::time::Duration::from_secs(1)
            )
            .is_empty());
        assert_eq!(value(&w), 30);
    }
}
