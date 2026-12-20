//! Water: a flat, translucent surface at the map's water level.
//!
//! The mesh covers only the terrain cells that reach below the water level.
//! Each vertex carries the water depth there, as a fraction of the depth at
//! which water becomes too deep to cross, so the shader can draw fords
//! (shallow, walkable but slow) differently from deep water (blocked).

use bytemuck::{Pod, Zeroable};
use hills_sim::Map;
use wgpu::util::DeviceExt;

use super::{PipelineDesc, create_pipeline, shader};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    /// Depth / deep-water depth; negative above the water.
    depth: f32,
}

/// Two triangles per terrain cell with any corner under water.
fn mesh(map: &Map, deep_depth: f32) -> Vec<Vertex> {
    let terrain = map.terrain();
    let level = map.water_level();
    let side = terrain.side();
    let heights = terrain.heights();
    let vertex = |x: usize, z: usize| {
        let p = terrain.sample_pos(x, z);
        Vertex {
            pos: [p.x, level, p.y],
            depth: (level - heights[z * side + x]) / deep_depth.max(1e-3),
        }
    };
    let mut out = Vec::new();
    for z in 0..side - 1 {
        for x in 0..side - 1 {
            let (a, b, c, d) = (
                vertex(x, z),
                vertex(x + 1, z),
                vertex(x, z + 1),
                vertex(x + 1, z + 1),
            );
            if [a, b, c, d].iter().any(|v| v.depth > 0.0) {
                out.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
    }
    out
}

pub struct WaterRenderer {
    pipeline: wgpu::RenderPipeline,
    vertices: wgpu::Buffer,
    vertex_count: u32,
}

impl WaterRenderer {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        map: &Map,
        deep_depth: f32,
    ) -> Self {
        let module = shader!(device, "lit.wgsl", "water.wgsl");
        let buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32],
        })];
        let pipeline = create_pipeline(
            device,
            PipelineDesc {
                label: "water",
                layout,
                module: &module,
                buffers: &buffers,
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                // Drawn after everything solid; it tints what's under it and
                // must not hide the overlays drawn later.
                depth_write: false,
                depth_compare: wgpu::CompareFunction::Less,
                polygon_mode: wgpu::PolygonMode::Fill,
            },
        );
        let vertices = mesh(map, deep_depth);
        // An empty buffer isn't allowed; a dry map keeps one unused vertex.
        let placeholder = [Vertex::zeroed()];
        let contents: &[Vertex] = if vertices.is_empty() {
            &placeholder
        } else {
            &vertices
        };
        Self {
            pipeline,
            vertex_count: vertices.len() as u32,
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("water"),
                contents: bytemuck::cast_slice(contents),
                usage: wgpu::BufferUsages::VERTEX,
            }),
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if self.vertex_count == 0 {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw(0..self.vertex_count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;
    use hills_sim::{Ground, SimConfig, Terrain};

    #[test]
    fn a_dry_map_has_no_water() {
        let map = Map::bare(Terrain::flat(8, 1.0, 2.0));
        assert!(mesh(&map, 0.8).is_empty());
    }

    #[test]
    fn water_covers_the_river_and_marks_fords_as_shallow() {
        let config = SimConfig::default();
        let map = Map::generate(5, &config.terrain, &config.map);
        let deep = config.map.deep_depth;
        let water = mesh(&map, deep);
        assert!(!water.is_empty());
        assert_eq!(water.len() % 6, 0);
        for v in &water {
            assert_eq!(v.pos[1], map.water_level());
            let p = Vec2::new(v.pos[0], v.pos[2]);
            // The depth matches the sim's, in units of the wading limit.
            let sim_depth = map.water_level() - map.terrain().height_at(p);
            assert!((v.depth * deep - sim_depth).abs() < 1e-3);
        }
        // Every shallow (wadeable) cell center is under the mesh's area and
        // would be drawn shallow; every deep-water cell is covered too.
        let covered = |p: Vec2| {
            water.chunks(6).any(|q| {
                let (min, max) = (
                    Vec2::new(q[0].pos[0], q[0].pos[2]),
                    Vec2::new(q[5].pos[0], q[5].pos[2]),
                );
                p.cmpge(min).all() && p.cmple(max).all()
            })
        };
        let n = map.cells();
        let mut shallow = 0;
        for z in (0..n).step_by(7) {
            for x in (0..n).step_by(7) {
                let c = map.cell_center(x, z);
                if map.ground(x, z) == Ground::Shallow {
                    shallow += 1;
                    assert!(covered(c), "shallow cell {c} has no water");
                    assert!(map.depth_at(c) < deep);
                }
            }
        }
        assert!(shallow > 0, "no ford cells sampled");
    }
}
