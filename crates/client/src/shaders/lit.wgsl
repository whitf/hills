// Prepended (after globals.wgsl) to the shaders that receive shadows.

@group(1) @binding(0) var shadow_map: texture_depth_2d;
@group(1) @binding(1) var shadow_sampler: sampler_comparison;

// How much of the sun reaches `world` (0 = in shadow), from a 3×3
// percentage-closer filter over the shadow map. `n` is the surface normal:
// the lookup is pushed out along it, more at grazing angles, which avoids
// self-shadowing stripes without a large depth bias.
fn sun_visibility(world: vec3<f32>, n: vec3<f32>) -> f32 {
    let ndl = clamp(dot(n, g.light_dir.xyz), 0.0, 1.0);
    let offset = g.shadow.z * (1.0 + 2.5 * (1.0 - ndl));
    let lp = g.light_view_proj * vec4<f32>(world + n * offset, 1.0);
    let uv = lp.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    var sum = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let o = vec2<f32>(f32(x), f32(y)) * g.shadow.y;
            sum = sum + textureSampleCompareLevel(shadow_map, shadow_sampler, uv + o, lp.z);
        }
    }
    let inside = all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0)) && lp.z <= 1.0;
    return select(1.0, sum / 9.0, inside && g.shadow.x > 0.5);
}

fn lit(albedo: vec3<f32>, n: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    return shade(albedo, n, sun_visibility(world, n));
}
