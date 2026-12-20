// Prepended with globals.wgsl and lit.wgsl.

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec3<f32>, @location(1) normal: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(pos, 1.0);
    out.world = pos;
    out.normal = normal;
    return out;
}

// Coverage (0..1) of an anti-aliased line at every multiple of 1 in `v`,
// about `width_px` pixels wide.
fn grid_line(v: f32, width_px: f32) -> f32 {
    let w = max(fwidth(v), 1e-5);
    let d = abs(fract(v - 0.5) - 0.5) / w;
    return 1.0 - clamp(d - 0.5 * width_px + 0.5, 0.0, 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let t = clamp(in.world.y / max(g.params.y, 1e-3), 0.0, 1.0);

    // Elevation ramp: low meadow → upland grass → dry hilltop.
    let low = vec3<f32>(0.16, 0.30, 0.12);
    let mid = vec3<f32>(0.38, 0.46, 0.20);
    let high = vec3<f32>(0.60, 0.54, 0.37);
    var albedo = mix(low, mid, smoothstep(0.0, 0.5, t));
    albedo = mix(albedo, high, smoothstep(0.5, 1.0, t));
    // Steeper ground reads as bare earth.
    let steep = smoothstep(0.04, 0.2, 1.0 - n.y);
    albedo = mix(albedo, vec3<f32>(0.45, 0.38, 0.28), steep * 0.6);

    var color = lit(albedo, n, in.world);

    // Computed outside the branch: fwidth needs uniform control flow.
    let v = in.world.y / g.params.z;
    let minor = grid_line(v, 1.0);
    let major = grid_line(v / g.params.w, 1.8);
    if g.params.x > 0.5 {
        color = mix(color, color * 0.62, minor * 0.6);
        color = mix(color, color * 0.45, major * 0.8);
    }
    return vec4<f32>(color, 1.0);
}
