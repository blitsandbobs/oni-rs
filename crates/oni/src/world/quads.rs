//! The level's quads as the engine's collision queries see them
//! (`levels/NN/quads.bin`; its layout is on the writer, `oni-convert`'s
//! `convert_quads`): every quad with its
//! corners, flags, plane and baked shades — what decals are built on
//!. The two queries are the original's
//! (`BFW_Akira_Collision.c`): a sphere swept along a vector, and a ray.

use std::cell::RefCell;
use std::path::Path;

use glam::Vec3;

/// `AKcGQ_Flag_*` (`BFW_Akira.h`).
pub mod flag {
    pub const JELLO: u32 = 1 << 5;
    pub const TRIANGLE: u32 = 1 << 6;
    pub const TRANSPARENT: u32 = 1 << 7;
    pub const DRAW_BOTH_SIDES: u32 = 1 << 9;
    pub const NO_COLLISION: u32 = 1 << 11;
    pub const INVISIBLE: u32 = 1 << 13;
    pub const NO_OBJECT_COLLISION: u32 = 1 << 14;
    pub const NO_CHARACTER_COLLISION: u32 = 1 << 15;
    /// Set by the original's importer: a floor or ceiling (`|n.y| > 0.5`),
    /// else a wall.
    #[allow(dead_code)] // (Everything that isn't a wall: queries skip walls.)
    pub const FLOOR_CEILING: u32 = 1 << 19;
    pub const WALL: u32 = 1 << 20;
    pub const BROKEN_GLASS: u32 = 1 << 18;
    pub const NO_DECAL: u32 = 1 << 23;
    /// Set at load from the texture's material (glass).
    pub const BREAKABLE: u32 = 1 << 21;
    pub const FURNITURE: u32 = 1 << 24;
    pub const SOUND_TRANSPARENT: u32 = 1 << 27;
    /// What the player's line of sight passes (`AKcGQ_Flag_LOS_CanSee_Skip_Player`).
    pub const LOS_SEE_PLAYER: u32 = INVISIBLE | TRANSPARENT | JELLO | BROKEN_GLASS;
    /// What an AI's line of sight passes (`_CanSee_Skip_AI`).
    pub const LOS_SEE_AI: u32 = INVISIBLE | TRANSPARENT | BROKEN_GLASS;
    /// What an AI may shoot through (`_CanShoot_Skip_AI`).
    pub const LOS_SHOOT_AI: u32 = INVISIBLE | BREAKABLE | BROKEN_GLASS;
    /// What sound passes (`AKcGQ_Flag_SoundOcclude_Skip`).
    pub const SOUND_OCCLUDE_SKIP: u32 =
        NO_COLLISION | NO_OBJECT_COLLISION | BROKEN_GLASS | SOUND_TRANSPARENT;
    /// What objects (and particles) pass through.
    pub const OBJ_COL_SKIP: u32 = NO_COLLISION | NO_OBJECT_COLLISION | BROKEN_GLASS;
    /// Drawn from both sides (the decal code's two-sided test: without jello).
    pub const TWO_SIDED: u32 = TRANSPARENT | DRAW_BOTH_SIDES;
    /// What characters pass through.
    pub const CHR_COL_SKIP: u32 = NO_COLLISION | NO_CHARACTER_COLLISION | BROKEN_GLASS;
    /// The room graph's portals (door, ghost, stairs up / down): the
    /// original's importer leaves them out of the octree every query uses,
    /// so nothing ever meets them (`AKcGQ_Flag_PathfindingMask`).
    pub const PATHFINDING: u32 = 0xF;
    /// Two-sided as collision counts it (`AKcGQ_Flag_2Sided`: with jello).
    pub const AK_2SIDED: u32 = TRANSPARENT | DRAW_BOTH_SIDES | JELLO;
}

/// `UUcEpsilon` and the "sloppy" one.
const EPSILON: f32 = 1.0 / 1024.0;
const SLOPPY: f32 = 0.1;
/// At most this many quads come back from a sphere (`AKcMaxNumCollisions`).
pub const MAX_COLLISIONS: usize = 255;

#[derive(Clone, Debug)]
// (Texture and object: for materials and moving objects, still to use.)
pub struct Quad {
    pub points: [u32; 4],
    pub flags: u32,
    /// Plane index; the top bit negates it.
    pub plane: u32,
    /// Baked corner shades (`0xAARRGGBB`).
    pub shades: [u32; 4],
    pub texture: u16,
    pub object_tag: u32,
    pub min: Vec3,
    pub max: Vec3,
    /// The script reference that shows and hides it (`env_show`).
    pub env_ref: Option<u32>,
}

impl Quad {
    /// Corners used: a triangle's three, else four.
    pub fn corners(&self) -> usize {
        if self.flags & flag::TRIANGLE != 0 {
            3
        } else {
            4
        }
    }
}

/// A quad a query found: which, where, how far (the sort key's distance).
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub quad: u32,
    pub point: Vec3,
    pub distance: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Quads {
    pub points: Vec<Vec3>,
    pub planes: Vec<[f32; 4]>,
    /// Per texture-map entry, the texture's name (as its PNG is named).
    pub textures: Vec<String>,
    pub quads: Vec<Quad>,
    /// Which quads lie over each square of the ground (a lookup only: the
    /// queries' answers don't depend on it).
    grid: Grid,
}

/// Quads by the squares (in x and z) their boxes cover.
#[derive(Clone, Debug, Default)]
struct Grid {
    origin: [f32; 2],
    size: [usize; 2],
    cells: Vec<Vec<u32>>,
}

/// A grid square's side.
const CELL: f32 = 32.0;

thread_local! {
    /// [`Quads::candidates`]' scratch: per quad, the query that last saw it.
    static SEEN: RefCell<(Vec<u32>, u32)> = const { RefCell::new((Vec::new(), 0)) };
}

impl Grid {
    /// The cell (x or z, by `axis`) holding coordinate `v`, kept on the grid.
    fn cell_of(&self, v: f32, axis: usize) -> usize {
        (((v - self.origin[axis]) / CELL).floor().max(0.0) as usize).min(self.size[axis] - 1)
    }

    /// The cells (by index) within half a unit of `p` — and, across a
    /// corner since the last sample (`prev`, updated), the two beside it.
    fn cells_near(&self, p: Vec3, prev: &mut Option<(usize, usize)>) -> Vec<usize> {
        let (cx, cz) = (self.cell_of(p.x, 0), self.cell_of(p.z, 1));
        let mut cells: Vec<(usize, usize)> = [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)]
            .iter()
            .map(|(dx, dz)| (self.cell_of(p.x + dx, 0), self.cell_of(p.z + dz, 1)))
            .collect();
        if let Some((px, pz)) = *prev {
            if px != cx && pz != cz {
                cells.push((cx, pz));
                cells.push((px, cz));
            }
        }
        *prev = Some((cx, cz));
        cells
            .into_iter()
            .map(|(x, z)| z * self.size[0] + x)
            .collect()
    }

    fn build(quads: &[Quad]) -> Grid {
        if quads.is_empty() {
            return Grid::default();
        }
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for q in quads {
            lo = [lo[0].min(q.min.x), lo[1].min(q.min.z)];
            hi = [hi[0].max(q.max.x), hi[1].max(q.max.z)];
        }
        let size = [
            ((hi[0] - lo[0]) / CELL) as usize + 1,
            ((hi[1] - lo[1]) / CELL) as usize + 1,
        ];
        let mut g = Grid {
            origin: lo,
            size,
            cells: vec![Vec::new(); size[0] * size[1]],
        };
        for (k, q) in quads
            .iter()
            .enumerate()
            .filter(|(_, q)| q.flags & flag::PATHFINDING == 0)
        {
            let (x0, z0, x1, z1) = g.span(q.min, q.max);
            for z in z0..=z1 {
                for x in x0..=x1 {
                    g.cells[z * size[0] + x].push(k as u32);
                }
            }
        }
        g
    }

    /// The squares a box covers (clamped to the grid).
    fn span(&self, lo: Vec3, hi: Vec3) -> (usize, usize, usize, usize) {
        let cell =
            |v: f32, o: f32, n: usize| (((v - o) / CELL).floor().max(0.0) as usize).min(n - 1);
        (
            cell(lo.x, self.origin[0], self.size[0]),
            cell(lo.z, self.origin[1], self.size[1]),
            cell(hi.x, self.origin[0], self.size[0]),
            cell(hi.z, self.origin[1], self.size[1]),
        )
    }
}

impl Quads {
    pub fn load(path: &Path) -> Option<Quads> {
        Quads::parse(&std::fs::read(path).ok()?)
    }

    pub fn parse(b: &[u8]) -> Option<Quads> {
        if b.get(0..4)? != b"ONIQ" {
            return None;
        }
        let mut at = 4;
        let mut u = || -> Option<u32> {
            let v = u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?);
            at += 4;
            Some(v)
        };
        let (np, npl, nt, nq) = (u()? as usize, u()? as usize, u()? as usize, u()? as usize);
        let f = |o: usize| -> Option<f32> {
            Some(f32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
        };
        let points = (0..np)
            .map(|i| {
                Some(Vec3::new(
                    f(at + i * 12)?,
                    f(at + i * 12 + 4)?,
                    f(at + i * 12 + 8)?,
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        at += np * 12;
        let planes = (0..npl)
            .map(|i| {
                Some([
                    f(at + i * 16)?,
                    f(at + i * 16 + 4)?,
                    f(at + i * 16 + 8)?,
                    f(at + i * 16 + 12)?,
                ])
            })
            .collect::<Option<Vec<_>>>()?;
        at += npl * 16;
        let mut textures = Vec::with_capacity(nt);
        for _ in 0..nt {
            let n = *b.get(at)? as usize;
            textures.push(String::from_utf8_lossy(b.get(at + 1..at + 1 + n)?).into_owned());
            at += 1 + n;
        }
        let mut quads = Vec::with_capacity(nq);
        for _ in 0..nq {
            let w =
                |k: usize| u32::from_le_bytes(b[at + k * 4..at + k * 4 + 4].try_into().unwrap());
            if at + 76 > b.len() {
                return None;
            }
            quads.push(Quad {
                points: [w(0), w(1), w(2), w(3)],
                flags: w(4),
                plane: w(5),
                shades: [w(6), w(7), w(8), w(9)],
                texture: w(10) as u16,
                object_tag: w(11),
                min: Vec3::new(f(at + 48)?, f(at + 52)?, f(at + 56)?),
                max: Vec3::new(f(at + 60)?, f(at + 64)?, f(at + 68)?),
                env_ref: Some(w(18)).filter(|&r| r != u32::MAX),
            });
            at += 76;
        }
        let grid = Grid::build(&quads);
        Some(Quads {
            points,
            planes,
            textures,
            quads,
            grid,
        })
    }

    /// Rebuilds the lookup grid (after adding quads by hand).
    #[cfg(test)]
    pub fn rebuild_grid(&mut self) {
        self.grid = Grid::build(&self.quads);
    }

    /// The quads whose boxes might meet the box `lo`–`hi`, each once — in
    /// quad order if `ordered` (only callers whose answer depends on the
    /// order ask: the rest pick by an explicit key).
    fn candidates(&self, lo: Vec3, hi: Vec3, ordered: bool) -> Vec<u32> {
        if self.grid.cells.is_empty() {
            return (0..self.quads.len() as u32)
                .filter(|&k| self.quads[k as usize].flags & flag::PATHFINDING == 0)
                .collect();
        }
        let (x0, z0, x1, z1) = self.grid.span(lo, hi);
        let mut out: Vec<u32> = Vec::new();
        // A quad spans every cell it overlaps: a stamp per quad keeps the
        // first sighting (sorting the repeats away was most of a tick).
        SEEN.with_borrow_mut(|(stamps, now)| {
            fresh_stamps(stamps, now, self.quads.len());
            for z in z0..=z1 {
                for x in x0..=x1 {
                    for &k in &self.grid.cells[z * self.grid.size[0] + x] {
                        let s = &mut stamps[k as usize];
                        if *s != *now {
                            *s = *now;
                            out.push(k);
                        }
                    }
                }
            }
        });
        if ordered {
            out.sort_unstable();
        }
        out
    }

    /// A plane by its index (negated if its top bit is set): normal, d.
    pub fn plane(&self, index: u32) -> (Vec3, f32) {
        let [a, b, c, d] = self.planes[(index & 0x7FFF_FFFF) as usize];
        if index & 0x8000_0000 != 0 {
            (Vec3::new(-a, -b, -c), -d)
        } else {
            (Vec3::new(a, b, c), d)
        }
    }

    /// A quad's corner.
    pub fn corner(&self, q: &Quad, k: usize) -> Vec3 {
        self.points[q.points[k] as usize]
    }

    /// The quads a sphere touches swept along `vector` (`AKrCollision_Sphere`
    /// with `AKrGQ_SphereVector`), skipping those with any of `skip`, nearest
    /// first by the touch point's distance from the centre in 1/256ths.
    /// (The original's ties fall in its octree's order; here by quad index.)
    pub fn sphere(&self, center: Vec3, radius: f32, vector: Vec3, skip: u32) -> Vec<Hit> {
        let mut hits = Vec::new();
        let end = center + vector;
        let pad = Vec3::splat(radius + 0.01);
        for k in self.candidates(center.min(end) - pad, center.max(end) + pad, true) {
            let q = &self.quads[k as usize];
            if q.flags & skip != 0 {
                continue;
            }
            if let Some(point) = self.sphere_vector(q, center, radius, vector) {
                if hits.len() >= MAX_COLLISIONS {
                    break;
                }
                hits.push(Hit {
                    quad: k,
                    point,
                    distance: point.distance(center),
                });
            }
        }
        hits.sort_by_key(|h| (round_256(h.distance), h.quad));
        hits
    }

    /// The first quad a ray from `start` along `vector` hits
    /// (`AKrCollision_Point`), skipping those with any of `skip`: nearest by
    /// the hit's x + y + z distance from the start, in 1/256ths.
    pub fn ray(&self, start: Vec3, vector: Vec3, skip: u32) -> Option<Hit> {
        self.ray_walk(start, vector, skip, false)
    }

    /// [`ray`](Self::ray), or (`any`) the first hit found. The quads are
    /// gathered cell by cell along the ray, near to far — not from every
    /// cell under its box, which for a long slanting ray is most of the
    /// level — and the walk stops once no cell left can hold a nearer hit.
    fn ray_walk(&self, start: Vec3, vector: Vec3, skip: u32, any: bool) -> Option<Hit> {
        let ray = Ray::new(start, vector, skip, any);
        if self.grid.cells.is_empty() {
            let mut hits = self
                .candidates(ray.lo, ray.hi, false)
                .into_iter()
                .filter_map(|k| ray.test(self, k));
            return if any {
                hits.next()
            } else {
                hits.min_by_key(hit_key)
            };
        }
        self.grid_walk(&ray)
    }

    /// [`ray_walk`](Self::ray_walk) on the grid. Sampled every half cell, a
    /// step crosses at most one cell edge each way; each sample takes the
    /// cells within half a unit of it, so a hit on an edge or a corner
    /// crossed is never missed.
    fn grid_walk(&self, ray: &Ray) -> Option<Hit> {
        let vector = ray.vector;
        let flat = Vec3::new(vector.x, 0.0, vector.z).length();
        let steps = (flat / (CELL * 0.5)).ceil().max(1.0) as usize;
        let manhattan = vector.x.abs() + vector.y.abs() + vector.z.abs();
        let mut seen_cells: Vec<usize> = Vec::new();
        let mut prev: Option<(usize, usize)> = None;
        let mut best: Option<Hit> = None;
        SEEN.with_borrow_mut(|(stamps, now)| {
            fresh_stamps(stamps, now, self.quads.len());
            for i in 0..=steps {
                // Whatever is still to come lies at least this far along.
                let t_before = i.saturating_sub(1) as f32 / steps as f32;
                if let Some(b) = &best {
                    if round_256(t_before * manhattan) > hit_key(b).0 {
                        break;
                    }
                }
                let p = ray.start + vector * (i as f32 / steps as f32);
                for c in self.grid.cells_near(p, &mut prev) {
                    // (A straight line never comes back to a cell it has
                    // left: only the last few can be met again.)
                    let recent = seen_cells.len().saturating_sub(12);
                    if seen_cells[recent..].contains(&c) {
                        continue;
                    }
                    seen_cells.push(c);
                    for &k in &self.grid.cells[c] {
                        let s = &mut stamps[k as usize];
                        if *s == *now {
                            continue;
                        }
                        *s = *now;
                        if let Some(h) = ray.test(self, k) {
                            if ray.any {
                                best = Some(h);
                                return;
                            }
                            if best.as_ref().is_none_or(|b| hit_key(&h) < hit_key(b)) {
                                best = Some(h);
                            }
                        }
                    }
                }
            }
        });
        best
    }

    /// Every quad a ray from `start` along `vector` crosses
    /// (`AKrCollision_Point` asked for all of them), skipping those with any
    /// of `skip`, nearest first by the x + y + z distance in 1/256ths; at most
    /// [`MAX_COLLISIONS`].
    pub fn ray_all(&self, start: Vec3, vector: Vec3, skip: u32) -> Vec<Hit> {
        let end = start + vector;
        let (lo, hi) = (
            start.min(end) - Vec3::splat(0.25),
            start.max(end) + Vec3::splat(0.25),
        );
        let mut hits: Vec<Hit> = self
            .candidates(lo, hi, false)
            .into_iter()
            .map(|k| (k, &self.quads[k as usize]))
            .filter(|(_, q)| q.flags & skip == 0 && q.min.cmple(hi).all() && q.max.cmpge(lo).all())
            .filter_map(|(k, q)| {
                let point = self.quad_line(q, start, end)?;
                let d = point - start;
                Some(Hit {
                    quad: k,
                    point,
                    distance: d.x.abs() + d.y.abs() + d.z.abs(),
                })
            })
            .collect();
        hits.sort_by_key(|h| (round_256(h.distance), h.quad));
        hits.truncate(MAX_COLLISIONS);
        hits
    }

    /// Whether nothing but what `skip` passes lies between `from` and `to`
    /// (`AKrCollision_Point` asked for none: any hit at all).
    pub fn clear(&self, from: Vec3, to: Vec3, skip: u32) -> bool {
        self.ray_walk(from, to - from, skip, true).is_none()
    }

    /// An AI's line of sight from `from` to `to` (`LOS_SEE_AI`).
    pub fn sees(&self, from: Vec3, to: Vec3) -> bool {
        self.clear(from, to, flag::LOS_SEE_AI)
    }

    /// An AI's line of fire from `from` to `to` (`LOS_SHOOT_AI`).
    pub fn shoots(&self, from: Vec3, to: Vec3) -> bool {
        self.clear(from, to, flag::LOS_SHOOT_AI)
    }

    /// How many surfaces muffle a sound at `source` for a listener at
    /// `listener` (`OSiIsOccluded`): every quad sound doesn't pass along the
    /// line, but one within 0.1 of the source first, and the near side of
    /// furniture the sound is inside — met back-facing, or within 2 of the
    /// source (8 after a back-facing one) — and the rest of that piece of
    /// furniture; a hit just before (within 3) a back-facing one is taken
    /// back.
    pub fn occlusions(&self, source: Vec3, listener: Vec3) -> usize {
        let line = listener - source;
        let mut n = 0usize;
        let mut inside: Option<u32> = None;
        let mut possibly_inside = true;
        let (mut last_is_source, mut last_reversed, mut last_was_hit) = (true, false, false);
        let (mut last_point, mut last_hit) = (source, source);
        for h in self.ray_all(source, line, flag::SOUND_OCCLUDE_SKIP) {
            let q = &self.quads[h.quad as usize];
            if n == 0 && source.distance_squared(h.point) < 0.1 * 0.1 {
                continue;
            }
            if q.flags & flag::FURNITURE == 0 || !possibly_inside {
                n += 1;
                possibly_inside = false;
                continue;
            }
            if let Some(tag) = inside {
                if q.object_tag != tag {
                    n += 1;
                }
                continue;
            }
            let tolerance = if last_is_source {
                Some(2.0)
            } else if last_reversed {
                Some(8.0)
            } else {
                None
            };
            let close = tolerance.is_some_and(|t| last_point.distance_squared(h.point) < t * t);
            let reversed =
                q.flags & flag::DRAW_BOTH_SIDES == 0 && line.dot(self.plane(q.plane).0) > 0.0;
            if last_was_hit && reversed && h.point.distance_squared(last_hit) < 3.0 * 3.0 {
                n = n.saturating_sub(1);
            }
            last_reversed = reversed;
            last_is_source = false;
            last_was_hit = false;
            last_point = h.point;
            if reversed || close {
                if q.object_tag != u32::MAX {
                    inside = Some(q.object_tag);
                }
                continue;
            }
            n += 1;
            last_was_hit = true;
            last_hit = h.point;
        }
        n
    }

    /// `AKrGQ_SphereVector`: whether a sphere at `center` swept along
    /// `vector` touches quad `q`, and where.
    pub fn sphere_vector(&self, q: &Quad, center: Vec3, radius: f32, vector: Vec3) -> Option<Vec3> {
        let end = center + vector;
        // (The raw plane, its sign bit ignored.)
        let [a, b, c, d] = self.planes[(q.plane & 0x7FFF_FFFF) as usize];
        let n = Vec3::new(a, b, c);
        let (start_d, end_d) = (n.dot(center) + d, n.dot(end) + d);
        if (start_d > radius && end_d > radius) || (start_d < -radius && end_d < -radius) {
            return None;
        }
        let (lo, hi) = (
            q.min - Vec3::splat(radius + 0.001),
            q.max + Vec3::splat(radius + 0.001),
        );
        for i in 0..3 {
            if (center[i] < lo[i] && end[i] < lo[i]) || (center[i] > hi[i] && end[i] > hi[i]) {
                return None;
            }
        }
        if start_d.abs() <= radius {
            let p = center - n * start_d;
            if self.point_in_quad(q, p) {
                return Some(p);
            }
        }
        if end_d.abs() <= radius {
            let p = end - n * end_d;
            if self.point_in_quad(q, p) {
                return Some(p);
            }
        }
        let r2 = radius * radius;
        let len2 = vector.length_squared();
        let v_dot_c = vector.dot(center);
        for i in 0..4 {
            let c = self.corner(q, i);
            if c.distance_squared(center) <= r2 || c.distance_squared(end) <= r2 {
                return Some(c);
            }
            let t = -(v_dot_c - vector.dot(c)) / len2;
            if (0.0..=1.0).contains(&t) && (center + vector * t).distance_squared(c) <= r2 {
                return Some(c);
            }
        }
        for i in 0..4 {
            let c = self.corner(q, i);
            let cd = self.corner(q, (i + 1) % 4) - c;
            let inv = 1.0 / cd.length_squared();
            let cd_dot_c = cd.dot(c);
            for at in [center, end] {
                let t = -(cd_dot_c - cd.dot(at)) * inv;
                if (0.0..=1.0).contains(&t) {
                    let p = c + cd * t;
                    if p.distance_squared(at) <= r2 {
                        return Some(p);
                    }
                }
            }
            // The closest approach of the edge and the sweep's axis (with
            // the same parameter on both, as the original has it).
            let t = -(v_dot_c - center.dot(cd) - vector.dot(c) + cd.dot(c))
                / (len2 - 2.0 * vector.dot(cd) + cd.length_squared());
            if (0.0..=1.0).contains(&t) {
                let p = c + cd * t;
                if (center + vector * t).distance_squared(p) <= r2 {
                    return Some(p);
                }
            }
        }
        self.quad_line(q, center, end)
    }

    /// `CLrQuad_Line`: where segment `start → end` meets quad `q`.
    pub fn quad_line(&self, q: &Quad, start: Vec3, end: Vec3) -> Option<Vec3> {
        let (n, d) = self.plane(q.plane);
        let (ds, de) = (n.dot(start) + d, n.dot(end) + d);
        let m = end - start;
        if ds.abs() < EPSILON && de.abs() < EPSILON {
            // Along the plane: the end inside, or crossing an edge.
            if self.point_in_quad(q, end) {
                return Some(end);
            }
            let (u, v) = axes(projection(q.flags));
            let c = |k: usize| self.corner(q, k);
            let (ut, vt, umt, vmt) = (start[u], start[v], m[u], m[v]);
            for k in 0..4 {
                let (a, b) = (c(k), c((k + 1) % 4));
                let (ui, vi, um, vm) = (a[u], a[v], b[u] - a[u], b[v] - a[v]);
                let tt = (vt * um - vi * um - ut * vm + ui * vm) / (umt * vm - vmt * um);
                if (0.0..=1.0).contains(&tt) {
                    let tn = if um.abs() < EPSILON {
                        (vt + tt * vmt - vi) / vm
                    } else {
                        (ut + tt * umt - ui) / um
                    };
                    if (0.0..=1.0).contains(&tn) {
                        // (The original places the hit by the edge's
                        // parameter along the segment.)
                        return Some(start + m * tn);
                    }
                }
            }
            return None;
        }
        let denom = n.dot(m);
        if denom.abs() < EPSILON {
            return None;
        }
        let num = -ds;
        if num.abs() - denom.abs() > EPSILON
            || (denom < -EPSILON && num > EPSILON)
            || (denom > EPSILON && num < -EPSILON)
        {
            return None;
        }
        let p = start + m * (num / denom);
        self.point_in_quad(q, p).then_some(p)
    }

    /// `CLrQuad_PointInQuad` in the quad's projection.
    pub fn point_in_quad(&self, q: &Quad, p: Vec3) -> bool {
        let (u, v) = axes(projection(q.flags));
        let w = 3 - u - v;
        let c: [Vec3; 4] = std::array::from_fn(|k| self.corner(q, k));
        if c.iter().all(|c| p[w] - c[w] < -SLOPPY) || c.iter().all(|c| c[w] - p[w] < -SLOPPY) {
            return false;
        }
        let tr: [f32; 4] = std::array::from_fn(|k| {
            let (a, b) = (c[k], c[(k + 1) % 4]);
            (a[u] - p[u]) * (b[v] - p[v]) - (a[v] - p[v]) * (b[u] - p[u])
        });
        tr.iter().all(|t| -t < EPSILON) || tr.iter().all(|t| *t < EPSILON)
    }
}

/// The quad's projection: 1 XY, 2 XZ, 3 YZ (every shipped quad has one).
fn projection(flags: u32) -> u32 {
    (flags >> 25) & 3
}

fn axes(projection: u32) -> (usize, usize) {
    match projection {
        1 => (0, 1),
        2 => (0, 2),
        _ => (1, 2),
    }
}

/// `MUrUnsignedSmallFloat_ShiftLeft_To_Uns_Round(d, 8)`.
/// A ray walked through the quads: from `start` along `vector`, skipping
/// quads with any of `skip`; `any`: the first hit found will do. `lo`–`hi`
/// is its box, a quick reject wide enough never to change the answer.
struct Ray {
    start: Vec3,
    vector: Vec3,
    end: Vec3,
    lo: Vec3,
    hi: Vec3,
    skip: u32,
    any: bool,
}

impl Ray {
    fn new(start: Vec3, vector: Vec3, skip: u32, any: bool) -> Ray {
        let end = start + vector;
        Ray {
            start,
            vector,
            end,
            lo: start.min(end) - Vec3::splat(0.25),
            hi: start.max(end) + Vec3::splat(0.25),
            skip,
            any,
        }
    }

    /// Where it hits quad `k`, if it does.
    fn test(&self, quads: &Quads, k: u32) -> Option<Hit> {
        let q = &quads.quads[k as usize];
        if q.flags & self.skip != 0 || !(q.min.cmple(self.hi).all() && q.max.cmpge(self.lo).all()) {
            return None;
        }
        let point = quads.quad_line(q, self.start, self.end)?;
        let d = point - self.start;
        Some(Hit {
            quad: k,
            point,
            distance: d.x.abs() + d.y.abs() + d.z.abs(),
        })
    }
}

/// How hits are ranked: nearest (in 1/256ths), then by quad.
fn hit_key(h: &Hit) -> (u32, u32) {
    (round_256(h.distance), h.quad)
}

/// A new query's stamp in the per-quad stamps (for `n` quads): every quad
/// unseen by it.
fn fresh_stamps(stamps: &mut Vec<u32>, now: &mut u32, n: usize) {
    if stamps.len() < n {
        stamps.resize(n, 0);
    }
    *now = now.wrapping_add(1);
    if *now == 0 {
        stamps.fill(0);
        *now = 1;
    }
}

fn round_256(d: f32) -> u32 {
    (d * 256.0).round_ties_even() as u32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A box room's quads: `walls` as (corners, flags), each with its plane.
    pub(crate) fn room(walls: &[([Vec3; 4], u32)]) -> Quads {
        let mut q = Quads::default();
        for (corners, flags) in walls {
            let base = q.points.len() as u32;
            q.points.extend_from_slice(corners);
            let n = (corners[1] - corners[0])
                .cross(corners[2] - corners[0])
                .normalize();
            q.planes.push([n.x, n.y, n.z, -n.dot(corners[0])]);
            let (mut min, mut max) = (corners[0], corners[0]);
            for c in corners {
                min = min.min(*c);
                max = max.max(*c);
            }
            let proj = if n.z.abs() >= n.x.abs() && n.z.abs() >= n.y.abs() {
                1
            } else if n.y.abs() >= n.x.abs() {
                2
            } else {
                3
            };
            let kind = if n.y.abs() > 0.5 {
                flag::FLOOR_CEILING
            } else {
                flag::WALL
            };
            q.quads.push(Quad {
                points: [base, base + 1, base + 2, base + 3],
                flags: flags | kind | (proj << 25),
                plane: q.planes.len() as u32 - 1,
                shades: [0xFFFF_FFFF; 4],
                texture: 0,
                object_tag: u32::MAX,
                min,
                max,
                env_ref: None,
            });
        }
        q.rebuild_grid();
        q
    }

    /// The walk along a ray finds what gathering every cell under its box
    /// finds: the same nearest hit (ties by quad), and a hit at all.
    #[test]
    fn walking_a_ray_finds_what_its_box_finds() {
        let mut seed = 12345u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        // Rectangles of every slant scattered over 600 × 600.
        let mut walls = Vec::new();
        for _ in 0..400 {
            let c = Vec3::new(rnd() * 600.0, rnd() * 100.0, rnd() * 600.0);
            let u =
                Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5).normalize() * (5.0 + rnd() * 60.0);
            let w = u
                .cross(Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5))
                .normalize()
                * (5.0 + rnd() * 40.0);
            walls.push(([c - u - w, c + u - w, c + u + w, c - u + w], 0));
        }
        let q = room(&walls);
        let reference = |start: Vec3, vector: Vec3| {
            let end = start + vector;
            let (lo, hi) = (
                start.min(end) - Vec3::splat(0.25),
                start.max(end) + Vec3::splat(0.25),
            );
            q.candidates(lo, hi, false)
                .into_iter()
                .filter(|&k| {
                    let w = &q.quads[k as usize];
                    w.min.cmple(hi).all() && w.max.cmpge(lo).all()
                })
                .filter_map(|k| {
                    let point = q.quad_line(&q.quads[k as usize], start, end)?;
                    let d = point - start;
                    Some((round_256(d.x.abs() + d.y.abs() + d.z.abs()), k))
                })
                .min()
        };
        for i in 0..3000 {
            let start = Vec3::new(rnd() * 600.0, rnd() * 100.0, rnd() * 600.0);
            let reach = if i % 3 == 0 { 800.0 } else { 120.0 };
            let vector = Vec3::new(rnd() - 0.5, (rnd() - 0.5) * 0.4, rnd() - 0.5) * reach;
            let want = reference(start, vector);
            let got = q
                .ray(start, vector, 0)
                .map(|h| (round_256(h.distance), h.quad));
            assert_eq!(got, want, "ray {i} from {start} along {vector}");
            assert_eq!(
                q.clear(start, start + vector, 0),
                want.is_none(),
                "clear {i}"
            );
        }
    }

    /// A 20×20 wall in the plane z = 0, facing +z.
    pub(crate) fn wall() -> [Vec3; 4] {
        [
            Vec3::new(-10.0, -10.0, 0.0),
            Vec3::new(10.0, -10.0, 0.0),
            Vec3::new(10.0, 10.0, 0.0),
            Vec3::new(-10.0, 10.0, 0.0),
        ]
    }

    #[test]
    fn a_ray_hits_the_wall_and_skips_flagged_quads() {
        let q = room(&[(wall(), 0)]);
        let h = q
            .ray(
                Vec3::new(1.0, 2.0, 5.0),
                Vec3::new(0.0, 0.0, -10.0),
                flag::OBJ_COL_SKIP,
            )
            .unwrap();
        assert_eq!(h.quad, 0);
        assert!(h.point.distance(Vec3::new(1.0, 2.0, 0.0)) < 1e-4);
        assert!(
            q.ray(Vec3::new(11.0, 2.0, 5.0), Vec3::new(0.0, 0.0, -10.0), 0)
                .is_none(),
            "beside it"
        );
        let q = room(&[(wall(), flag::NO_COLLISION)]);
        assert!(q
            .ray(
                Vec3::new(1.0, 2.0, 5.0),
                Vec3::new(0.0, 0.0, -10.0),
                flag::OBJ_COL_SKIP
            )
            .is_none());
    }

    #[test]
    fn lines_of_sight_pass_what_their_mask_skips() {
        let q = room(&[(wall(), flag::TRANSPARENT)]);
        let (a, b) = (Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 0.0, -5.0));
        assert!(q.sees(a, b), "an AI sees through glass");
        assert!(!q.shoots(a, b), "but can't shoot through unbreakable glass");
        let q = room(&[(wall(), flag::TRANSPARENT | flag::BREAKABLE)]);
        assert!(q.shoots(a, b), "breakable glass doesn't stop its shots");
        let q = room(&[(wall(), flag::JELLO)]);
        assert!(
            !q.sees(a, b) && q.clear(a, b, flag::LOS_SEE_PLAYER),
            "jello hides from AIs, not from the player"
        );
    }

    #[test]
    fn sound_counts_walls_but_not_the_furniture_it_is_inside() {
        let at = |z: f32| wall().map(|p| p + Vec3::new(0.0, 0.0, z));
        // (Facing +z: the way back toward the sound.)
        let two = room(&[(at(0.0), 0), (at(-5.0), 0)]);
        assert_eq!(
            two.occlusions(Vec3::new(0.0, 0.0, 10.0), Vec3::new(0.0, 0.0, -10.0)),
            2
        );
        // A sound on a surface isn't muffled by it.
        assert_eq!(
            two.occlusions(Vec3::new(0.0, 0.0, 0.05), Vec3::new(0.0, 0.0, -10.0)),
            1
        );
        // Inside a crate (its far side faces away, -z; same object): only
        // the wall beyond counts. A second crate further on does count.
        let back = [
            Vec3::new(-10.0, -10.0, -1.0),
            Vec3::new(-10.0, 10.0, -1.0),
            Vec3::new(10.0, 10.0, -1.0),
            Vec3::new(10.0, -10.0, -1.0),
        ];
        let mut q = room(&[(back, flag::FURNITURE), (at(-10.0), 0)]);
        q.quads[0].object_tag = 7;
        assert_eq!(q.occlusions(Vec3::ZERO, Vec3::new(0.0, 0.0, -20.0)), 1);
        let mut q = room(&[
            (back, flag::FURNITURE),
            (at(-4.0), flag::FURNITURE),
            (at(-10.0), 0),
        ]);
        q.quads[0].object_tag = 7;
        q.quads[1].object_tag = 8;
        assert_eq!(
            q.occlusions(Vec3::ZERO, Vec3::new(0.0, 0.0, -20.0)),
            2,
            "another crate's face counts"
        );
    }

    #[test]
    fn a_sphere_finds_nearby_quads_nearest_first() {
        let far = wall().map(|p| p + Vec3::new(0.0, 0.0, -3.0));
        let side = [
            Vec3::new(10.0, -10.0, 0.0),
            Vec3::new(10.0, -10.0, 20.0),
            Vec3::new(10.0, 10.0, 20.0),
            Vec3::new(10.0, 10.0, 0.0),
        ];
        let q = room(&[(far, 0), (side, 0), (wall(), 0)]);
        let hits = q.sphere(Vec3::new(9.0, 0.0, 0.0), 1.5, Vec3::new(0.0, 0.0, -10.0), 0);
        let order: Vec<u32> = hits.iter().map(|h| h.quad).collect();
        assert_eq!(
            order,
            vec![2, 1, 0],
            "the wall touched at once, the side 1 away, the far one 3 down"
        );
    }
}
