//! Placeholder units: instanced low-poly cones pointing along their facing.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use wgpu::util::DeviceExt;

use super::{DynamicBuffer, PipelineDesc, create_pipeline, shader};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

/// Per-unit model matrix and color (linear RGB).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct UnitInstance {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
}

impl UnitInstance {
    /// A unit standing at `ground` (a point on the terrain) with heading
    /// `facing` (see `hills_sim::Unit::facing`).
    pub fn new(ground: Vec3, facing: f32, color: [f32; 3]) -> Self {
        // The cone points along local +X; rotating by -facing about Y maps
        // +X to (cos facing, 0, sin facing).
        let model = Mat4::from_translation(ground) * Mat4::from_rotation_y(-facing);
        Self {
            model: model.to_cols_array_2d(),
            color: [color[0], color[1], color[2], 1.0],
        }
    }
}

/// Cone dimensions (meters).
const SEGMENTS: usize = 10;
const RADIUS: f32 = 0.5;
const BACK: f32 = -0.6;
const TIP: f32 = 1.0;
const AXIS_HEIGHT: f32 = 0.6;

/// A flat-shaded cone lying along +X, its axis `AXIS_HEIGHT` above the
/// ground.
fn cone() -> Vec<Vertex> {
    let axis = Vec3::new(0.0, AXIS_HEIGHT, 0.0);
    let ring = |i: usize| {
        let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        axis + Vec3::new(BACK, a.cos() * RADIUS, a.sin() * RADIUS)
    };
    let apex = axis + Vec3::X * TIP;
    let back = axis + Vec3::X * BACK;
    let mut out = Vec::with_capacity(SEGMENTS * 6);
    let mut tri = |a: Vec3, b: Vec3, c: Vec3, outward: Vec3| {
        let mut n = (b - a).cross(c - a).normalize();
        if n.dot(outward) < 0.0 {
            n = -n;
        }
        for p in [a, b, c] {
            out.push(Vertex {
                pos: p.to_array(),
                normal: n.to_array(),
            });
        }
    };
    for i in 0..SEGMENTS {
        let (b0, b1) = (ring(i), ring(i + 1));
        tri(apex, b0, b1, (b0 + b1) * 0.5 - back);
        tri(back, b1, b0, -Vec3::X);
    }
    out
}

pub struct UnitRenderer {
    pipeline: wgpu::RenderPipeline,
    mesh: wgpu::Buffer,
    vertex_count: u32,
    instances: DynamicBuffer,
}

impl UnitRenderer {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
    ) -> Self {
        let module = shader!(device, "unit.wgsl");
        let buffers = [
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            }),
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<UnitInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4
                ],
            }),
        ];
        let pipeline = create_pipeline(
            device,
            PipelineDesc {
                label: "units",
                layout,
                module: &module,
                buffers: &buffers,
                format,
                blend: None,
                depth_write: true,
                depth_compare: wgpu::CompareFunction::Less,
                polygon_mode: wgpu::PolygonMode::Fill,
            },
        );
        let vertices = cone();
        Self {
            pipeline,
            mesh: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("unit mesh"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            vertex_count: vertices.len() as u32,
            instances: DynamicBuffer::new(device, "unit instances", wgpu::BufferUsages::VERTEX),
        }
    }

    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, units: &[UnitInstance]) {
        self.instances.write(device, queue, units);
    }

    /// One instanced draw for all units.
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if self.instances.len() == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.mesh.slice(..));
        pass.set_vertex_buffer(1, self.instances.slice());
        pass.draw(0..self.vertex_count, 0..self.instances.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_points_along_facing() {
        for facing in [0.0f32, 1.0, -2.5] {
            let inst = UnitInstance::new(Vec3::new(5.0, 2.0, 7.0), facing, [1.0; 3]);
            let m = Mat4::from_cols_array_2d(&inst.model);
            let fwd = m.transform_vector3(Vec3::X);
            assert!((fwd - Vec3::new(facing.cos(), 0.0, facing.sin())).length() < 1e-5);
            assert_eq!(m.transform_point3(Vec3::ZERO), Vec3::new(5.0, 2.0, 7.0));
        }
    }

    #[test]
    fn cone_sits_above_the_ground() {
        let v = cone();
        assert_eq!(v.len(), SEGMENTS * 6);
        assert!(v.iter().all(|v| v.pos[1] > 0.0));
    }
}
