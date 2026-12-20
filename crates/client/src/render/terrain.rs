//! The heightmap mesh.

use bytemuck::{Pod, Zeroable};
use hills_sim::Terrain;
use wgpu::util::DeviceExt;

use super::{PipelineDesc, create_pipeline, shader};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
}

pub struct TerrainRenderer {
    pipeline: wgpu::RenderPipeline,
    wireframe: Option<wgpu::RenderPipeline>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
}

/// One vertex per grid sample, two triangles per cell (counter-clockwise
/// seen from above).
fn mesh(terrain: &Terrain) -> (Vec<Vertex>, Vec<u32>) {
    let side = terrain.side();
    let mut vertices = Vec::with_capacity(side * side);
    for z in 0..side {
        for x in 0..side {
            let p = terrain.sample_pos(x, z);
            vertices.push(Vertex {
                pos: terrain.surface_point(p).to_array(),
                normal: terrain.normal_at(p).to_array(),
            });
        }
    }
    let cells = side - 1;
    let mut indices = Vec::with_capacity(cells * cells * 6);
    for z in 0..cells {
        for x in 0..cells {
            let i = |x: usize, z: usize| (z * side + x) as u32;
            let (a, b, c, d) = (i(x, z), i(x + 1, z), i(x, z + 1), i(x + 1, z + 1));
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    (vertices, indices)
}

/// The terrain vertex buffer layout (also used by the shadow pass).
pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRIBUTES,
    }
}

impl TerrainRenderer {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        terrain: &Terrain,
        wireframe: bool,
    ) -> Self {
        let module = shader!(device, "lit.wgsl", "terrain.wgsl");
        let buffers = [Some(vertex_layout())];
        let desc = |label, polygon_mode| PipelineDesc {
            label,
            layout,
            module: &module,
            buffers: &buffers,
            format,
            blend: None,
            depth_write: true,
            depth_compare: wgpu::CompareFunction::Less,
            polygon_mode,
        };
        let pipeline = create_pipeline(device, desc("terrain", wgpu::PolygonMode::Fill));
        let wireframe = wireframe
            .then(|| create_pipeline(device, desc("terrain wireframe", wgpu::PolygonMode::Line)));
        let (vertices, indices) = mesh(terrain);
        Self {
            pipeline,
            wireframe,
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("terrain vertices"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            indices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("terrain indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: wgpu::BufferUsages::INDEX,
            }),
            index_count: indices.len() as u32,
        }
    }

    pub fn wireframe_supported(&self) -> bool {
        self.wireframe.is_some()
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass, wireframe: bool) {
        let pipeline = match (&self.wireframe, wireframe) {
            (Some(w), true) => w,
            _ => &self.pipeline,
        };
        pass.set_pipeline(pipeline);
        self.draw_geometry(pass);
    }

    /// Issues the draw call with whatever pipeline is set.
    pub fn draw_geometry(&self, pass: &mut wgpu::RenderPass) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn triangles_face_up() {
        let terrain = Terrain::flat(3, 2.0, 1.0);
        let (v, idx) = mesh(&terrain);
        assert_eq!(v.len(), 16);
        assert_eq!(idx.len(), 3 * 3 * 6);
        for t in idx.chunks(3) {
            let p = |i: u32| Vec3::from(v[i as usize].pos);
            let n = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
            assert!(n.y > 0.0);
        }
    }
}
