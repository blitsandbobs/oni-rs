
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

// The model matrix; for the faded and magic draws, (alpha, time, kind, _).
struct Push { model: mat4x4<f32>, extra: vec4<f32> };
var<push_constant> pc: Push;

struct VSOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec3<f32>,
    @location(2) alpha: f32,
};

fn placed(pos: vec3<f32>, uv: vec2<f32>, color: vec3<f32>) -> VSOut {
    var out: VSOut;
    out.clip = u.view_proj * pc.model * vec4<f32>(pos, 1.0);
    out.uv = uv;
    out.color = color;
    out.alpha = 1.0;
    return out;
}

@vertex
fn vs_main(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec3<f32>,
) -> VSOut {
    // (Shaded flat: the draw's colour instead of its own.)
    if (pc.extra.w > 0.5) {
        return placed(pos, uv, pc.extra.rgb);
    }
    return placed(pos, uv, color);
}

// A body fading out (invisibility): blended at the draw's alpha.
@vertex
fn vs_faded(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec3<f32>,
) -> VSOut {
    var out = placed(pos, uv, color);
    out.alpha = pc.extra.x;
    return out;
}

@fragment
fn fs_faded(in: VSOut) -> @location(0) vec4<f32> {
    let c = lit(in);
    return vec4<f32>(fogged(c.rgb, in.clip.z), c.a * in.alpha);
}

// The magic effects' shimmer (`MSrShade_Vertices_GouraudActive`): each
// vertex's colour swings through a sine table, at its own speed (by its
// index in its part, the table's 64 speeds) and phase, at game time t.
fn vary(t: f32) -> f32 {
    let k = u32(floor(t * 256.0 + 0.5)) % 256u;
    return floor(255.0 * 0.5 * (1.0 + sin(f32(k) * 6.2831853 / 256.0)) + 0.5);
}
fn swing(most: f32, t: f32) -> f32 {
    return floor(most * vary(t) / 256.0);
}

@vertex
fn vs_magic(
    @builtin(vertex_index) i: u32,
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec3<f32>,
) -> VSOut {
    var out: VSOut;
    out.clip = u.view_proj * pc.model * vec4<f32>(pos, 1.0);
    out.uv = uv;
    out.alpha = pc.extra.x;
    let time = pc.extra.y;
    let speed = 0.01 + 0.005 * sin(f32(i % 64u));
    let phase = 0.15 * f32(i);
    var rgb: vec3<f32>;
    if (pc.extra.z > 1.5) {
        // Invisibility: red and green together, blue a little apart.
        let r = swing(24.0, 1.0 * speed * time + phase);
        var b = swing(64.0, 0.3 * speed * time + phase);
        if (b > 48.0) {
            b = r + (b - 48.0);
        } else {
            b = r;
        }
        rgb = vec3<f32>(r, r, b);
    } else if (pc.extra.z > 0.5) {
        // A super shield's, red.
        rgb = vec3<f32>(swing(255.0, 1.1 * speed * time + phase), swing(32.0, 1.0 * speed * time + phase), swing(80.0, 0.9 * speed * time + phase));
    } else {
        // A shield's, blue.
        rgb = vec3<f32>(swing(15.0, 0.9 * speed * time + phase), swing(127.0, 1.0 * speed * time + phase), swing(255.0, 1.1 * speed * time + phase));
    }
    out.color = rgb / 255.0;
    return out;
}

// The sRGB transfer, each way (the frame is sRGB; the original worked in
// display values).
fn to_display(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}
fn to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// What the original adds in display values — the texture times the
// shimmer times the alpha — brought into the frame's light (so one layer
// adds exactly what the original's did). Unfogged: an additive texture's
// fog is forced off.
@fragment
fn fs_magic(in: VSOut) -> @location(0) vec4<f32> {
    let texel = textureSample(tex, samp, in.uv);
    let added = to_display(texel.rgb) * in.color * texel.a * in.alpha;
    return vec4<f32>(to_linear(added), 1.0);
}

fn lit(in: VSOut) -> vec4<f32> {
    let texel = textureSample(tex, samp, in.uv);
    // Baked vertex lighting modulates the texture; small ambient floor.
    let shade = max(in.color, vec3<f32>(0.12));
    return vec4<f32>(texel.rgb * shade * 1.25, texel.a);
}

@fragment
fn fs_main(in: VSOut) -> @location(0) vec4<f32> {
    let c = lit(in);
    return vec4<f32>(fogged(c.rgb, in.clip.z), c.a);
}

// Unfogged (lens flares: drawn with the fog off).
@fragment
fn fs_nofog(in: VSOut) -> @location(0) vec4<f32> {
    return lit(in);
}

// A see-through wall: its opacity cut to the camera's jello amount
// (`CAgJelloAmt`, 20 of 255).
@fragment
fn fs_jello(in: VSOut) -> @location(0) vec4<f32> {
    let c = lit(in);
    return vec4<f32>(fogged(c.rgb, in.clip.z), c.a * (20.0 / 255.0));
}

// An object in the camera's way: drawn at 31 of 255 (`OBrDraw`).
@fragment
fn fs_jello_object(in: VSOut) -> @location(0) vec4<f32> {
    let c = lit(in);
    return vec4<f32>(fogged(c.rgb, in.clip.z), c.a * (31.0 / 255.0));
}
