//! A point on a character's body for a particle emitter
//! (`ONrParticle3_FindBodySurfacePosition`, `ONrParticle3_FindBodyBonePosition`).
//!
//! Each body part is taken as a box (its geometry's), long along X. A
//! surface point is picked by area over the faces each part has; a bone
//! point by length along the part.

use glam::{Mat3, Vec3};

use crate::anim::skel::{Bounds, Character};

/// How many body parts a character has.
const PARTS: usize = 19;

/// The faces each part has (`ONcBodySurfacePartMasks`): 1 −X, 2 +X, 4 −Y,
/// 8 +Y, 16 −Z, 32 +Z; ends at the feet, head and hands.
const FACES: [u8; PARTS] = [
    60, 60, 60, 62, 60, 60, 62, 60, 60, 0, 62, 0, 60, 60, 62, 0, 60, 60, 62,
];

/// A point on `character`'s body: the part, the point in its space and — on
/// the surface — its orientation there (Y out, X along the part).
/// `radius`: how far out from the surface or bone. `r`: three random draws.
pub fn pick(
    character: &Character,
    surface: bool,
    radius: f32,
    r: [f32; 3],
) -> Option<(usize, Vec3, Option<Mat3>)> {
    let boxes: Vec<PartBox> = (0..PARTS).map(|b| PartBox::of(character, b)).collect();
    if surface {
        let (k, stop) = choose(boxes.iter().map(|b| b.area()), r[0])?;
        let (p, orientation) = boxes[k].surface_point(stop, r[1], r[2], radius);
        Some((k, p, Some(orientation)))
    } else {
        let (k, _) = choose(boxes.iter().map(|b| b.size().x), r[0])?;
        Some((k, boxes[k].bone_point(radius, r[1], r[2]), None))
    }
}

/// Picks one of `weights` with the random draw `r` (0..1): its index, and
/// how far into its weight the draw fell. None if there is no weight.
fn choose(weights: impl Iterator<Item = f32> + Clone, r: f32) -> Option<(usize, f32)> {
    let total: f32 = weights.clone().sum();
    if total <= 0.0 {
        return None;
    }
    let mut stop = (r * total).clamp(0.0, total - 0.01);
    for (k, w) in weights.enumerate() {
        if stop < w {
            return Some((k, stop));
        }
        stop -= w;
    }
    None
}

/// A body part as the emitters see it: its box in the bone's space, and the
/// faces it has (a bit each, as [`FACES`]).
#[derive(Clone, Copy)]
struct PartBox {
    lo: Vec3,
    hi: Vec3,
    faces: u8,
}

impl PartBox {
    fn of(character: &Character, bone: usize) -> PartBox {
        let b = character
            .parts
            .iter()
            .find(|p| p.bone == bone)
            .map_or(Bounds::default(), |p| p.bound_box);
        PartBox {
            lo: b.min,
            hi: b.max,
            faces: FACES[bone],
        }
    }

    fn size(self) -> Vec3 {
        self.hi - self.lo
    }

    fn has(self, face: usize) -> bool {
        self.faces & (1 << face) != 0
    }

    /// Each face's area (−X, +X, −Y, +Y, −Z, +Z); 0 for one it doesn't have.
    fn face_areas(self) -> [f32; 6] {
        let s = self.size();
        let all = [
            s.y * s.z,
            s.y * s.z,
            s.x * s.z,
            s.x * s.z,
            s.x * s.y,
            s.x * s.y,
        ];
        std::array::from_fn(|i| if self.has(i) { all[i] } else { 0.0 })
    }

    fn area(self) -> f32 {
        self.face_areas().iter().sum()
    }

    /// The face `stop` into its faces' area (the first if none).
    fn face_at(self, mut stop: f32) -> usize {
        for (i, a) in self.face_areas().into_iter().enumerate() {
            if stop < a {
                return i;
            }
            stop -= a;
        }
        0
    }

    /// The surface point `stop` into its faces' area (`u`, `v` across the
    /// face), `radius` out, and its orientation there.
    fn surface_point(self, stop: f32, u: f32, v: f32, radius: f32) -> (Vec3, Mat3) {
        let face = self.face_at(stop);
        // The face's own axis at its side; the other two across it.
        let (axis, ua, va) = [(0, 1, 2), (1, 2, 0), (2, 0, 1)][face / 2];
        let (lo, hi) = (self.lo, self.hi);
        let mut p = Vec3::ZERO;
        p[axis] = if face.is_multiple_of(2) {
            lo[axis]
        } else {
            hi[axis]
        };
        p[ua] = lerp(lo[ua], hi[ua], u);
        p[va] = lerp(lo[va], hi[va], v);
        self.push_out(face, p, radius)
    }

    /// Moves surface point `p` on `face` `radius` out, and the orientation
    /// there (Y out, X along the part). The ends are capped: near one, the
    /// way out is from the cap's centre (`project_3d`).
    fn push_out(self, face: usize, mut p: Vec3, radius: f32) -> (Vec3, Mat3) {
        let mid = (self.lo + self.hi) * 0.5;
        if let Some(cap_x) = self.end_cap(face, p.x) {
            let out = Vec3::new(p.x - cap_x, p.y - mid.y, p.z - mid.z).normalize_or_zero();
            let up = if cap_x > mid.x { 1.0 } else { -1.0 };
            let right = Vec3::new(0.0, -up * out.z, up * out.y)
                .try_normalize()
                .unwrap_or(Vec3::new(0.0, 0.0, up));
            let x = out.cross(right).try_normalize().unwrap_or(Vec3::Y);
            return (p + out * radius, Mat3::from_cols(x, out, right));
        }
        let out = Vec3::new(0.0, p.y - mid.y, p.z - mid.z).normalize_or_zero();
        p.y += radius * out.y;
        p.z += radius * out.z;
        let orientation = Mat3::from_cols(
            Vec3::X,
            Vec3::new(0.0, out.y, out.z),
            Vec3::new(0.0, -out.z, out.y),
        );
        (p, orientation)
    }

    /// The centre (x) of the end cap a point at `x` on an end face lies
    /// near, if any (only parts with that end have a cap there).
    fn end_cap(self, face: usize, x: f32) -> Option<f32> {
        if face >= 2 {
            return None;
        }
        let (lo, hi) = (self.lo, self.hi);
        let mid = (lo.x + hi.x) * 0.5;
        let cap = ((hi.y - lo.y) / 2.0).min((hi.z - lo.z) / 2.0);
        let (pos_cap, neg_cap) = ((hi.x - cap).max(mid), (lo.x + cap).min(mid));
        if self.has(0) && x < neg_cap {
            Some(neg_cap)
        } else if self.has(1) && x > pos_cap {
            Some(pos_cap)
        } else {
            None
        }
    }

    /// A point `u` (0..1) along the bone, `radius` out at angle `turn`
    /// (0..1 of a turn) round it.
    fn bone_point(self, radius: f32, u: f32, turn: f32) -> Vec3 {
        let (lo, hi) = (self.lo, self.hi);
        if radius <= 0.0 {
            return Vec3::new(lerp(lo.x, hi.x, u), 0.0, 0.0);
        }
        // (As shipped: with a radius the span runs from past the positive
        // cap to before the negative one, and every point lies the full
        // radius out — the end-cap radius it works out goes unused.)
        let cap = ((hi.y - lo.y) / 2.0).min((hi.z - lo.z) / 2.0);
        let (x_min, x_max) = (hi.x - cap + radius, lo.x + cap - radius);
        let th = turn * std::f32::consts::TAU;
        Vec3::new(lerp(x_min, x_max, u), th.cos() * radius, th.sin() * radius)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    (1.0 - t) * a + t * b
}
