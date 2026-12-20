struct Globals {
    view_proj: mat4x4<f32>,
    // World to the sun's clip space (orthographic), for the shadow map.
    light_view_proj: mat4x4<f32>,
    // xyz: unit vector toward the sun.
    light_dir: vec4<f32>,
    camera_pos: vec4<f32>,
    // x: contours on (0/1), y: max terrain height, z: contour interval (m),
    // w: major contour every N lines.
    params: vec4<f32>,
    // x: shadows on (0/1), y: one shadow-map texel in UV units,
    // z: world meters per shadow-map texel.
    shadow: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;

// Sunlight plus a sky-ish ambient (a little brighter for upward-facing
// surfaces). `sun` is how much of the sun reaches the point (0..1).
fn shade(albedo: vec3<f32>, n: vec3<f32>, sun: f32) -> vec3<f32> {
    let diffuse = max(dot(n, g.light_dir.xyz), 0.0) * sun;
    let ambient = 0.24 + 0.1 * n.y;
    return albedo * (ambient + 0.9 * diffuse);
}
