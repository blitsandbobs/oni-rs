//! What each action does. An action list runs in order; an action may kill
//! the particle (ending everything) or stop the list. Each action is a
//! method of its own, by family: variables animated (`animate.rs`), the
//! particle's life and its action list (`control.rs`), emitters
//! (`emitters.rs`), damage (`damage.rs`), attractors (`attract.rs`), motion
//! (`motion.rs`), collisions (`collide.rs`) and sounds (`sound.rs`).

mod animate;
mod attract;
mod collide;
mod control;
mod damage;
mod emitters;
mod motion;
mod sound;

use glam::Vec3;

use super::class::{cflag, event, Action, Class, Classes, Kind, Value};
use super::{owner, pflag, Collision, Handle, Host, Outcome, Particle, System, Val};

/// Gravity, units per second² (1 unit = 10 cm).
const GRAVITY: f32 = 98.0;

/// An enum parameter read raw: an enum's value, a float's bits as a whole
/// number, nothing for anything else.
fn raw_enum(v: &Value) -> Option<u32> {
    match v {
        Value::Enum(e) => Some(*e),
        Value::Float(f) => Some(*f as u32),
        _ => None,
    }
}

/// A variable's value as a float (0 if it holds none).
fn getf(p: &Particle, v: usize) -> f32 {
    p.vars[v].f().unwrap_or(0.0)
}

impl Outcome {
    const DEAD: Outcome = Outcome {
        dead: true,
        stop: false,
    };
    const STOP: Outcome = Outcome {
        dead: false,
        stop: true,
    };
}

/// What one action did. None: it stopped short (a parameter it needs is
/// missing, or it doesn't apply), which goes on as if it had run.
type Done = Option<Outcome>;

/// The action ran: the list goes on.
const GO_ON: Done = Some(Outcome {
    dead: false,
    stop: false,
});

/// An event an action list runs for: which, when, the step's length (the
/// update list's), the collision that set it off, and whether a collision
/// is expected (the actions that skip one then don't run).
#[derive(Clone, Copy)]
pub(super) struct Event {
    pub(super) ev: usize,
    pub(super) t: f64,
    pub(super) dt: f32,
    pub(super) hit: Option<Collision>,
    pub(super) expect_collision: bool,
}

impl Event {
    /// Event `ev` at `t`, of no length and no collision.
    pub(super) fn at(ev: usize, t: f64) -> Event {
        Event {
            ev,
            t,
            dt: 0.0,
            hit: None,
            expect_collision: false,
        }
    }
}

/// One action being run: for which particle (its handle), the action, the
/// particle's class (and all of them), the time and the step's length, the
/// collision that set it off, and the variables as they were when the
/// action began.
#[derive(Clone, Copy)]
struct Act<'a> {
    h: Handle,
    a: &'a Action,
    c: &'a Class,
    classes: &'a Classes,
    t: f64,
    dt: f32,
    hit: Option<Collision>,
    vars: &'a [Val],
}

impl Act<'_> {
    /// The particle's slot for the action's `k`th variable (none: unset, or
    /// not one of the particle's).
    fn var(&self, p: &Particle, k: usize) -> Option<usize> {
        self.a.vars[k].filter(|&v| v < p.vars.len())
    }

    /// Parameter `k` read raw (see [`raw_enum`]).
    fn raw(&self, k: usize) -> Option<u32> {
        raw_enum(self.a.param(k))
    }

    /// The class moves (it has a velocity).
    fn has_v(&self) -> bool {
        self.c.has(cflag::VELOCITY)
    }

    /// The class has an orientation.
    fn has_o(&self) -> bool {
        self.c.has(cflag::ORIENTATION)
    }
}

impl System {
    /// Runs the action list of event `e` on `p`.
    pub(super) fn run(
        &mut self,
        p: &mut Particle,
        h: Handle,
        e: Event,
        host: &mut dyn Host,
    ) -> Outcome {
        let classes = self.classes.clone();
        let c = &classes.list[p.class];
        let range = c.events[e.ev].clone();
        let mut out = Outcome::default();
        for i in range {
            let Some(a) = c.actions.get(i) else { break };
            if e.ev == event::UPDATE && i < 32 && p.action_mask & (1 << i) != 0 {
                continue;
            }
            if (a.kind.not_if_stopped() && p.flags & pflag::STOPPED != 0)
                || (a.kind.not_if_chopped() && p.flags & pflag::CHOP != 0)
                || (a.kind.not_if_collision() && e.expect_collision)
            {
                continue;
            }
            let o = self.action(p, h, i, e, host);
            if o.dead {
                return o;
            }
            if o.stop {
                out.stop = true;
                break;
            }
        }
        out
    }

    /// Runs action `i` of `p`'s class.
    fn action(
        &mut self,
        p: &mut Particle,
        h: Handle,
        i: usize,
        e: Event,
        host: &mut dyn Host,
    ) -> Outcome {
        // (The variables as they were when the action began.)
        let mut vars = std::mem::take(&mut self.scratch_vars);
        vars.clear();
        vars.extend_from_slice(&p.vars);
        let classes = self.classes.clone();
        let c = &classes.list[p.class];
        let x = Act {
            h,
            a: &c.actions[i],
            c,
            classes: &classes,
            t: e.t,
            dt: e.dt,
            hit: e.hit,
            vars: &vars,
        };
        let o = self.dispatch(p, &x, host).unwrap_or_default();
        self.scratch_vars = vars;
        o
    }

    /// The action's float parameter `k`, evaluated now.
    fn f(&mut self, x: &Act, k: usize) -> Option<f32> {
        self.eval_f(x.a.param(k), x.vars)
    }

    fn dispatch(&mut self, p: &mut Particle, x: &Act, host: &mut dyn Host) -> Done {
        match x.a.kind {
            Kind::AnimateLinear => self.animate_linear(p, x),
            Kind::AnimateAccel => self.animate_accel(p, x),
            Kind::AnimateRandom => self.animate_random(p, x),
            Kind::AnimatePingpong => self.animate_pingpong(p, x),
            Kind::AnimateLoop => self.animate_loop(p, x),
            Kind::AnimateToValue => self.animate_to_value(p, x),
            Kind::SetVariable => self.set_variable(p, x),
            Kind::RecalculateAll => self.recalculate_all(p, x),
            Kind::SuperParticle => self.super_particle(p, x, host),
            Kind::ColorInterpolate => self.color_interpolate(p, x),
            Kind::FadeOut => self.fade_out(p, x),
            Kind::EnableAtTime | Kind::DisableAtTime => self.enable_at_time(p, x),
            Kind::EnableAbove | Kind::EnableBelow => self.enable_by_value(p, x),
            Kind::EnableNow | Kind::DisableNow => enable_now(p, x),
            Kind::Die => Some(Outcome::DEAD),
            Kind::SetLifetime => self.set_lifetime(p, x),
            Kind::Chop => self.chop(p, x),
            Kind::Show => {
                p.flags &= !pflag::HIDDEN;
                GO_ON
            }
            Kind::Hide => {
                p.flags |= pflag::HIDDEN;
                GO_ON
            }
            Kind::KillBeyondPoint => self.kill_beyond_point(p, x),
            Kind::SetTextureTick => self.set_texture_tick(p, x),
            Kind::RandomTextureFrame => self.random_texture_frame(p, x),
            Kind::Explode => self.explode(p, x, host),
            Kind::Stop => self.stop(p, x, host),
            Kind::StopIfBreakable => stop_if_breakable(x, host),
            Kind::StopIfSlow => self.stop_if_slow(p, x),
            Kind::StopLink => {
                p.link = None;
                GO_ON
            }
            Kind::BreakLink => {
                p.flags |= pflag::BREAK_LINKS_TO_ME;
                GO_ON
            }
            Kind::EmitActivate => emit_activate(p, x),
            Kind::EmitDeactivate => emit_deactivate(p, x),
            Kind::EmitParticles => self.emit_particles(p, x, host),
            Kind::KillLastEmitted | Kind::ExplodeLastEmitted => self.kill_last_emitted(p, x, host),
            Kind::SuperballTrigger => self.superball_trigger(p, x, host),
            Kind::DamageHitChar => self.damage_hit_char(p, x, host),
            Kind::DamageBlast => self.damage_blast(p, x, host),
            Kind::DamageEnvironment => self.damage_environment(x, host),
            Kind::GlassCharge => self.glass_charge(p, x, host),
            Kind::FindAttractor => self.seek_attractor(p, x, host),
            Kind::AttractHoming => self.attract_homing(p, x, host),
            Kind::AttractSpring => self.attract_spring(p, x, host),
            Kind::AttractGravity => self.attract_gravity(p, x, host),
            Kind::MoveLine => move_line(p, x),
            Kind::MoveSpiral => self.move_spiral(p, x),
            Kind::MoveDrift => self.move_drift(p, x),
            Kind::SpiralTangent => self.spiral_tangent(p, x),
            Kind::MoveGravity => self.move_gravity(p, x),
            Kind::MoveResistance => self.move_resistance(p, x),
            Kind::SetVelocity => self.set_velocity(p, x),
            Kind::RotateX | Kind::RotateY | Kind::RotateZ => self.rotate(p, x),
            Kind::AvoidWalls => self.avoid_walls(p, x, host),
            Kind::RandomSwirl => self.random_swirl(p, x),
            Kind::CollisionEffect => self.collision_effect_action(p, x, host),
            Kind::Bounce => self.bounce(p, x),
            Kind::StickToWall => stick_to_wall(p, x),
            Kind::ImpulseSound => self.impulse_sound(p, x),
            Kind::SoundStart => self.sound_start(p, x),
            Kind::SoundEnd => self.sound_end(p, x),
            Kind::ImpactEffect => self.impact_effect(p, x),
            // Changing class (no shipped class uses it) and the actions with
            // no procedure in the original.
            _ => GO_ON,
        }
    }

    /// A particle's damage owner (`0` if its class keeps none; falling and
    /// acts of god count as no owner).
    fn owner_word(&self, p: &Particle, c: &Class) -> u32 {
        if !c.has(cflag::OWNER) {
            return 0;
        }
        match p.owner & owner::TYPE_MASK {
            owner::FALLING | owner::ACT_OF_GOD => 0,
            _ => p.owner,
        }
    }

    fn random_unit_dir(&mut self) -> Vec3 {
        let v = Vec3::new(
            self.signed_random(),
            self.signed_random(),
            self.signed_random(),
        );
        v.normalize_or(Vec3::Y)
    }
}

use collide::stick_to_wall;
use control::{enable_now, stop_if_breakable};
use emitters::{emit_activate, emit_deactivate};
use motion::move_line;
