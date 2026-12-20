// Prepended with globals.wgsl and lit.wgsl.

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) world: vec3<f32>,
};

@vertex
fn vs_main(
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // rgb: vertex color. a: 1 where the instance's team color replaces it.
    @location(2) vcolor: vec4<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    // rgb: team color. a: brightness of the whole instance.
    @location(7) tint: vec4<f32>,
) -> VsOut {
    let model = mat4x4<f32>(m0, m1, m2, m3);
    let world = model * vec4<f32>(pos, 1.0);
    var out: VsOut;
    out.clip = g.view_proj * world;
    out.world = world.xyz;
    // Inverse transpose of a rotation times a per-axis scale: divide each
    // column by its squared length.
    out.normal = m0.xyz * (normal.x / dot(m0.xyz, m0.xyz))
        + m1.xyz * (normal.y / dot(m1.xyz, m1.xyz))
        + m2.xyz * (normal.z / dot(m2.xyz, m2.xyz));
    out.color = mix(vcolor.rgb, tint.rgb, vcolor.a) * tint.a;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(lit(in.color, normalize(in.normal), in.world), 1.0);
}
