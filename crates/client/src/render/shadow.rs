//! The sun's shadow map.
//!
//! One orthographic depth texture covers the whole map, so shadows don't
//! shimmer or pop as the camera moves. The terrain and every mesh are drawn
//! into it each frame (units move); the lit shaders then compare against it
//! (`shaders/lit.wgsl`).

use glam::{Mat4, Vec3};
use hills_sim::Terrain;

use super::{DEPTH_FORMAT, mesh, shader, terrain};

/// Shadow map resolution (texels per side). The map is 256 m across, so one
/// texel is roughly 8 cm of ground.
pub const SHADOW_MAP_SIZE: u32 = 4096;
/// Room above the highest ground for trees and towers (meters).
const HEADROOM: f32 = 14.0;

/// World → sun clip space: an orthographic box around the whole map, seen
/// from the sun. Returns the matrix and the ground size of one texel.
pub fn light_view_proj(terrain: &Terrain, height_max: f32, sun: Vec3) -> (Mat4, f32) {
    let half = terrain.half_extent();
    let top = height_max + HEADROOM;
    let center = Vec3::new(0.0, top * 0.5, 0.0);
    let view = glam::camera::rh::view::look_at_mat4(center + sun * (4.0 * half), center, Vec3::Y);
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    for x in [-half, half] {
        for y in [-1.0, top] {
            for z in [-half, half] {
                let p = view.transform_point3(Vec3::new(x, y, z));
                min = min.min(p);
                max = max.max(p);
            }
        }
    }
    // The view looks down -Z: nearer points have larger z.
    let proj =
        glam::camera::rh::proj::directx::orthographic(min.x, max.x, min.y, max.y, -max.z, -min.z);
    let texel = (max.x - min.x).max(max.y - min.y) / SHADOW_MAP_SIZE as f32;
    (proj * view, texel)
}

pub struct ShadowMap {
    view: wgpu::TextureView,
    /// Group 1 of the scene pipelines: the map and its comparison sampler.
    layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    terrain_pipeline: wgpu::RenderPipeline,
    mesh_pipeline: wgpu::RenderPipeline,
}

impl ShadowMap {
    /// `globals_layout` is group 0 (the globals uniform), which the shadow
    /// pipelines use on its own.
    pub fn new(device: &wgpu::Device, globals_layout: &wgpu::BindGroupLayout) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("shadow map"),
            size: wgpu::Extent3d {
                width: SHADOW_MAP_SIZE,
                height: SHADOW_MAP_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow pass"),
            bind_group_layouts: &[Some(globals_layout)],
            immediate_size: 0,
        });
        let module = shader!(device, "shadow_pass.wgsl");
        let pipeline = |label, entry_point, buffers: &[Option<wgpu::VertexBufferLayout>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(entry_point),
                    buffers,
                    compilation_options: Default::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    // A small slope-scaled bias; most of the work is done by
                    // the normal offset in lit.wgsl.
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 1.5,
                        clamp: 0.0,
                    },
                }),
                multisample: Default::default(),
                fragment: None,
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            terrain_pipeline: pipeline(
                "shadow terrain",
                "vs_terrain",
                &[Some(terrain::vertex_layout())],
            ),
            mesh_pipeline: pipeline("shadow meshes", "vs_mesh", &mesh::vertex_layouts()),
            view,
            layout,
            bind_group,
        }
    }

    pub fn layout(&self) -> &wgpu::BindGroupLayout {
        &self.layout
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Draws the terrain and meshes into the shadow map. `globals` is bind
    /// group 0.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        terrain: &terrain::TerrainRenderer,
        meshes: &mesh::MeshRenderer,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow map"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, globals, &[]);
        pass.set_pipeline(&self.terrain_pipeline);
        terrain.draw_geometry(&mut pass);
        pass.set_pipeline(&self.mesh_pipeline);
        meshes.draw_geometry(&mut pass);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_box_holds_the_whole_map() {
        let terrain = Terrain::flat(64, 4.0, 3.0);
        let sun = Vec3::new(-0.55, 0.6, -0.35).normalize();
        let (m, texel) = light_view_proj(&terrain, 20.0, sun);
        let half = terrain.half_extent();
        for x in [-half, 0.0, half] {
            for z in [-half, 0.0, half] {
                for y in [0.0, 20.0 + HEADROOM] {
                    let p = m.project_point3(Vec3::new(x, y, z));
                    assert!(p.x.abs() <= 1.0001 && p.y.abs() <= 1.0001, "{p}");
                    assert!((-1e-4..=1.0001).contains(&p.z), "{p}");
                }
            }
        }
        // A point nearer the sun has a smaller depth.
        let low = m.project_point3(Vec3::ZERO).z;
        let high = m.project_point3(sun * 10.0).z;
        assert!(high < low);
        // About a decimeter of ground per texel on a 256 m map.
        assert!(
            texel > 0.0 && texel < 0.15 * (2.0 * half / 256.0),
            "{texel}"
        );
    }
}
