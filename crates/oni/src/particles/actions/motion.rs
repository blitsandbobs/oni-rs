//! Motion: moving along the velocity, spiralling, drifting, gravity and
//! air resistance, a set speed, turning about an axis, swerving from walls,
//! swirling at random.

use glam::{Mat3, Quat, Vec3};

use super::{getf, Act, Done, GO_ON, GRAVITY};
use crate::particles::class::{cflag, Kind};
use crate::particles::{pflag, Host, Particle, System, Val};

/// Along its velocity.
pub(super) fn move_line(p: &mut Particle, x: &Act) -> Done {
    if x.has_v() {
        p.position += p.velocity * x.dt;
    }
    GO_ON
}

/// The plane a spiral turns in: the orientation's X and Z axes, or, without
/// one, axes across the velocity.
fn spiral_axes(p: &Particle, has_o: bool) -> (Vec3, Vec3) {
    if has_o {
        (p.orientation.x_axis, p.orientation.z_axis)
    } else {
        let across = Vec3::new(-p.velocity.z, 0.0, p.velocity.x).normalize_or_zero();
        (across, across.cross(p.velocity).normalize_or_zero())
    }
}

impl System {
    /// The offset position spiralled about the particle's direction
    /// (`P3iAction_MoveSpiral`): its angle `theta` (a variable, in degrees)
    /// turns at the rate; the offset lies at the radius (0: the current
    /// one) in the spiral's plane.
    pub(super) fn move_spiral(&mut self, p: &mut Particle, x: &Act) -> Done {
        let v = x.var(p, 0)?;
        if !x.c.has(cflag::OFFSET_POS) || !(x.has_v() || x.has_o()) {
            return None;
        }
        let mut radius = self.f(x, 0)?;
        if radius.abs() < 0.01 {
            radius = p.offset.length();
        }
        let rate = self.f(x, 1)?;
        let mut theta = getf(p, v) + x.dt * rate;
        while theta < 0.0 {
            theta += 360.0;
        }
        while theta > 360.0 {
            theta -= 360.0;
        }
        p.vars[v] = Val::F(theta);
        // (As shipped: the sine from the cosine, negative below 180°.)
        let cos = theta.to_radians().cos();
        let mut sin = (1.0 - cos * cos).max(0.0).sqrt();
        if theta < 180.0 {
            sin = -sin;
        }
        let (across, up) = spiral_axes(p, x.has_o());
        p.offset = radius * (cos * across - sin * up);
        GO_ON
    }

    /// Accelerating along a direction, up to a top speed, the motion across
    /// it dying away (`P3iAction_MoveDrift`): without a top speed, steadily;
    /// with one, exponentially towards it (the exact solution, so it never
    /// overshoots). The direction is the particle's own (turned by its
    /// orientation) or the world's.
    pub(super) fn move_drift(&mut self, p: &mut Particle, x: &Act) -> Done {
        if !x.has_v() {
            return None;
        }
        let (accel, max_speed, sideways) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let mut dir = Vec3::new(self.f(x, 3)?, self.f(x, 4)?, self.f(x, 5)?);
        let space = x.raw(6)?;
        if space == 0 && x.has_o() {
            dir = p.orientation * dir;
        }
        if dir == Vec3::ZERO {
            return None;
        }
        let dir = dir.normalize();
        let mut axial = dir.dot(p.velocity);
        let mut across = p.velocity - dir * axial;
        if max_speed == 0.0 {
            axial += accel * x.dt;
        } else {
            axial = (axial - max_speed) * (-accel * x.dt).exp() + max_speed;
        }
        if sideways != 0.0 {
            across *= (-sideways * x.dt).exp();
        }
        p.velocity = dir * axial + across;
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }

    /// A spiralling particle sent off along its spiral's tangent
    /// (`P3iAction_SpiralTangent`; once): its velocity gains the spiral's
    /// speed (rate × radius) across the angle.
    pub(super) fn spiral_tangent(&mut self, p: &mut Particle, x: &Act) -> Done {
        if !x.has_v() {
            return None;
        }
        let (theta, radius, rate) = (self.f(x, 0)?.to_radians(), self.f(x, 1)?, self.f(x, 2)?);
        let speed = rate.to_radians() * radius;
        let (across, up) = spiral_axes(p, x.has_o());
        p.velocity -= speed * (theta.sin() * across + theta.cos() * up);
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }

    pub(super) fn move_gravity(&mut self, p: &mut Particle, x: &Act) -> Done {
        if x.has_v() {
            let g = self.f(x, 0)?;
            p.velocity.y -= GRAVITY * g * x.dt;
            p.flags |= pflag::VELOCITY_CHANGED;
        }
        GO_ON
    }

    /// Slowed exponentially toward a least speed.
    pub(super) fn move_resistance(&mut self, p: &mut Particle, x: &Act) -> Done {
        if x.has_v() {
            let (k, vmin) = (self.f(x, 0)?, self.f(x, 1)?);
            let m = p.velocity.length();
            if m > vmin {
                let to = vmin + (m - vmin) * (-k * x.dt).exp();
                p.velocity *= to / m;
                p.flags |= pflag::VELOCITY_CHANGED;
            }
        }
        GO_ON
    }

    /// Its speed set: along its own Y (keeping or killing its sideways
    /// motion), or along its velocity.
    pub(super) fn set_velocity(&mut self, p: &mut Particle, x: &Act) -> Done {
        if !x.has_v() {
            return None;
        }
        let speed = self.f(x, 0)?;
        let space = x.raw(1)?;
        let kill_sideways = x.raw(2)?;
        if x.has_o() && space == 0 {
            let dir = p.orientation.y_axis;
            let axial = dir.dot(p.velocity);
            let tangential = p.velocity - dir * axial;
            p.velocity = dir * speed;
            if kill_sideways == 0 {
                p.velocity += tangential;
            }
        } else {
            p.velocity = p.velocity.normalize_or_zero() * speed;
        }
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }

    /// Turns about its own or the world's X, Y or Z axis at the rate (its
    /// velocity too, if told to).
    pub(super) fn rotate(&mut self, p: &mut Particle, x: &Act) -> Done {
        let world = !x.has_o() || x.raw(0) == Some(1);
        let rate = self.f(x, 1)?;
        let with_velocity = x.raw(2).is_some_and(|v| v != 0);
        let axis = match x.a.kind {
            Kind::RotateX => 0,
            Kind::RotateY => 1,
            _ => 2,
        };
        let angle = (rate * x.dt).to_radians();
        let axis_v = if world {
            Mat3::IDENTITY.col(axis)
        } else {
            p.orientation.col(axis)
        };
        let r = Mat3::from_quat(Quat::from_axis_angle(axis_v.normalize_or(Vec3::Y), angle));
        if x.has_o() {
            p.orientation = r * p.orientation;
        }
        if with_velocity && x.has_v() {
            p.velocity = r * p.velocity;
            p.flags |= pflag::VELOCITY_CHANGED;
        }
        GO_ON
    }

    /// Swerves from walls ahead: every 0.2 s it looks ahead along its
    /// velocity; a wall found sets an axis (across the wall and the way it
    /// goes) and a turn rate, which then dies away. Its five variables keep
    /// the axis, the turn rate and the time to the next look.
    pub(super) fn avoid_walls(&mut self, p: &mut Particle, x: &Act, host: &mut dyn Host) -> Done {
        let (ax, ay, az, rs, tc) = (
            x.var(p, 0)?,
            x.var(p, 1)?,
            x.var(p, 2)?,
            x.var(p, 3)?,
            x.var(p, 4)?,
        );
        let (sense, turn, decay) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        if !x.has_v() {
            return None;
        }
        let mut axis = Vec3::new(getf(p, ax), getf(p, ay), getf(p, az));
        let mut rot = getf(p, rs);
        let mut until = getf(p, tc) - x.dt;
        let mut found = false;
        if until <= 0.0 {
            until = 0.2;
            let ray = p.velocity.normalize_or_zero() * sense;
            if ray.length_squared() > 0.0 {
                if let Some(k) = host.ray_env(p.position, ray) {
                    axis = k
                        .normal
                        .cross(ray)
                        .try_normalize()
                        .unwrap_or_else(|| Vec3::Y.cross(ray).normalize_or(Vec3::Y));
                    rot = turn;
                    found = true;
                }
            }
        }
        if !found {
            rot -= decay * x.dt;
            if rot < 1e-3 {
                rot = 0.0;
            }
        }
        if rot > 0.0 && axis.length_squared() > 1e-12 {
            let r = Mat3::from_quat(Quat::from_axis_angle(
                axis.normalize(),
                (rot * x.dt).to_radians(),
            ));
            p.velocity = r * p.velocity;
            if x.has_o() {
                p.orientation = r * p.orientation;
            }
            p.flags |= pflag::VELOCITY_CHANGED;
        }
        p.vars[ax] = Val::F(axis.x);
        p.vars[ay] = Val::F(axis.y);
        p.vars[az] = Val::F(axis.z);
        p.vars[rs] = Val::F(rot);
        p.vars[tc] = Val::F(until);
        GO_ON
    }

    /// Tumbles about an axis that itself turns round its own Y (the axis's
    /// angle kept in a variable).
    pub(super) fn random_swirl(&mut self, p: &mut Particle, x: &Act) -> Done {
        if !x.has_o() {
            return None;
        }
        let (base, delta, speed) = (self.f(x, 0)?, self.f(x, 1)?, self.f(x, 2)?);
        let v = x.var(p, 0)?;
        let angle =
            (getf(p, v) + (base + delta).to_radians() * x.dt).rem_euclid(std::f32::consts::TAU);
        p.vars[v] = Val::F(angle);
        let axis = angle.cos() * p.orientation.x_axis + angle.sin() * p.orientation.z_axis;
        if let Some(axis) = axis.try_normalize() {
            let r = Mat3::from_quat(Quat::from_axis_angle(axis, (speed * x.dt).to_radians()));
            if x.has_v() {
                p.velocity = r * p.velocity;
            }
            p.orientation = r * p.orientation;
        }
        p.flags |= pflag::VELOCITY_CHANGED;
        GO_ON
    }
}
