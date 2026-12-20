// Prepended with globals.wgsl. Depth-only passes into the shadow map.

@vertex
fn vs_terrain(@location(0) pos: vec3<f32>) -> @builtin(position) vec4<f32> {
    return g.light_view_proj * vec4<f32>(pos, 1.0);
}

@vertex
fn vs_mesh(
    @location(0) pos: vec3<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(m0, m1, m2, m3);
    return g.light_view_proj * model * vec4<f32>(pos, 1.0);
}
