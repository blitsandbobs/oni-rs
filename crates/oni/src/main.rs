//! Oni: the engine and game, playing the converted asset tree.
//!
//! ```text
//! oni                                    the main menu (assets from $ONI_ROOT
//!                                        or a generated/oni nearby)
//! oni <level>/environment.glb --play [--mission] [--save-point N] [--faithful]
//!                                        a level, played (with its scripts)
//!     [--exec scripting/<file>.lua]      …and a script of one's own run in it
//!                                        (its `start`), e.g. skip_to_throw.lua
//! oni <level>/environment.glb --script scenarios/<name>.lua
//!                                        a headless scenario (docs/lua.md)
//! oni <scene.glb> --screenshot out.png [--eye x,y,z] [--target x,y,z]
//!                                        one frame, headless
//! ```
//!
//! The rest of the options (`--character`, `--anim`, `--char-pos`, `--class`,
//! `--opponent`, `--difficulty`, `--spar`, `--subtitles`, `--sound-law`,
//! `--outro`, `--unlock-all`, …) are read in `main` below.
// (A Windows release opens no console window: it is a game, not a tool.)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai;
mod angle;
mod anim;
mod app;
mod audio;
mod bot;
mod geom;
mod hud;
mod json;
mod mission;
mod nav;
mod particles;
mod quirks;
mod render;
mod scenario;
mod world;

use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use glam::{Mat4, Quat, Vec3};

use crate::anim::skel::{self, Character, Clip};
use crate::app::{display, game, install};
use crate::render::camera::Camera;
use crate::render::Viewpoint;
use crate::render::{billboard, gltf, CharDraw, Gpu, Renderer};
use crate::world::{classes, doors};

/// Which character classes play: the player's, and the opponent's (the
/// training dummy / sparring partner; the player's class when unset).
pub struct Cast {
    pub player: String,
    pub opponent: Option<String>,
    /// "easy", "normal" or "hard": how sharp the AI is.
    pub difficulty: String,
    /// The level's folder (its navigation data).
    pub level_dir: PathBuf,
}

/// A character placed in the world.
pub struct CharView {
    pub character: Character,
    pub clip: Option<Clip>,
    pub placement: Mat4,
}

impl CharView {
    /// Posed bone world matrices at `time` (placement baked in).
    pub fn bones(&self, time: f32) -> Vec<Mat4> {
        self.character
            .pose(self.clip.as_ref(), time)
            .into_iter()
            .map(|m| self.placement * m)
            .collect()
    }
    /// Posed bone world matrices using a specific clip (for the state machine,
    /// which chooses the clip per tick rather than using `self.clip`), with an
    /// optional stitch blend `(saved pose, weight)`.
    pub fn bones_with(&self, clip: &Clip, time: f32, stitch: Option<(&[Quat], f32)>) -> Vec<Mat4> {
        self.character
            .pose_blended(Some(clip), time, stitch)
            .into_iter()
            .map(|m| self.placement * m)
            .collect()
    }
    /// World-space bounding box of the posed character.
    pub fn aabb(&self, time: f32) -> (Vec3, Vec3) {
        let bones = self.bones(time);
        let (mut mn, mut mx) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for part in &self.character.parts {
            let m = bones.get(part.bone).copied().unwrap_or(Mat4::IDENTITY);
            for v in &part.vertices {
                let p = m.transform_point3(Vec3::from_array(v.pos));
                mn = mn.min(p);
                mx = mx.max(p);
            }
        }
        (mn, mx)
    }
}

/// No game found: how to install one.
const NO_GAME: &str = "oni: the game isn't installed: run `oni --install <the Anniversary Edition's .7z or folder>` (or set ONI_ROOT to a converted tree)";

fn main() {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    // (The window's say, wherever on the line: `display::Overrides`.)
    let display = display::Overrides::take(&mut argv);
    let mut args = argv.into_iter();
    let first = args.next();
    // For testing: every level and its save points in the load game list.
    if first.as_deref() == Some("--unlock-all") {
        let Some(root) = find_assets() else {
            eprintln!("{NO_GAME}");
            std::process::exit(2);
        };
        for (level, points) in game::unlock_all(&root) {
            println!("level {level:2}: start, save points {points:?}");
        }
        println!("unlocked: open Load Game in the main menu");
        return;
    }
    // Installs the game from the player's Anniversary Edition (#103).
    if first.as_deref() == Some("--install") {
        let Some(from) = args.next() else {
            eprintln!("usage: oni --install <the Anniversary Edition's .7z or folder>");
            std::process::exit(2);
        };
        match install::install_from(Path::new(&from), &mut console_progress()) {
            Ok(root) => println!("installed: {}", root.display()),
            Err(e) => {
                eprintln!("oni: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // For testing: the launcher, as if the game weren't installed (#104).
    if first.as_deref() == Some("--launcher") {
        run_game(None, false, display);
        return;
    }
    // For testing: the ending movie, then the main menu.
    let outro = first.as_deref() == Some("--outro");
    let first = if outro { None } else { first };
    let Some(scene_path) = first.map(PathBuf::from) else {
        // No arguments: the game, from its main menu (installed first by
        // the launcher when it isn't yet).
        run_game(find_assets(), outro, display);
        return;
    };

    let mut screenshot = None;
    let mut size = (1280u32, 720u32);
    let mut particles_path = None;
    let (mut eye, mut target, mut char_path, mut anim_path, mut char_pos, mut time) =
        (None, None, None, None, None, None);
    let mut play = false;
    let mut class_name = String::from("konoko_generic");
    let mut opponent_class: Option<String> = None;
    let mut difficulty = String::from("normal");
    let mut level_number: Option<u16> = None;
    let mut faithful = false;
    let mut spar = false;
    let mut mission = false;
    let mut subtitles = false;
    let mut save_point = 0i64;
    let mut exec = None;
    let mut sound_law = audio::mixer::Law::Pc;
    let mut script_path: Option<PathBuf> = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--play" => play = true,
            "--class" => class_name = args.next().unwrap_or(class_name),
            "--opponent" => opponent_class = args.next(),
            "--difficulty" => difficulty = args.next().unwrap_or(difficulty),
            "--faithful" => faithful = true,
            "--spar" => spar = true,
            "--mission" => mission = true,
            "--subtitles" => subtitles = true,
            "--save-point" => save_point = args.next().and_then(|s| s.parse().ok()).unwrap_or(0),
            "--exec" => exec = args.next().map(PathBuf::from),
            "--sound-law" => {
                sound_law = match args.next().as_deref() {
                    Some("mac") => audio::mixer::Law::Mac,
                    _ => audio::mixer::Law::Pc,
                }
            }
            "--level" => level_number = args.next().and_then(|s| s.parse().ok()),
            "--script" => script_path = args.next().map(PathBuf::from),
            "--screenshot" => screenshot = args.next().map(PathBuf::from),
            "--particles" => particles_path = args.next().map(PathBuf::from),
            "--size" => {
                if let Some((w, h)) = args.next().and_then(|s| {
                    s.split_once('x')
                        .map(|(a, b)| (a.parse().unwrap_or(1280), b.parse().unwrap_or(720)))
                }) {
                    size = (w, h);
                }
            }
            "--eye" => eye = args.next().and_then(parse_vec3),
            "--target" => target = args.next().and_then(parse_vec3),
            "--character" => char_path = args.next().map(PathBuf::from),
            "--anim" => anim_path = args.next().map(PathBuf::from),
            "--char-pos" => char_pos = args.next().and_then(parse_vec3),
            "--time" => time = args.next().and_then(|s| s.parse().ok()),
            other => eprintln!("warning: ignoring unknown argument {other:?}"),
        }
    }

    eprintln!("loading {}...", scene_path.display());
    let mut scene = gltf::load(&scene_path).expect("load scene");
    // (Each double door's two leaves move apart.)
    if let Some(dir) = scene_path.parent() {
        doors::split_leaves(&mut scene, &doors::load(dir));
    }
    eprintln!(
        "  {} primitives, {} textures",
        scene.prims.len(),
        scene.textures.len()
    );

    // Environment particles: an explicit path, else `particles.json` next to the
    // scene (the converter writes it into each level folder beside `environment.glb`).
    // (Playing, or running a scenario, the level's environmental particles
    // run in the particle system instead — `env_particles.json`.)
    let live = (play || script_path.is_some())
        && scene_path.with_file_name("env_particles.json").is_file();
    let particles_path = particles_path.or_else(|| {
        let p = scene_path.with_file_name("particles.json");
        (p.is_file() && !live).then_some(p)
    });
    let particles = particles_path
        .as_ref()
        .map(|p| {
            let ps = billboard::load(p);
            let additive = ps.iter().filter(|q| q.additive).count();
            eprintln!(
                "  {} particles ({additive} additive) from {}",
                ps.len(),
                p.display()
            );
            ps
        })
        .unwrap_or_default();

    // Optional character.
    let charview = char_path.map(|p| {
        eprintln!("loading character {}...", p.display());
        let character = skel::load_character(&p).expect("load character");
        let clip = anim_path.as_ref().map(|ap| {
            eprintln!("  animation {}", ap.display());
            skel::load_clip(ap).expect("load clip")
        });
        let pos = char_pos.unwrap_or(scene.center());
        eprintln!(
            "  {} bones, {} parts at {:?}",
            character.bones.len(),
            character.parts.len(),
            pos.to_array().map(|v| v.round())
        );
        CharView {
            character,
            clip,
            placement: Mat4::from_translation(pos),
        }
    });

    // Play / script mode: the character classes (bodies, skins, animation
    // collections, tuning), loaded on demand.
    let classes = if play || script_path.is_some() {
        let oni_root = oni_root_from(&scene_path);
        let level = level_number.unwrap_or_else(|| level_from(&scene_path));
        match classes::Classes::open(&oni_root, level) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("play: cannot read the character classes: {e}");
                None
            }
        }
    } else {
        None
    };
    let cast = Cast {
        player: class_name,
        opponent: opponent_class,
        difficulty,
        level_dir: scene_path.parent().map(PathBuf::from).unwrap_or_default(),
    };

    // Scripted scenario (headless Lua driver): drives physics + the locomotion
    // state machine from a `.lua` file (see `scenarios/`). Replaces the old
    // `--sim`/`--walk`/`--facing` test flags.
    if let Some(sp) = script_path {
        match charview {
            Some(cv) => scenario::run_script(&sp, scene, cv, particles, classes, cast, faithful),
            None => eprintln!("--script requires --character"),
        }
        return;
    }

    match screenshot {
        Some(out) => run_screenshot(
            &scene,
            charview.as_ref(),
            &particles,
            &out,
            size,
            eye,
            target,
            time,
        ),
        None => app::run(
            scene,
            charview,
            particles,
            eye,
            target,
            app::PlaySetup {
                play,
                classes,
                cast,
                faithful,
                spar,
                mission,
                subtitles,
                save_point,
                exec,
                sound_law,
                front_end: None,
                outro: false,
                display,
                launcher: false,
            },
        ),
    }
}

/// A triangle mesh: positions and indices.
type Mesh = (Vec<[f32; 3]>, Vec<u32>);

/// Each door's closed-leaf triangles, by its object id.
fn door_meshes(scene: &gltf::Scene) -> HashMap<u32, (Vec<[f32; 3]>, Vec<u32>)> {
    let mut out: HashMap<u32, (Vec<[f32; 3]>, Vec<u32>)> = Default::default();
    for p in &scene.prims {
        let Some(d) = p.door else { continue };
        let (verts, indices) = out.entry(d).or_default();
        let base = verts.len() as u32;
        verts.extend(p.vertices.iter().map(|v| v.pos));
        indices.extend(p.indices.iter().map(|i| base + i));
    }
    out
}

/// The level's breakable glass panes: each one's quad, script reference
/// and triangles.
fn glass_parts(scene: &gltf::Scene) -> Vec<(u32, Option<u32>, Mesh)> {
    let mut out: Vec<(u32, Option<u32>, Mesh)> = Vec::new();
    for p in &scene.prims {
        let Some(q) = p.glass else { continue };
        let k = match out.iter().position(|(g, _, _)| *g == q) {
            Some(k) => k,
            None => {
                out.push((q, p.env_ref, Default::default()));
                out.len() - 1
            }
        };
        let (verts, indices) = &mut out[k].2;
        let base = verts.len() as u32;
        verts.extend(p.vertices.iter().map(|v| v.pos));
        indices.extend(p.indices.iter().map(|i| base + i));
    }
    out
}

/// The converted tree to play (`install::find`), brought up to date first
/// when the converter has changed and its source is kept.
fn find_assets() -> Option<PathBuf> {
    install::migrate_old_files();
    let found = install::find()?;
    if install::can_update(&found) {
        eprintln!("oni: the converter has changed: converting the game again");
        if let Err(e) = install::update(&mut console_progress()) {
            eprintln!("oni: {e}");
        }
    } else if !found.current {
        eprintln!(
            "oni: {} was converted by another version of the converter",
            found.root.display()
        );
    }
    Some(found.root)
}

/// Install progress on the terminal: each step once, the percentage as it
/// rises.
fn console_progress() -> impl FnMut(install::Step) -> bool {
    let mut last = (String::new(), -1i32);
    move |s: install::Step| {
        let pct = (s.done * 100.0) as i32;
        if s.what != last.0 || pct / 10 != last.1 / 10 {
            eprintln!("  {:3}%  {}", pct, s.what);
            last = (s.what, pct);
        }
        true
    }
}

/// The game as the player has it: the main menu, then the levels it
/// starts (`app::run` with no level, the menus' assets at `root`).
/// `root`: the converted tree; none: the launcher installs it first.
fn run_game(root: Option<PathBuf>, outro: bool, display: display::Overrides) {
    let launcher = root.is_none();
    match &root {
        Some(r) => eprintln!("oni: assets at {}", r.display()),
        None => eprintln!("oni: the game isn't installed: the launcher asks for it"),
    }
    let scene = gltf::Scene {
        prims: Vec::new(),
        textures: Vec::new(),
        min: Vec3::ZERO,
        max: Vec3::ZERO,
    };
    let classes = None;
    let cast = Cast {
        player: "konoko_generic".into(),
        opponent: None,
        difficulty: "normal".into(),
        level_dir: root
            .as_ref()
            .map_or_else(PathBuf::new, |r| r.join("levels/01")),
    };
    app::run(
        scene,
        None,
        Vec::new(),
        None,
        None,
        app::PlaySetup {
            // (No level yet: the menu starts them.)
            play: false,
            classes,
            cast,
            faithful: false,
            spar: false,
            mission: false,
            subtitles: false,
            save_point: 0,
            exec: None,
            sound_law: audio::mixer::Law::Pc,
            front_end: root,
            outro,
            display,
            launcher,
        },
    );
}

/// The converted-asset root (`…/oni`) for a scene at `…/oni/levels/NN/x.glb`.
fn oni_root_from(scene: &Path) -> PathBuf {
    scene
        .parent()
        .and_then(|lvl| lvl.parent())
        .and_then(|levels| levels.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The level number from a scene path's `levels/NN` folder (0 if absent).
fn level_from(scene: &Path) -> u16 {
    scene
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn parse_vec3(s: String) -> Option<Vec3> {
    let p: Vec<f32> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
    (p.len() == 3).then(|| Vec3::new(p[0], p[1], p[2]))
}

/// Default camera: stand near the centre, look across the level.
pub fn default_camera(scene: &gltf::Scene, aspect: f32) -> Camera {
    let mut cam = Camera::new(aspect);
    let c = scene.center();
    let e = scene.extent();
    cam.look_at(c + Vec3::new(e * 0.55, e * 0.35, e * 0.55), c);
    cam
}

/// Frames the camera on a character (eye pulled back to fit its height).
pub fn frame_character(cv: &CharView, aspect: f32, time: f32) -> Camera {
    let mut cam = Camera::new(aspect);
    let (mn, mx) = cv.aabb(time);
    let center = (mn + mx) * 0.5;
    let height = (mx.y - mn.y).max(1.0);
    let dist = height * 1.8;
    cam.look_at(
        center + Vec3::new(dist * 0.6, height * 0.2, dist * 0.8),
        center,
    );
    cam
}

/// Headless: render one frame to an offscreen texture and write a PNG.
#[allow(clippy::too_many_arguments)]
fn run_screenshot(
    scene: &gltf::Scene,
    charview: Option<&CharView>,
    particles: &[billboard::Particle],
    out: &Path,
    (w, h): (u32, u32),
    eye: Option<Vec3>,
    target: Option<Vec3>,
    time: Option<f32>,
) {
    let gpu = pollster::block_on(Gpu::new(None));
    eprintln!("  GPU: {}", gpu.adapter.get_info().name);
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = Renderer::new(&gpu, scene, particles, format);
    let model = charview.map(|c| renderer.add_character(&gpu, &c.character));

    let aspect = w as f32 / h as f32;
    let t = time.unwrap_or(0.0);
    let mut cam = match charview {
        Some(cv) => frame_character(cv, aspect, t),
        None => default_camera(scene, aspect),
    };
    match (eye, target) {
        (Some(e), Some(tg)) => cam.look_at(e, tg),
        (Some(e), None) => cam.look_at(e, scene.center()),
        _ => {}
    }
    let bones = charview.map(|c| c.bones(t)).unwrap_or_default();
    let draws: Vec<CharDraw> = match model {
        Some(m) => vec![CharDraw {
            model: m,
            bones: &bones,
            see_through: false,
            alpha: 1.0,
            shade: None,
        }],
        None => Vec::new(),
    };
    let (cam_right, cam_up) = cam.billboard_basis();

    let rgba = render_to_rgba(
        &gpu,
        &mut renderer,
        format,
        (w, h),
        cam.view_proj(),
        &draws,
        (cam_right, cam_up),
    );
    write_png(out, w, h, &rgba);
    eprintln!("wrote {} ({w}x{h})", out.display());
}

/// Renders one frame to an offscreen texture and reads it back as RGBA8 bytes.
/// Shared by `run_screenshot` and the scripting host.
#[allow(clippy::too_many_arguments)]
pub fn render_to_rgba(
    gpu: &Gpu,
    renderer: &mut Renderer,
    format: wgpu::TextureFormat,
    (w, h): (u32, u32),
    view_proj: Mat4,
    characters: &[CharDraw],
    (cam_right, cam_up): (Vec3, Vec3),
) -> Vec<u8> {
    let color = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen"),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = color.create_view(&wgpu::TextureViewDescriptor::default());
    let cam = Viewpoint {
        view_proj,
        right: cam_right,
        up: cam_up,
    };
    renderer.render(gpu, &view, w, h, characters, cam);

    // Copy to a readback buffer (bytes_per_row aligned to 256).
    let bpr = (4 * w).div_ceil(256) * 256;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (bpr * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &color,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bpr),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([enc.finish()]);

    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).ok();
    let data = slice.get_mapped_range();
    let mut rgba = Vec::with_capacity((4 * w * h) as usize);
    for row in 0..h {
        let start = (row * bpr) as usize;
        rgba.extend_from_slice(&data[start..start + (4 * w) as usize]);
    }
    drop(data);
    buffer.unmap();
    rgba
}

pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let file = File::create(path).expect("create png");
    let mut encoder = png::Encoder::new(BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(rgba)
        .unwrap();
}
