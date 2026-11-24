
struct Uniforms { view_proj: mat4x4<f32>, fog_color: vec4<f32>, fog: vec4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;
// The fog (linear in screen depth: −1 near, 1 far; `gl_fog_*`).
fn fogged(rgb: vec3<f32>, depth: f32) -> vec3<f32> {
    let z = depth * 2.0 - 1.0;
    let span = u.fog.y - u.fog.x;
    var f = 1.0;
    if (span > 0.0) {
        f = clamp((u.fog.y - z) / span, 0.0, 1.0);
    } else if (z >= u.fog.y) {
        f = 0.0;
    }
    return mix(u.fog_color.rgb, rgb, f);
}

