
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Push { right: vec3<f32>, up: vec3<f32> };
var<push_constant> pc: Push;

struct VSOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) center: vec3<f32>,
    @location(1) size: f32,
    @location(2) corner: vec2<f32>,
    @location(3) uv: vec2<f32>,
) -> VSOut {
    let world = center + (pc.right * corner.x + pc.up * corner.y) * size;
    var out: VSOut;
    out.clip = u.view_proj * vec4<f32>(world, 1.0);
    out.uv = uv;
    return out;
}

@fragment
fn fs_main(in: VSOut) -> @location(0) vec4<f32> {
    // Additive sprite: the glow texture is added (SrcAlpha, One). The dark
    // surround of these textures contributes ~0, leaving a clean glow.
    let c = textureSample(tex, samp, in.uv);
    return vec4<f32>(fogged(c.rgb, in.clip.z), c.a);
}
