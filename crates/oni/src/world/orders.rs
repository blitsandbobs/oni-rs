//! What scripts order characters to do: films, moves, jobs, passivity,
//! alarms, attacks.

use glam::Vec3;

use crate::ai::perception::{Notice, Percept, Stimulus, Strength};
use crate::ai::{level, Brain};

use super::fighter::FilmPlay;
use super::World;

/// A film eased into ("interp") must start within this of the character.
const FILM_MAX_EASE: f32 = 80.0;

impl World {
    /// Plays film `name` on fighter `id` (`mode`: "" from the film's start,
    /// "fromhere" where it stands, "interp" easing there over `interp`
    /// ticks). Returns the film's length, or None if it can't play.
    pub fn play_film(&mut self, id: usize, name: &str, mode: &str, interp: u32) -> Option<u32> {
        let film = self.level_ai.films.get(name).cloned()?;
        let f = self.fighters.get_mut(id)?;
        // (A film ends any environment animation.)
        f.env_anim = None;
        let mut play = FilmPlay {
            film: film.clone(),
            frame: 0,
            interp: None,
        };
        // (Its facing, the facing it wants and its aim snap to the film's,
        // `ONrFilm_Start`.)
        f.facing.facing = film.facing;
        f.facing.desired_facing = film.desired_facing;
        f.facing.facing_modifier = 0.0;
        (f.aim.lr, f.aim.ud) = (film.aim.lr, film.aim.ud);
        match mode {
            "fromhere" => {}
            "interp" => {
                let delta = film.start - f.feet();
                if delta.length() > FILM_MAX_EASE {
                    return None; // too far to ease into
                }
                let n = interp.max(1);
                play.interp = Some((delta / n as f32, n));
            }
            _ => f.teleport(film.start),
        }
        f.film = Some(play);
        Some(film.length)
    }

    /// Removes fighter `id` from the level (it stays in the list, gone).
    pub fn remove(&mut self, id: usize) {
        if let Some(f) = self.fighters.get_mut(id) {
            f.gone = true;
            f.ai.brain = None;
            f.ai.perception = None;
            f.physics.feet = Vec3::new(0.0, -100_000.0, 0.0);
        }
        self.ai.fights.leave(id);
    }

    /// Puts fighter `id` at `at` (feet), facing `facing` if given.
    pub fn teleport(&mut self, id: usize, at: Vec3, facing: Option<f32>) {
        if let Some(f) = self.fighters.get_mut(id) {
            f.teleport(at);
            if let Some(y) = facing {
                f.facing.facing = y;
                f.facing.desired_facing = y;
            }
        }
    }

    /// Orders fighter `id` along the level's patrol path named `path`.
    pub fn order_path(&mut self, id: usize, path: &str) {
        let Some(p) = self
            .level_ai
            .patrols
            .values()
            .find(|p| p.name.eq_ignore_ascii_case(path))
            .cloned()
        else {
            eprintln!("ai: no patrol path {path:?}");
            return;
        };
        self.with_agent(id, |a, cx| a.do_path(p, cx));
    }

    /// What fighter `id` is doing becomes its job.
    pub fn make_job(&mut self, id: usize) {
        if let Some(Brain::Agent(a)) = self.fighters.get_mut(id).and_then(|f| f.ai.brain.as_mut()) {
            a.make_job();
        }
    }

    /// Every AI passive or not (`ai2_allpassive`, a cutscene): those there
    /// now, and — while on — those spawned later.
    pub fn set_all_passive(&mut self, on: bool) {
        self.ai.all_passive = on;
        for id in self.non_players() {
            self.set_passive(id, on);
        }
    }

    /// Makes fighter `id` passive (doing nothing, noticing nothing) or not.
    pub fn set_passive(&mut self, id: usize, on: bool) {
        if let Some(f) = self.fighters.get_mut(id) {
            if f.player {
                return;
            }
            f.passive = on;
        }
        if on
            && matches!(
                self.fighters.get(id).and_then(|f| f.ai.brain.as_ref()),
                Some(Brain::Agent(_))
            )
        {
            self.with_agent(id, |a, cx| a.stop(cx));
        }
    }

    /// Sends fighter `id` to raise the alarm at console `console_id` (None
    /// or 0: the nearest alarm console). A given console only has to be
    /// active and unused.
    pub fn order_alarm(&mut self, id: usize, console_id: Option<u16>) {
        if self.fighters.get(id).is_none_or(|f| f.passive) {
            return;
        }
        let pick = match console_id.filter(|&c| c != 0) {
            Some(cid) => match self
                .consoles
                .iter()
                .position(|k| k.id == cid && k.active && !k.triggered)
            {
                Some(c) => Some(c),
                None => return,
            },
            None => None,
        };
        self.with_agent(id, |a, cx| {
            let c = pick.or_else(|| a.nearest_alarm(cx));
            if c.is_some() {
                a.alarm_setup(c, cx);
            }
        });
    }

    /// Makes fighter `id` stand idle now (`ai2_idle`).
    pub fn order_idle(&mut self, id: usize) {
        self.with_agent(id, |a, cx| a.idle_now(cx));
    }

    /// Orders fighter `id` to attack fighter `target` (it knows where they
    /// are).
    /// (`force`: a forced target, else just a definite sighting.)
    pub fn order_attack(&mut self, id: usize, target: usize, force: bool) {
        let Some(t) = self.fighters.get(target) else {
            return;
        };
        let (team, feet, now) = (t.team(), t.feet(), self.now as u64);
        if let Some(p) = self
            .fighters
            .get_mut(id)
            .and_then(|f| f.ai.perception.as_mut())
        {
            if force {
                p.force_target(target, team, feet, now);
            } else {
                p.perceive(
                    Percept {
                        who: Some(target),
                        team: Some(team),
                        stimulus: Stimulus::SightDefinite,
                        strength: Strength::Definite,
                        location: feet,
                    },
                    0,
                    now,
                );
                p.notices.clear();
            }
        }
        if matches!(
            self.fighters.get(id).and_then(|f| f.ai.brain.as_ref()),
            Some(Brain::Agent(_))
        ) {
            self.with_agent(id, |a, cx| a.notice(Notice::Combat(target), cx));
        } else {
            self.fight(id, target);
        }
    }

    /// Poisons fighter `i` once (`chr_poison`, called each tick).
    pub fn poison(&mut self, i: usize, amount: i32, every: i32, initial: i32) {
        let now = self.now as u64;
        if let Some(f) = self.fighters.get_mut(i) {
            f.poison(now, amount, every, initial);
        }
    }

    /// Arms fighter `id` as `p` was placed: its gun (as full as placed) and
    /// what it carries.
    pub fn arm(&mut self, id: usize, p: &level::Placed) {
        {
            let inv = &mut self.fighters[id].inventory;
            inv.ammo = p.carries[0];
            inv.cells = p.carries[1];
            inv.hypos = p.carries[2];
            inv.shield = p.carries[3];
            inv.invisibility = p.carries[4];
            inv.drops = p.drops;
            inv.no_auto_drop = p.flags.iter().any(|f| f == "noAutoDrop");
            inv.lsi |= p.flags.iter().any(|f| f == "hasLsi");
            if let Some(w) = p.weapon.as_deref() {
                if self.give_weapon(id, w) {
                    if let (Some(pc), Some(g)) = (p.ammo_percent, self.fighters[id].hand) {
                        let gun = &mut self.armory.weapons[g];
                        gun.ammo = (u32::from(gun.class.max_ammo) * pc.min(100) / 100) as u16;
                    }
                } else {
                    eprintln!("ai: {}: no weapon class {w}", p.name);
                }
            }
        }
    }
}
