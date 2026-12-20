//! Frame rendering.
//!
//! The 3D scene renders into a 4× MSAA color target (with a matching 4×
//! `Depth32Float` depth target) that resolves into the frame's sRGB view.
//! Before that, the terrain and meshes are drawn into the sun's shadow map
//! ([`shadow`]). Scene passes, in order: terrain → meshes (units, features)
//! → water → overlays. egui is drawn afterwards,
//! in its own single-sample pass on the resolved image (see
//! [`crate::app`]), so its renderer needs no MSAA or depth configuration.
//!
//! Color: the scene is written through an sRGB view (shaders output linear
//! color); egui writes the non-sRGB view of the same texture, which it
//! prefers.

pub mod features;
pub mod mesh;
pub mod overlay;
pub mod shadow;
pub mod terrain;
pub mod water;

use glam::{Mat4, Vec3};
use hills_sim::Map;
use wgpu::util::DeviceExt;

pub use mesh::{MeshInstance, MeshKind};
pub use overlay::OverlayVertex;

pub const MSAA_SAMPLES: u32 = 4;
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Contour spacing in meters, and a heavier line every N contours.
pub const CONTOUR_INTERVAL: f32 = 2.0;
pub const MAJOR_CONTOUR_EVERY: f32 = 5.0;
/// Background (sky) color, linear.
pub const CLEAR_COLOR: wgpu::Color = wgpu::Color {
    r: 0.30,
    g: 0.42,
    b: 0.55,
    a: 1.0,
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    light_view_proj: [[f32; 4]; 4],
    light_dir: [f32; 4],
    camera_pos: [f32; 4],
    params: [f32; 4],
    shadow: [f32; 4],
}

/// Unit vector toward the sun.
fn sun_direction() -> Vec3 {
    Vec3::new(-0.55, 0.6, -0.35).normalize()
}

/// What to draw this frame.
pub struct Scene<'a> {
    pub view_proj: Mat4,
    pub camera_pos: Vec3,
    pub contours: bool,
    pub wireframe: bool,
    pub shadows: bool,
    pub units: &'a [MeshInstance],
    pub overlay: &'a [OverlayVertex],
}

/// Builds a WGSL module from `globals.wgsl` plus the given shader files, in
/// order (the last one names the module).
macro_rules! shader {
    ($device:expr, $($file:literal),+) => {
        $device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some([$($file),+].last().copied().unwrap_or("shader")),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("../shaders/globals.wgsl"),
                    $(include_str!(concat!("../shaders/", $file))),+
                )
                .into(),
            ),
        })
    };
}
pub(crate) use shader;

/// Settings shared by every scene pipeline.
pub(crate) struct PipelineDesc<'a> {
    pub label: &'a str,
    pub layout: &'a wgpu::PipelineLayout,
    pub module: &'a wgpu::ShaderModule,
    pub buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
    pub format: wgpu::TextureFormat,
    pub blend: Option<wgpu::BlendState>,
    pub depth_write: bool,
    pub depth_compare: wgpu::CompareFunction,
    pub polygon_mode: wgpu::PolygonMode,
}

pub(crate) fn create_pipeline(device: &wgpu::Device, d: PipelineDesc) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(d.label),
        layout: Some(d.layout),
        vertex: wgpu::VertexState {
            module: d.module,
            entry_point: Some("vs_main"),
            buffers: d.buffers,
            compilation_options: Default::default(),
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            polygon_mode: d.polygon_mode,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(d.depth_write),
            depth_compare: Some(d.depth_compare),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: MSAA_SAMPLES,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: d.module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: d.format,
                blend: d.blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// A vertex/instance buffer that grows as needed.
pub(crate) struct DynamicBuffer {
    label: &'static str,
    usage: wgpu::BufferUsages,
    buffer: wgpu::Buffer,
    len: u32,
}

impl DynamicBuffer {
    pub fn new(device: &wgpu::Device, label: &'static str, usage: wgpu::BufferUsages) -> Self {
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        Self {
            label,
            usage,
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 4096,
                usage,
                mapped_at_creation: false,
            }),
            len: 0,
        }
    }

    /// Replaces the contents with `items`.
    pub fn write<T: bytemuck::Pod>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        items: &[T],
    ) {
        let bytes: &[u8] = bytemuck::cast_slice(items);
        if bytes.len() as u64 > self.buffer.size() {
            self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size: (bytes.len() as u64).next_power_of_two(),
                usage: self.usage,
                mapped_at_creation: false,
            });
        }
        if !bytes.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytes);
        }
        self.len = items.len() as u32;
    }

    pub fn len(&self) -> u32 {
        self.len
    }

    pub fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..)
    }
}

struct Targets {
    size: (u32, u32),
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
}

impl Targets {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        let make = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: size.0.max(1),
                        height: size.1.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: MSAA_SAMPLES,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        Self {
            size,
            msaa: make("msaa color", format),
            depth: make("msaa depth", DEPTH_FORMAT),
        }
    }
}

pub struct Renderer {
    format: wgpu::TextureFormat,
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    terrain: terrain::TerrainRenderer,
    meshes: mesh::MeshRenderer,
    water: water::WaterRenderer,
    overlay: overlay::OverlayRenderer,
    shadow: shadow::ShadowMap,
    /// World → sun clip space, and the ground size of a shadow texel.
    light: (Mat4, f32),
    targets: Targets,
    height_max: f32,
}

impl Renderer {
    /// `format` is the sRGB color format the scene resolves into.
    /// `deep_depth` is the sim's wading limit (`MapParams::deep_depth`).
    /// Pass `wireframe` only if the device has `POLYGON_MODE_LINE`.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: (u32, u32),
        queue: &wgpu::Queue,
        map: &Map,
        deep_depth: f32,
        wireframe: bool,
    ) -> Self {
        let terrain = map.terrain();
        let globals = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::bytes_of(&Globals::zeroed()),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let shadow = shadow::ShadowMap::new(device, &layout);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scene"),
            bind_group_layouts: &[Some(&layout), Some(shadow.layout())],
            immediate_size: 0,
        });
        let height_max = terrain.heights().iter().copied().fold(0.0, f32::max);
        let light = shadow::light_view_proj(terrain, height_max, sun_direction());
        let mut meshes =
            mesh::MeshRenderer::new(device, &pipeline_layout, format, &mesh::assets_dir());
        // Features never move: upload their instances once.
        for (kind, instances) in MeshKind::ALL.into_iter().zip(features::instances(map)) {
            if kind != MeshKind::Unit {
                meshes.set_instances(device, queue, kind, &instances);
            }
        }
        Self {
            format,
            globals,
            globals_bind_group,
            terrain: terrain::TerrainRenderer::new(
                device,
                &pipeline_layout,
                format,
                terrain,
                wireframe,
            ),
            meshes,
            water: water::WaterRenderer::new(device, &pipeline_layout, format, map, deep_depth),
            overlay: overlay::OverlayRenderer::new(device, &pipeline_layout, format),
            shadow,
            light,
            targets: Targets::new(device, format, size),
            height_max,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        if size != self.targets.size {
            self.targets = Targets::new(device, self.format, size);
        }
    }

    pub fn wireframe_supported(&self) -> bool {
        self.terrain.wireframe_supported()
    }

    /// Records the scene passes, resolving into `resolve` (an sRGB view the
    /// size passed to [`resize`](Self::resize)).
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        resolve: &wgpu::TextureView,
        scene: &Scene,
    ) {
        let globals = Globals {
            view_proj: scene.view_proj.to_cols_array_2d(),
            light_view_proj: self.light.0.to_cols_array_2d(),
            light_dir: sun_direction().extend(0.0).to_array(),
            camera_pos: scene.camera_pos.extend(1.0).to_array(),
            params: [
                scene.contours as u32 as f32,
                self.height_max,
                CONTOUR_INTERVAL,
                MAJOR_CONTOUR_EVERY,
            ],
            shadow: [
                scene.shadows as u32 as f32,
                1.0 / shadow::SHADOW_MAP_SIZE as f32,
                self.light.1,
                0.0,
            ],
        };
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));
        self.meshes
            .set_instances(device, queue, MeshKind::Unit, scene.units);
        self.overlay.prepare(device, queue, scene.overlay);

        if scene.shadows {
            self.shadow.draw(
                encoder,
                &self.globals_bind_group,
                &self.terrain,
                &self.meshes,
            );
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("scene"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.targets.msaa,
                depth_slice: None,
                resolve_target: Some(resolve),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(CLEAR_COLOR),
                    // The multisampled image is only needed until resolved.
                    store: wgpu::StoreOp::Discard,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.targets.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.globals_bind_group, &[]);
        pass.set_bind_group(1, self.shadow.bind_group(), &[]);
        self.terrain.draw(&mut pass, scene.wireframe);
        self.meshes.draw(&mut pass);
        self.water.draw(&mut pass);
        self.overlay.draw(&mut pass);
    }
}

use bytemuck::Zeroable;
