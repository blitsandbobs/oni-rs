# Architecture

oni-rs is two programs: a one-time **converter** that turns the original
game data into an open asset tree, and an **engine** that plays that tree.
Behaviour is ported from the original C source (`../original/source`), which
stays the reference for *how* anything works; this page is the map of
*where* it lives here. The crates are listed in `CLAUDE.md`.

## The engine (`crates/oni/src`)

One folder per part; `main.rs` reads the command line and starts one.

- **Simulation** — `world/` holds `World` (`world/mod.rs`): the fighters,
  the level's objects and its subsystems (`world/doors.rs`,
  `world/glass.rs`, `world/lasers.rs`, `world/turrets.rs`,
  `world/corpses.rs`, `world/cutscene.rs` …; `world/weapons/` the guns).
  `World::step` is one 60 Hz tick. `world/fighter.rs` is a character;
  `anim/` its animation state machine and moves (`anim/skel.rs` the body
  and its clips, `anim/facing.rs` where it faces); `world/chrphys.rs` its
  collision against the level (`world/quads.rs`, the level's collision
  quads); `world/objphys.rs` loose objects. `ai/` is the AI (goals,
  perception, melee and ranged combat, bosses), `nav/` its pathfinding.
  `particles/` is the particle system (classes, emitters, actions). The
  simulation never names the renderer or wgpu.
- **Presentation** — `render/`: `render/draw.rs` is the plain data a frame
  is drawn from; `world/draws.rs` builds it from `World` (read-only);
  `render/frame.rs` hands it to the wgpu renderer (`render/mod.rs`).
  `hud/` is the HUD, text consoles, pause screen and menus; `audio/` the
  sound engine (mixer, ambients, impulses, occlusion).
- **Front-ends** — `app/` (the window: play, the main menu, movies, the
  game's flow from level to level, installing) and `scenario/` (the
  headless scenario host). Both open a level with `app/opening.rs`, build
  frames with `render/frame.rs` and tick with `mission::game_tick`, so a
  scenario runs what the game runs.
- **Level scripts** — `mission/`: the original BSL scripts, translated to
  Lua by the converter, run as coroutines against the engine commands in
  `mission/commands/` (`docs/lua.md`).
- **Fidelity switch** — `quirks.rs`: the original's bugs, fixed by default
  and kept under `--faithful` (`docs/deviations.md`).
- **Shared helpers** — `angle.rs`, `geom.rs` (small geometry), `json.rs`
  (reading the converted files).

## Why it is built this way

- **A thin engine on wgpu**, not a general game engine: the original's
  look and feel come from its own rules (its tick, its animation-driven
  movement, its draw order), which are easiest to keep exact without a
  framework's in the way.
- **Ported collision, no physics engine**: characters move by their
  animations' root motion and collide by the original's sphere-against-quad
  rules (`world/chrphys.rs`); a general physics engine gave different contacts
  and was removed.
- **A fixed 60 Hz tick**, as the original: the game clock advances in whole
  ticks (at most a few a frame), and every timer in the data counts ticks.
- **Converted once, typed on both sides**: the engine never reads the
  original's binary formats; the converter's output is the only interface,
  and `oni_schema::files` pins it down.

## Checks

`scripts/check.sh` is the gate: clippy, the unit tests, and every scenario
in `scenarios/` in both the fixed and the `--faithful` mode.
`scripts/compare_trees.py` checks that a converter change leaves the
converted data unchanged.
