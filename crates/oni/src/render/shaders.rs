//! The WGSL shaders (in `shaders/`). The world's share a head: the
//! uniforms and the fog (linear in screen depth: −1 near, 1 far; `gl_fog_*`).

/// Level geometry, characters and objects: lit, fogged, the jello, faded
/// bodies and magic effects.
pub(super) const LEVEL: &str = concat!(
    include_str!("shaders/world_head.wgsl"),
    include_str!("shaders/level.wgsl")
);

/// The overlay: the texture times the colour.
pub(super) const OVERLAY: &str = include_str!("shaders/overlay.wgsl");

/// Decals: the texture times the corners' light, its alpha times the
/// decal's opacity.
pub(super) const DECAL: &str = concat!(
    include_str!("shaders/world_head.wgsl"),
    include_str!("shaders/decal.wgsl")
);

/// Camera-facing billboards for additive particle sprites. The quad is
/// built from each vertex's `center`/`size`/`corner` using the camera's
/// world-space right/up basis (pushed per draw).
pub(super) const PARTICLE: &str = concat!(
    include_str!("shaders/world_head.wgsl"),
    include_str!("shaders/particle.wgsl")
);
