//! Emitting particles: where a burst's
//! particles start, which way they fly and face, what they inherit.

use std::cell::Cell;
use std::f32::consts::TAU;
use std::rc::Rc;

use glam::{Mat3, Mat4, Vec3};

use super::class::{self, cflag, eflag, Direction, Link, Orient, Position};
use super::{Handle, Host, Particle, System, HZ};

/// An orthonormal frame with `dir` as forward (Y) and `up` as the up hint
/// (Z); falls back to world up, then world Z, when they are parallel.
pub(super) fn basis(dir: Vec3, up: Vec3) -> Mat3 {
    let Some(d) = dir.try_normalize() else {
        return Mat3::IDENTITY;
    };
    let right = d
        .cross(up)
        .try_normalize()
        .or_else(|| d.cross(Vec3::Y).try_normalize())
        .or_else(|| d.cross(Vec3::Z).try_normalize())
        .unwrap_or(Vec3::X);
    let up = right.cross(d).normalize();
    Mat3::from_cols(right, d, up)
}

/// An emitted particle's orientation (`P3rConstructOrientation`): its
/// forward (Y) from `dir_o`, its up (Z) as near `up_o` as square to it.
/// `parent`: the emitter's orientation; `offset`: where the particle starts
/// from the emitter; `vel`: the way it is sent.
fn construct_orientation(
    dir_o: Orient,
    up_o: Orient,
    parent: Option<Mat3>,
    offset: Vec3,
    vel: Vec3,
) -> Mat3 {
    let p = parent.unwrap_or(Mat3::IDENTITY);
    let axis = |world: bool, axis: usize, negative: bool| {
        let v = if world { Mat3::IDENTITY } else { p }.col(axis);
        if negative {
            -v
        } else {
            v
        }
    };
    // Up along the very axis it faces (the same space): the next axis's +
    // instead (X → Y, Y → Z, Z → X; the original's table).
    let up_o = match (dir_o, up_o) {
        (
            Orient::Axis {
                world: w1,
                axis: a1,
                ..
            },
            Orient::Axis {
                world: w2,
                axis: a2,
                ..
            },
        ) if w1 == w2 && a1 == a2 => Orient::Axis {
            world: w1,
            axis: (a1 + 1) % 3,
            negative: false,
        },
        _ => up_o,
    };
    // Its forward: a missing velocity or offset falls back to the parent's
    // Y or Z (unturned).
    let dir = match dir_o {
        Orient::Axis {
            world,
            axis: a,
            negative,
        } => axis(world, a, negative),
        Orient::Velocity => vel.try_normalize().unwrap_or(p.y_axis),
        Orient::ReverseVelocity => vel.try_normalize().map_or(p.y_axis, |v| -v),
        Orient::TowardsEmitter => offset.try_normalize().map_or(p.z_axis, |v| -v),
        Orient::AwayFromEmitter => offset.try_normalize().unwrap_or(p.z_axis),
    };
    // Its up hint — none for a missing one (then world Y).
    let up = match up_o {
        Orient::Axis {
            world,
            axis: a,
            negative,
        } => axis(world, a, negative),
        Orient::Velocity => vel,
        Orient::ReverseVelocity => -vel,
        Orient::TowardsEmitter => -offset,
        Orient::AwayFromEmitter => offset,
    };
    let right = match dir.cross(up).try_normalize() {
        Some(r) => r,
        // Aligned: world Y as the up; facing straight up or down, +Z as the
        // right.
        None => match Vec3::new(-dir.z, 0.0, dir.x).try_normalize() {
            Some(r) => r,
            None if dir.y.abs() < 1e-12 => return Mat3::IDENTITY,
            None => Vec3::Z,
        },
    };
    let up = right.cross(dir).normalize_or_zero();
    Mat3::from_cols(right, dir, up)
}

impl System {
    /// A random unit vector.
    pub(super) fn random_unit(&mut self) -> Vec3 {
        loop {
            let v = Vec3::new(
                self.signed_random(),
                self.signed_random(),
                self.signed_random(),
            );
            let l = v.length_squared();
            if l > 1e-4 && l <= 1.0 {
                return v / l.sqrt();
            }
        }
    }

    /// A direction in a cone of `angle` degrees around +Y; `bias` > 0
    /// pulls it toward the centre. Returns it and the random fraction used.
    fn cone(&mut self, angle: f32, bias: f32, theta: Option<f32>) -> (Vec3, f32) {
        let mut c = self.random();
        if bias > 0.0 {
            c = c.powf(bias + 1.0);
        } else if bias < 0.0 {
            c = c.powf(1.0 / (1.0 - bias));
        }
        let phi = (c * angle).to_radians();
        let theta = theta.unwrap_or_else(|| TAU * self.random());
        (
            Vec3::new(theta.cos() * phi.sin(), phi.cos(), theta.sin() * phi.sin()),
            c,
        )
    }

    /// Emits `bursts` bursts from emitter `e` of `parent` at time `t`.
    pub(super) fn emit(
        &mut self,
        parent: &mut Particle,
        ph: Handle,
        e: usize,
        t: f64,
        bursts: u32,
        host: &mut dyn Host,
    ) {
        for _ in 0..bursts {
            self.emit_burst(parent, ph, e, t, host);
        }
    }

    fn emit_burst(
        &mut self,
        parent: &mut Particle,
        ph: Handle,
        e: usize,
        t: f64,
        host: &mut dyn Host,
    ) {
        let classes = self.classes.clone();
        let Some(b) = self.burst(&classes, parent, e, t, host) else {
            return;
        };
        for i in 0..b.count {
            // (Drawn in the original's order: the body point, the offset,
            // the direction, then the speed.)
            let body = self.body_point(&b, parent, host);
            let (offset, mut char_value) = self.start_offset(&b);
            let target = b.target(parent, i);
            let (dir, world_dir, cone_value) = self.start_direction(&b, parent, i, target, host);
            char_value = cone_value.or(char_value);
            let speed = self.start_speed(&b, char_value);
            let start = Start {
                offset,
                body,
                dir,
                world_dir,
                speed,
                target,
            };
            let child = self.place_child(&b, parent, ph, start);
            let h = self.created(child, t, host);
            parent.emitters[e].last = h;
            if h.is_none() {
                return;
            }
        }
    }

    /// A burst from emitter `e` of `parent`, if it emits now: none when the
    /// emitter has no class, the cutscene killed what the child would be,
    /// or the chance roll fails.
    fn burst<'a>(
        &mut self,
        classes: &'a class::Classes,
        parent: &Particle,
        e: usize,
        t: f64,
        host: &mut dyn Host,
    ) -> Option<Burst<'a>> {
        let pc = &classes.list[parent.class];
        let def = &pc.emitters[e];
        let child_class = def.class?;
        let cc = &classes.list[child_class];
        if parent.flags & super::pflag::CUTSCENE_KILLED != 0
            && cc.has(cflag::DIE_ON_CUTSCENE | cflag::EXPIRE_ON_CUTSCENE)
        {
            return None;
        }
        if def.chance < u16::MAX && self.rand16() >= def.chance {
            return None;
        }
        let mut count = def.burst.floor() as usize;
        if self.random() < def.burst.fract() {
            count += 1;
        }
        // Emitting toward attractors: the parent's candidates.
        let wants_targets = def.direction.kind == Direction::Attractor
            || cc
                .attractor
                .as_ref()
                .is_some_and(|a| a.iterator == class::Iterator::EmittedTowards);
        let mut targets = Vec::new();
        if wants_targets {
            targets = self
                .attractor_candidates(parent, host)
                .into_iter()
                .map(|x| x.0)
                .take(32)
                .collect();
            if def.flags & eflag::ONE_PER_ATTRACTOR != 0 {
                let n = if def.flags & eflag::AT_LEAST_ONE != 0 {
                    targets.len().max(1)
                } else {
                    targets.len()
                };
                count *= n;
            }
        }
        let per = count.checked_div(targets.len().max(1)).unwrap_or(1).max(1);
        // A parent riding a matrix: a child that rides matrices shares it
        // (staying in its space); any other child is baked into the world.
        let applied = match (&parent.matrix, cc.has(cflag::DYNAMIC_MATRIX)) {
            (Some(m), false) => Some(m.get()),
            _ => None,
        };
        let shared = if cc.has(cflag::DYNAMIC_MATRIX) {
            parent.matrix.clone()
        } else {
            None
        };
        Some(Burst {
            e,
            def,
            pc,
            cc,
            child_class,
            count,
            targets,
            per,
            parent_orient: pc.has(cflag::ORIENTATION).then_some(parent.orientation),
            applied,
            shared,
            tick: (t * HZ).round() as u32,
            vars: parent.vars.clone(),
        })
    }

    /// Position parameter `k`, evaluated now (0 if it won't).
    fn position_param(&mut self, b: &Burst, k: usize) -> f32 {
        self.eval_f(&b.def.position.values[k], &b.vars)
            .unwrap_or(0.0)
    }

    /// Direction parameter `k`, evaluated now (0 if it won't).
    fn direction_param(&mut self, b: &Burst, k: usize) -> f32 {
        self.eval_f(&b.def.direction.values[k], &b.vars)
            .unwrap_or(0.0)
    }

    /// On the owner's body (`P3cEmitterPosition_BodySurface` / `BodyBones`):
    /// the part's matrix, the point in its space, its orientation there;
    /// none (the emitter's own point) when the owner is no character.
    fn body_point(
        &mut self,
        b: &Burst,
        parent: &Particle,
        host: &mut dyn Host,
    ) -> Option<BodyPoint> {
        let kind = b.def.position.kind;
        if !matches!(kind, Position::BodySurface | Position::BodyBones) {
            return None;
        }
        let who =
            b.pc.has(cflag::OWNER)
                .then(|| super::owner::character(parent.owner))
                .flatten();
        let (Some(who), Some(radius)) = (who, self.eval_f(&b.def.position.values[0], &b.vars))
        else {
            return None;
        };
        let r = [self.random(), self.random(), self.random()];
        host.body_point(who, kind == Position::BodySurface, radius, r)
    }

    /// Where a particle starts from the emitter, by the emitter's position
    /// kind; and the random fraction a stratified speed follows, if the
    /// kind draws one.
    fn start_offset(&mut self, b: &Burst) -> (Vec3, Option<f32>) {
        let kind = b.def.position.kind;
        match kind {
            Position::Point | Position::BodySurface | Position::BodyBones => (Vec3::ZERO, None),
            Position::Line => {
                let s = self.signed_random();
                (
                    Vec3::new(self.position_param(b, 0) * s, 0.0, 0.0),
                    Some(s.abs()),
                )
            }
            Position::Circle | Position::Cylinder => {
                let (h, (lo, hi)) = if kind == Position::Cylinder {
                    let h = self.position_param(b, 0);
                    (h, (self.position_param(b, 1), self.position_param(b, 2)))
                } else {
                    (0.0, (self.position_param(b, 0), self.position_param(b, 1)))
                };
                let c = self.random();
                let r = lo + (hi - lo) * c;
                let th = TAU * self.random();
                (
                    Vec3::new(r * th.cos(), h * self.random(), r * th.sin()),
                    Some(c),
                )
            }
            Position::Sphere => {
                let (lo, hi) = (self.position_param(b, 0), self.position_param(b, 1));
                let c = self.random();
                (self.random_unit() * (lo + (hi - lo) * c), Some(c))
            }
            Position::Offset => (
                Vec3::new(
                    self.position_param(b, 0),
                    self.position_param(b, 1),
                    self.position_param(b, 2),
                ),
                None,
            ),
        }
    }

    /// Which way particle `i` flies, by the emitter's direction kind (in the
    /// emitter's space, or the world's for an attractor); whether that is
    /// the world's; and the random fraction a cone drew (a stratified
    /// speed follows it).
    fn start_direction(
        &mut self,
        b: &Burst,
        parent: &Particle,
        i: usize,
        target: Option<usize>,
        host: &mut dyn Host,
    ) -> (Vec3, bool, Option<f32>) {
        match b.def.direction.kind {
            Direction::Straight => (Vec3::Y, false, None),
            Direction::Random => (self.random_unit(), false, None),
            Direction::Cone => {
                let (angle, bias) = (self.direction_param(b, 0), self.direction_param(b, 1));
                let (d, c) = self.cone(angle, bias, None);
                (d, false, Some(c))
            }
            // On the cone's edge — at its angle exactly, not within it — a
            // burst spread evenly round from the offset.
            Direction::Ring => {
                let phi = self.direction_param(b, 0).to_radians();
                let from = self.direction_param(b, 1);
                let th = from.to_radians() + i as f32 * TAU / b.count.max(1) as f32;
                let d = Vec3::new(th.cos() * phi.sin(), phi.cos(), th.sin() * phi.sin());
                (d, false, None)
            }
            Direction::Offset => {
                let d = Vec3::new(
                    self.direction_param(b, 0),
                    self.direction_param(b, 1),
                    self.direction_param(b, 2),
                );
                (d, false, None)
            }
            Direction::Inaccurate => {
                let (base, inacc, bias) = (
                    self.direction_param(b, 0),
                    self.direction_param(b, 1),
                    self.direction_param(b, 2),
                );
                let angle = base + inacc * host.inaccuracy(parent.owner);
                let (d, c) = self.cone(angle, bias, None);
                (d, false, Some(c))
            }
            Direction::Attractor => {
                let from = self.world_position(parent);
                match target.and_then(|w| host.targets().into_iter().find(|t| t.who == w)) {
                    Some(tg) => ((tg.position - from).normalize_or(Vec3::Y), true, None),
                    None => (Vec3::Y, false, None),
                }
            }
        }
    }

    /// The speed a particle starts at: the emitter's, or (stratified) the
    /// way between its two by the fraction the position or direction drew.
    fn start_speed(&mut self, b: &Burst, char_value: Option<f32>) -> f32 {
        let speed = &b.def.speed;
        let v1 = self.eval_f(&speed.values[0], &b.vars).unwrap_or(0.0);
        if speed.stratified {
            let v2 = self.eval_f(&speed.values[1], &b.vars).unwrap_or(0.0);
            v1 + char_value.unwrap_or(0.0) * (v2 - v1)
        } else {
            v1
        }
    }

    /// The child made and set going: what it inherits, where it starts,
    /// its velocity, its orientation and its attractor.
    fn place_child(&mut self, b: &Burst, parent: &Particle, ph: Handle, s: Start) -> Particle {
        let (def, cc) = (b.def, b.cc);
        let mut child = self.create(b.child_class, b.tick);
        // The parent's colour, into the child's tint variable.
        if def.flags & eflag::INHERIT_TINT != 0 {
            let classes = self.classes.clone();
            if let class::Value::Var(k) = classes.list[b.child_class].tint {
                if let Some(t) = self.eval(&classes.list[parent.class].tint, &parent.vars) {
                    if let Some(v) = child.vars.get_mut(k) {
                        *v = t;
                    }
                }
            }
        }
        if def.flags & eflag::ORIENT_TO_VELOCITY != 0 {
            child.flags |= super::pflag::ORIENT_TO_VELOCITY;
        }
        child.flags |= parent.flags & (super::pflag::TEMPORARY | super::pflag::CUTSCENE_KILLED);
        child.link = match def.link {
            Link::None => None,
            Link::Emitter => Some(ph),
            Link::Inherited => parent.link,
            Link::LastEmission(k) => parent.emitters.get(k).and_then(|s| s.last),
        };
        child.owner = if b.pc.has(cflag::OWNER) {
            parent.owner
        } else {
            0
        };
        child.matrix = b.shared.clone();

        // Position: the parent's (offset included), the emit offset turned
        // by its orientation; both through a baked matrix. On a body, the
        // point itself: a child that rides matrices rides the part's; any
        // other is put in the world through it.
        let rot = b.parent_orient.unwrap_or(Mat3::IDENTITY);
        let mut m3 = b.applied.map(Mat3::from_mat4);
        let mut off = rot * s.offset;
        if let Some((cell, at, _)) = &s.body {
            if cc.has(cflag::DYNAMIC_MATRIX) {
                child.matrix = Some(cell.clone());
                m3 = None;
                child.position = *at;
            } else {
                let m = cell.get();
                m3 = Some(Mat3::from_mat4(m));
                child.matrix = None;
                child.position = m.transform_point3(*at);
            }
            child.offset = Vec3::ZERO;
            off = Vec3::ZERO;
        } else {
            let mut base = parent.position + parent.offset;
            if let Some(m) = b.applied {
                base = m.transform_point3(base);
                off = m3.unwrap() * off;
            }
            if cc.has(cflag::OFFSET_POS) {
                child.position = base;
                child.offset = off;
            } else {
                child.position = base + off;
            }
        }
        // Velocity.
        let mut d = s.dir;
        if !s.world_dir {
            d = rot * d;
            if let Some(m) = m3 {
                d = m * d;
            }
        }
        if cc.has(cflag::VELOCITY) {
            child.velocity = d * s.speed;
            if def.flags & eflag::ADD_PARENT_VELOCITY != 0 {
                child.velocity += parent.velocity;
            }
        }
        // Orientation: on the body's surface, the way out there (through the
        // part's matrix unless riding it); else built from the kinds.
        if cc.has(cflag::ORIENTATION) {
            child.orientation = match s.body.as_ref().and_then(|b| b.2) {
                Some(o) => m3.map_or(o, |m| m * o),
                None => {
                    let po = b.parent_orient.map(|o| m3.map_or(o, |m| m * o));
                    construct_orientation(def.orient_dir, def.orient_up, po, off, d)
                }
            };
        }
        // An attractor handed down by the emitter.
        if let Some(a) = cc.attractor.as_ref() {
            match a.iterator {
                class::Iterator::EmittedTowards => child.attractor = s.target,
                class::Iterator::Parent => child.attractor = parent.attractor,
                _ => {}
            }
            if child.attractor.is_some() {
                child.flags |= super::pflag::HAS_ATTRACTOR;
                child.attractor_check = b.tick + (self.random() * 10.0) as u32;
            }
        }
        child
    }
}

/// A point on a body to emit from (see [`Host::body_point`]).
type BodyPoint = (Rc<Cell<Mat4>>, Vec3, Option<Mat3>);

/// One burst being emitted: from emitter `e` (its definition), the parent's
/// class and the child's, how many, the attractors it emits toward (and
/// how many particles each), the parent's orientation, the matrix baked in
/// (a child that doesn't ride it) or shared (one that does), the tick, and
/// the parent's variables as the burst began.
struct Burst<'a> {
    e: usize,
    def: &'a class::Emitter,
    pc: &'a class::Class,
    cc: &'a class::Class,
    child_class: class::ClassId,
    count: usize,
    targets: Vec<usize>,
    per: usize,
    parent_orient: Option<Mat3>,
    applied: Option<Mat4>,
    shared: Option<Rc<Cell<Mat4>>>,
    tick: u32,
    vars: Vec<super::Val>,
}

impl Burst<'_> {
    /// The attractor particle `i` heads for: one each in turn (several
    /// particles each, when one per attractor), else round them all (from
    /// where the emitter's count left off, when rotating).
    fn target(&self, parent: &Particle, i: usize) -> Option<usize> {
        if self.targets.is_empty() {
            None
        } else if self.def.flags & eflag::ONE_PER_ATTRACTOR != 0 {
            self.targets.get(i / self.per).copied()
        } else {
            let k = if self.def.flags & eflag::ROTATE_ATTRACTORS != 0 {
                i + parent.emitters[self.e].count as usize
            } else {
                i
            };
            self.targets.get(k % self.targets.len()).copied()
        }
    }
}

/// How one particle of a burst starts: its offset from the emitter (or the
/// body point), which way and how fast it flies (and whether that way is
/// the world's), the attractor it heads for.
struct Start {
    offset: Vec3,
    body: Option<BodyPoint>,
    dir: Vec3,
    world_dir: bool,
    speed: f32,
    target: Option<usize>,
}
