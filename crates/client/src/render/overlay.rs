//! Overlays: terrain-conforming rings (selection, order markers) and
//! camera-facing strips (projectiles, health bars).

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use hills_sim::Terrain;

use super::{DynamicBuffer, PipelineDesc, create_pipeline, shader};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct OverlayVertex {
    pub pos: [f32; 3],
    /// Linear RGBA, not premultiplied.
    pub color: [f32; 4],
}

/// Overlays float this far above the terrain so they don't z-fight it.
const LIFT: f32 = 0.08;
const RING_SEGMENTS: usize = 24;

/// Appends a flat ring (as triangles) that follows the terrain surface.
pub fn ring(
    out: &mut Vec<OverlayVertex>,
    terrain: &Terrain,
    center: Vec2,
    radius: f32,
    width: f32,
    color: [f32; 4],
) {
    let point = |r: f32, i: usize| {
        let a = i as f32 / RING_SEGMENTS as f32 * std::f32::consts::TAU;
        let p = center + Vec2::from_angle(a) * r;
        OverlayVertex {
            pos: (terrain.surface_point(p) + Vec3::Y * LIFT).to_array(),
            color,
        }
    };
    let (r0, r1) = ((radius - width * 0.5).max(0.0), radius + width * 0.5);
    for i in 0..RING_SEGMENTS {
        let (a, b, c, d) = (
            point(r0, i),
            point(r1, i),
            point(r0, i + 1),
            point(r1, i + 1),
        );
        out.extend_from_slice(&[a, b, c, c, b, d]);
    }
}

/// Appends a flat strip from `a` to `b`, `width` wide, turned about its
/// own axis to face `eye`.
pub fn strip(
    out: &mut Vec<OverlayVertex>,
    a: Vec3,
    b: Vec3,
    width: f32,
    eye: Vec3,
    color: [f32; 4],
) {
    let side = (b - a).cross(eye - (a + b) * 0.5).normalize_or_zero() * (width * 0.5);
    if side == Vec3::ZERO {
        return;
    }
    let v = |p: Vec3| OverlayVertex {
        pos: p.to_array(),
        color,
    };
    let (a0, a1, b0, b1) = (v(a - side), v(a + side), v(b - side), v(b + side));
    out.extend_from_slice(&[a0, a1, b0, b0, a1, b1]);
}

/// Longest piece of a [`path`] line before it is split to follow the ground.
const PATH_STEP: f32 = 2.0;

/// Appends a line through `points` (ground-plane positions) that follows
/// the terrain, as camera-facing strips.
pub fn path(
    out: &mut Vec<OverlayVertex>,
    terrain: &Terrain,
    points: &[Vec2],
    width: f32,
    eye: Vec3,
    color: [f32; 4],
) {
    let lift = |p: Vec2| terrain.surface_point(p) + Vec3::Y * (LIFT * 2.0);
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let pieces = (a.distance(b) / PATH_STEP).ceil().max(1.0) as usize;
        for i in 0..pieces {
            let t = |k: usize| a.lerp(b, k as f32 / pieces as f32);
            strip(out, lift(t(i)), lift(t(i + 1)), width, eye, color);
        }
    }
}

pub struct OverlayRenderer {
    pipeline: wgpu::RenderPipeline,
    vertices: DynamicBuffer,
}

impl OverlayRenderer {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let module = shader!(device, "overlay.wgsl");
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<OverlayVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4],
        })];
        let pipeline = create_pipeline(
            device,
            PipelineDesc {
                label: "overlay",
                layout,
                module: &module,
                buffers: &buffers,
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                depth_write: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                polygon_mode: wgpu::PolygonMode::Fill,
            },
        );
        Self {
            pipeline,
            vertices: DynamicBuffer::new(device, "overlay vertices", wgpu::BufferUsages::VERTEX),
        }
    }

    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[OverlayVertex],
    ) {
        self.vertices.write(device, queue, vertices);
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if self.vertices.len() == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertices.slice());
        pass.draw(0..self.vertices.len(), 0..1);
    }
}
