// Prepended with globals.wgsl and lit.wgsl.

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // Water depth over the deep-water threshold: below 1 a unit can wade.
    @location(1) depth: f32,
};

@vertex
fn vs_main(@location(0) pos: vec3<f32>, @location(1) depth: f32) -> VsOut {
    var out: VsOut;
    out.clip = g.view_proj * vec4<f32>(pos, 1.0);
    out.world = pos;
    out.depth = depth;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if in.depth <= 0.0 {
        discard;
    }
    // Shallow water is pale and see-through; deep water is dark and nearly
    // opaque. The step sits at the wading limit so fords stand out.
    let deep = smoothstep(0.8, 1.15, in.depth);
    let shallow_color = vec3<f32>(0.30, 0.58, 0.62);
    let deep_color = vec3<f32>(0.04, 0.15, 0.30);
    var color = mix(shallow_color, deep_color, deep);
    var alpha = mix(0.42, 0.9, deep);
    // A pale edge where the water meets the shore.
    let foam = 1.0 - smoothstep(0.0, 0.14, in.depth);
    color = mix(color, vec3<f32>(0.75, 0.85, 0.85), foam * 0.6);
    alpha = alpha * smoothstep(0.0, 0.05, in.depth);
    return vec4<f32>(lit(color, vec3<f32>(0.0, 1.0, 0.0), in.world), alpha);
}
