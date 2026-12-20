//! Instanced meshes: units and map features.
//!
//! Each [`MeshKind`] is one `.glb` file in `assets/models/`, loaded with
//! `gltf` into a flat triangle list and drawn with one instanced draw call.
//! A missing or broken file falls back to a placeholder shape built in code
//! (the M1 cone for units, boxes and cones for features), with a warning.
//!
//! Model conventions (see `assets/README.md`):
//!
//! - Meters, Y-up, standing on `y = 0`, centered on the origin in `x, z`.
//!   Units face `+X`.
//! - Colors come from each material's base color (times `COLOR_0` if the
//!   mesh has it). No textures.
//! - Faces whose material is named `team` take the instance's team color.
//! - A feature model is built to [`MeshKind::footprint`]; instances scale
//!   it to the sim shape's real size.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3};
use wgpu::util::DeviceExt;

use super::{DynamicBuffer, PipelineDesc, create_pipeline, shader};

/// The material name that marks team-colored faces.
pub const TEAM_MATERIAL: &str = "team";

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    /// Linear RGB; alpha is 1 where the instance's team color replaces it.
    pub color: [f32; 4],
}

/// Per-instance model matrix and tint.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct MeshInstance {
    pub model: [[f32; 4]; 4],
    /// rgb: team color (linear). a: brightness of the whole instance.
    pub tint: [f32; 4],
}

impl MeshInstance {
    /// A unit standing at `ground` (a point on the terrain) with heading
    /// `facing` (see `hills_sim::Unit::facing`), in team `color`, dimmed to
    /// `brightness`.
    pub fn unit(ground: Vec3, facing: f32, color: [f32; 3], brightness: f32) -> Self {
        // Models face local +X; rotating by -facing about Y maps +X to
        // (cos facing, 0, sin facing).
        let model = Mat4::from_translation(ground) * Mat4::from_rotation_y(-facing);
        Self {
            model: model.to_cols_array_2d(),
            tint: [color[0], color[1], color[2], brightness],
        }
    }

    /// A feature with an arbitrary model matrix and no team color.
    pub fn feature(model: Mat4) -> Self {
        Self {
            model: model.to_cols_array_2d(),
            tint: [1.0; 4],
        }
    }
}

/// Every mesh the game draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeshKind {
    Unit,
    TreeA,
    TreeB,
    RuinWall,
    House,
    Tower,
}

impl MeshKind {
    pub const ALL: [MeshKind; 6] = [
        MeshKind::Unit,
        MeshKind::TreeA,
        MeshKind::TreeB,
        MeshKind::RuinWall,
        MeshKind::House,
        MeshKind::Tower,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }

    /// The file in `assets/models/`.
    pub fn file_name(self) -> &'static str {
        match self {
            MeshKind::Unit => "unit.glb",
            MeshKind::TreeA => "tree_a.glb",
            MeshKind::TreeB => "tree_b.glb",
            MeshKind::RuinWall => "ruin_wall.glb",
            MeshKind::House => "house.glb",
            MeshKind::Tower => "tower.glb",
        }
    }

    /// The ground size (x, z, in meters) the model is built to. For trees
    /// it is the diameter of the trunk's blocking circle (the canopy may
    /// overhang); for the rest, the box the sim blocks. Instances scale the
    /// model from this to the feature's real size. Units aren't scaled.
    pub fn footprint(self) -> Vec2 {
        match self {
            MeshKind::Unit => Vec2::new(1.2, 1.2),
            MeshKind::TreeA | MeshKind::TreeB => Vec2::splat(2.0),
            MeshKind::RuinWall => Vec2::new(4.0, 0.7),
            MeshKind::House => Vec2::new(8.0, 6.0),
            MeshKind::Tower => Vec2::new(5.0, 5.0),
        }
    }
}

/// A mesh on the CPU: a flat triangle list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshData {
    pub vertices: Vec<MeshVertex>,
}

impl MeshData {
    /// Axis-aligned bounds `(min, max)`.
    #[cfg(test)]
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let mut min = Vec3::splat(f32::INFINITY);
        let mut max = Vec3::splat(f32::NEG_INFINITY);
        for v in &self.vertices {
            min = min.min(Vec3::from(v.pos));
            max = max.max(Vec3::from(v.pos));
        }
        (min, max)
    }

    /// Parses a binary glTF (`.glb`): every mesh primitive in the default
    /// scene, with node transforms applied, as one triangle list.
    pub fn from_glb(bytes: &[u8]) -> Result<Self> {
        let gltf = gltf::Gltf::from_slice(bytes).context("not a valid .glb")?;
        let blob = gltf.blob.as_deref();
        let scene = gltf
            .default_scene()
            .or_else(|| gltf.scenes().next())
            .context("the .glb has no scene")?;
        let mut data = MeshData::default();
        for node in scene.nodes() {
            data.add_node(&node, Mat4::IDENTITY, blob)?;
        }
        if data.vertices.is_empty() {
            bail!("the .glb has no triangles");
        }
        Ok(data)
    }

    fn add_node(&mut self, node: &gltf::Node, parent: Mat4, blob: Option<&[u8]>) -> Result<()> {
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        if let Some(mesh) = node.mesh() {
            // Normals need the inverse transpose (nodes may be scaled).
            let normal_matrix = world.inverse().transpose();
            for primitive in mesh.primitives() {
                if primitive.mode() != gltf::mesh::Mode::Triangles {
                    continue;
                }
                let material = primitive.material();
                let base = material.pbr_metallic_roughness().base_color_factor();
                let team = material.name() == Some(TEAM_MATERIAL);
                let reader = primitive.reader(|buffer| match buffer.source() {
                    gltf::buffer::Source::Bin => blob,
                    gltf::buffer::Source::Uri(_) => None,
                });
                let positions: Vec<[f32; 3]> = reader
                    .read_positions()
                    .context("a primitive has no positions (external buffers aren't supported)")?
                    .collect();
                let normals: Option<Vec<[f32; 3]>> = reader.read_normals().map(Iterator::collect);
                let colors: Option<Vec<[f32; 4]>> =
                    reader.read_colors(0).map(|c| c.into_rgba_f32().collect());
                let indices: Vec<u32> = match reader.read_indices() {
                    Some(i) => i.into_u32().collect(),
                    None => (0..positions.len() as u32).collect(),
                };
                for tri in indices.as_chunks::<3>().0 {
                    let p =
                        |k: usize| world.transform_point3(Vec3::from(positions[tri[k] as usize]));
                    let face = (p(1) - p(0)).cross(p(2) - p(0)).normalize_or_zero();
                    for &i in tri {
                        let i = i as usize;
                        let pos = world.transform_point3(Vec3::from(
                            *positions.get(i).context("index out of range")?,
                        ));
                        let normal = normals
                            .as_ref()
                            .and_then(|n| n.get(i))
                            .map(|n| normal_matrix.transform_vector3(Vec3::from(*n)))
                            .map_or(face, |n| n.normalize_or(face));
                        let c = colors.as_ref().and_then(|c| c.get(i)).unwrap_or(&[1.0; 4]);
                        self.vertices.push(MeshVertex {
                            pos: pos.to_array(),
                            normal: normal.to_array(),
                            color: [
                                base[0] * c[0],
                                base[1] * c[1],
                                base[2] * c[2],
                                team as u32 as f32,
                            ],
                        });
                    }
                }
            }
        }
        for child in node.children() {
            self.add_node(&child, world, blob)?;
        }
        Ok(())
    }

    /// The shape drawn when a model file is missing.
    pub fn placeholder(kind: MeshKind) -> Self {
        let mut b = Builder::default();
        let fp = kind.footprint();
        match kind {
            MeshKind::Unit => b.cone_x(0.5, -0.6, 1.0, 0.6, [1.0, 1.0, 1.0, 1.0]),
            MeshKind::TreeA | MeshKind::TreeB => {
                let tall = if kind == MeshKind::TreeA { 5.0 } else { 3.6 };
                b.block(
                    Vec3::new(-0.3, 0.0, -0.3),
                    Vec3::new(0.3, 1.2, 0.3),
                    [0.30, 0.20, 0.12, 0.0],
                );
                b.cone_y(1.5, 1.0, tall, [0.10, 0.30, 0.10, 0.0]);
            }
            MeshKind::RuinWall => b.block(
                Vec3::new(-fp.x / 2.0, 0.0, -fp.y / 2.0),
                Vec3::new(fp.x / 2.0, 2.0, fp.y / 2.0),
                [0.45, 0.44, 0.42, 0.0],
            ),
            MeshKind::House | MeshKind::Tower => {
                let h = if kind == MeshKind::House { 3.5 } else { 9.0 };
                b.block(
                    Vec3::new(-fp.x / 2.0, 0.0, -fp.y / 2.0),
                    Vec3::new(fp.x / 2.0, h, fp.y / 2.0),
                    [0.55, 0.47, 0.36, 0.0],
                );
            }
        }
        MeshData {
            vertices: b.vertices,
        }
    }
}

/// Builds flat-shaded placeholder shapes.
#[derive(Default)]
struct Builder {
    vertices: Vec<MeshVertex>,
}

impl Builder {
    /// A triangle whose normal points to the `outward` side.
    fn tri(&mut self, a: Vec3, b: Vec3, c: Vec3, outward: Vec3, color: [f32; 4]) {
        let mut n = (b - a).cross(c - a).normalize_or_zero();
        if n.dot(outward) < 0.0 {
            n = -n;
        }
        for p in [a, b, c] {
            self.vertices.push(MeshVertex {
                pos: p.to_array(),
                normal: n.to_array(),
                color,
            });
        }
    }

    /// An axis-aligned box.
    fn block(&mut self, min: Vec3, max: Vec3, color: [f32; 4]) {
        let center = (min + max) * 0.5;
        let corner = |x: bool, y: bool, z: bool| {
            Vec3::new(
                if x { max.x } else { min.x },
                if y { max.y } else { min.y },
                if z { max.z } else { min.z },
            )
        };
        for axis in 0..3 {
            for side in [false, true] {
                // The four corners of this face.
                let c = |u: bool, v: bool| match axis {
                    0 => corner(side, u, v),
                    1 => corner(u, side, v),
                    _ => corner(u, v, side),
                };
                let quad = [
                    c(false, false),
                    c(true, false),
                    c(true, true),
                    c(false, true),
                ];
                let out = (quad[0] + quad[2]) * 0.5 - center;
                self.tri(quad[0], quad[1], quad[2], out, color);
                self.tri(quad[0], quad[2], quad[3], out, color);
            }
        }
    }

    /// The M1 unit cone: along +X from `back` to `tip`, its axis `height`
    /// above the ground.
    fn cone_x(&mut self, radius: f32, back: f32, tip: f32, height: f32, color: [f32; 4]) {
        const SEGMENTS: usize = 10;
        let axis = Vec3::new(0.0, height, 0.0);
        let ring = |i: usize| {
            let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            axis + Vec3::new(back, a.cos() * radius, a.sin() * radius)
        };
        let apex = axis + Vec3::X * tip;
        let base = axis + Vec3::X * back;
        for i in 0..SEGMENTS {
            let (b0, b1) = (ring(i), ring(i + 1));
            self.tri(apex, b0, b1, (b0 + b1) * 0.5 - base, color);
            self.tri(base, b1, b0, -Vec3::X, color);
        }
    }

    /// An upright cone from `y0` to `y1`.
    fn cone_y(&mut self, radius: f32, y0: f32, y1: f32, color: [f32; 4]) {
        const SEGMENTS: usize = 8;
        let ring = |i: usize| {
            let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
            Vec3::new(a.cos() * radius, y0, a.sin() * radius)
        };
        let apex = Vec3::Y * y1;
        let base = Vec3::Y * y0;
        for i in 0..SEGMENTS {
            let (b0, b1) = (ring(i), ring(i + 1));
            self.tri(apex, b0, b1, (b0 + b1) * 0.5 - base, color);
            self.tri(base, b1, b0, -Vec3::Y, color);
        }
    }
}

/// Where the models are: `$HILLS_ASSETS`, else `assets/` in the working
/// directory, else `assets/` in the workspace this binary was built from.
pub fn assets_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("HILLS_ASSETS") {
        return dir.into();
    }
    let local = PathBuf::from("assets");
    if local.is_dir() {
        return local;
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets")
}

/// Loads `kind`'s model from `dir/models/`, or its placeholder (with a
/// warning) if the file is missing or broken.
pub fn load(dir: &Path, kind: MeshKind) -> MeshData {
    let path = dir.join("models").join(kind.file_name());
    let loaded = std::fs::read(&path)
        .with_context(|| format!("reading {}", path.display()))
        .and_then(|bytes| {
            MeshData::from_glb(&bytes).with_context(|| format!("loading {}", path.display()))
        });
    match loaded {
        Ok(mesh) => mesh,
        Err(e) => {
            log::warn!("{e:#}; using a placeholder for {kind:?}");
            MeshData::placeholder(kind)
        }
    }
}

struct GpuMesh {
    vertices: wgpu::Buffer,
    vertex_count: u32,
    instances: DynamicBuffer,
}

/// Draws every [`MeshKind`], one instanced draw call each.
pub struct MeshRenderer {
    pipeline: wgpu::RenderPipeline,
    meshes: Vec<GpuMesh>,
}

/// Vertex buffer layouts shared by the lit and shadow pipelines.
pub(crate) fn vertex_layouts() -> [Option<wgpu::VertexBufferLayout<'static>>; 2] {
    const VERTEX: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4];
    const INSTANCE: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4
    ];
    [
        Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &VERTEX,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<MeshInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE,
        }),
    ]
}

impl MeshRenderer {
    pub fn new(
        device: &wgpu::Device,
        layout: &wgpu::PipelineLayout,
        format: wgpu::TextureFormat,
        assets: &Path,
    ) -> Self {
        let module = shader!(device, "lit.wgsl", "mesh.wgsl");
        let pipeline = create_pipeline(
            device,
            PipelineDesc {
                label: "meshes",
                layout,
                module: &module,
                buffers: &vertex_layouts(),
                format,
                blend: None,
                depth_write: true,
                depth_compare: wgpu::CompareFunction::Less,
                polygon_mode: wgpu::PolygonMode::Fill,
            },
        );
        let meshes = MeshKind::ALL
            .iter()
            .map(|&kind| {
                let data = load(assets, kind);
                GpuMesh {
                    vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some(kind.file_name()),
                        contents: bytemuck::cast_slice(&data.vertices),
                        usage: wgpu::BufferUsages::VERTEX,
                    }),
                    vertex_count: data.vertices.len() as u32,
                    instances: DynamicBuffer::new(
                        device,
                        "mesh instances",
                        wgpu::BufferUsages::VERTEX,
                    ),
                }
            })
            .collect();
        Self { pipeline, meshes }
    }

    /// Replaces `kind`'s instances.
    pub fn set_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kind: MeshKind,
        instances: &[MeshInstance],
    ) {
        self.meshes[kind.index()]
            .instances
            .write(device, queue, instances);
    }

    /// Draws every kind with the lit pipeline.
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        pass.set_pipeline(&self.pipeline);
        self.draw_geometry(pass);
    }

    /// Issues the draw calls with whatever pipeline is set (one per kind
    /// that has instances).
    pub fn draw_geometry(&self, pass: &mut wgpu::RenderPass) {
        for mesh in &self.meshes {
            if mesh.instances.len() == 0 {
                continue;
            }
            pass.set_vertex_buffer(0, mesh.vertices.slice(..));
            pass.set_vertex_buffer(1, mesh.instances.slice());
            pass.draw(0..mesh.vertex_count, 0..mesh.instances.len());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal `.glb`: one triangle at `y = 0` scaled ×2 by its node, with
    /// a material called `name` colored `base`.
    pub(crate) fn tiny_glb(name: &str, base: [f32; 4]) -> Vec<u8> {
        let positions: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
        let mut bin: Vec<u8> = bytemuck::cast_slice(&positions).to_vec();
        let indices: [u16; 3] = [0, 1, 2];
        bin.extend_from_slice(bytemuck::cast_slice(&indices));
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0,"scale":[2,2,2]}}],
            "materials":[{{"name":"{name}","pbrMetallicRoughness":{{"baseColorFactor":{base:?}}}}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1,"material":0}}]}}],
            "buffers":[{{"byteLength":{}}}],
            "bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":36}},
                           {{"buffer":0,"byteOffset":36,"byteLength":6}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3",
                           "min":[0,0,0],"max":[1,0,1]}},
                         {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}}]}}"#,
            bin.len()
        );
        let mut json = json.into_bytes();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let total = 12 + 8 + json.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        glb
    }

    #[test]
    fn loads_a_glb_with_transform_color_and_face_normal() {
        let mesh = MeshData::from_glb(&tiny_glb("stone", [0.5, 0.25, 1.0, 1.0])).unwrap();
        assert_eq!(mesh.vertices.len(), 3);
        // The node's ×2 scale is applied.
        assert_eq!(mesh.bounds(), (Vec3::ZERO, Vec3::new(2.0, 0.0, 2.0)));
        for v in &mesh.vertices {
            // No normals in the file: the face normal (counter-clockwise
            // seen from above) points up.
            assert_eq!(v.normal, [0.0, 1.0, 0.0]);
            assert_eq!(v.color, [0.5, 0.25, 1.0, 0.0]);
        }
    }

    #[test]
    fn team_material_sets_the_mask() {
        let mesh = MeshData::from_glb(&tiny_glb(TEAM_MATERIAL, [1.0; 4])).unwrap();
        assert!(mesh.vertices.iter().all(|v| v.color[3] == 1.0));
    }

    #[test]
    fn garbage_is_an_error_and_missing_files_fall_back() {
        assert!(MeshData::from_glb(b"not a glb").is_err());
        let dir = std::env::temp_dir().join("hills-no-such-assets");
        for kind in MeshKind::ALL {
            assert_eq!(load(&dir, kind), MeshData::placeholder(kind));
        }
    }

    #[test]
    fn placeholders_stand_on_the_ground_and_fit_their_footprint() {
        for kind in MeshKind::ALL {
            let mesh = MeshData::placeholder(kind);
            assert_eq!(mesh.vertices.len() % 3, 0);
            let (min, max) = mesh.bounds();
            assert!(min.y >= 0.0, "{kind:?} dips below the ground");
            assert!(max.y > 0.5, "{kind:?} is flat");
            if !matches!(kind, MeshKind::Unit | MeshKind::TreeA | MeshKind::TreeB) {
                let fp = kind.footprint();
                assert!((max.x - min.x - fp.x).abs() < 1e-4, "{kind:?}");
                assert!((max.z - min.z - fp.y).abs() < 1e-4, "{kind:?}");
            }
            for v in &mesh.vertices {
                assert!((Vec3::from(v.normal).length() - 1.0).abs() < 1e-4);
            }
        }
    }

    /// The committed models (done-when M3c.2): they load, stand on the
    /// ground, are centered, and match the footprint the sim blocks.
    #[test]
    fn committed_models_match_their_footprints() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models");
        for kind in MeshKind::ALL {
            let path = dir.join(kind.file_name());
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let mesh = MeshData::from_glb(&bytes).unwrap_or_else(|e| panic!("{kind:?}: {e:#}"));
            let (min, max) = mesh.bounds();
            let size = max - min;
            let fp = kind.footprint();
            assert!(min.y.abs() < 0.01, "{kind:?} doesn't stand on y = 0: {min}");
            assert!(mesh.vertices.len() < 6000, "{kind:?} isn't low-poly");
            for v in &mesh.vertices {
                assert!(
                    (Vec3::from(v.normal).length() - 1.0).abs() < 1e-3,
                    "{kind:?}"
                );
            }
            let team = mesh.vertices.iter().any(|v| v.color[3] == 1.0);
            match kind {
                MeshKind::Unit => {
                    assert!(team, "the unit has no team-colored faces");
                    // About the sim's 0.6 m radius, a person's height, and
                    // longer toward +X (the bow) than behind.
                    assert!(size.z <= 2.0 * 0.6 + 0.2, "unit is {} m wide", size.z);
                    assert!((1.6..=2.4).contains(&size.y), "unit is {} m tall", size.y);
                    assert!(max.x > -min.x, "the unit should point along +X");
                }
                MeshKind::TreeA | MeshKind::TreeB => {
                    assert!(!team);
                    // The canopy may overhang the 1 m blocking circle, but
                    // not by more than its radius again.
                    let reach = min.x.abs().max(max.x).max(min.z.abs()).max(max.z);
                    assert!((1.0..=2.0).contains(&reach), "{kind:?} reaches {reach} m");
                    assert!(
                        (4.0..=8.0).contains(&size.y),
                        "{kind:?} is {} m tall",
                        size.y
                    );
                }
                MeshKind::RuinWall | MeshKind::House | MeshKind::Tower => {
                    assert!(!team);
                    assert!(
                        (size.x - fp.x).abs() < 0.02,
                        "{kind:?} is {} m long",
                        size.x
                    );
                    assert!(
                        (size.z - fp.y).abs() < 0.02,
                        "{kind:?} is {} m deep",
                        size.z
                    );
                    assert!((min.x + max.x).abs() < 0.02 && (min.z + max.z).abs() < 0.02);
                }
            }
        }
    }

    #[test]
    fn unit_instance_points_along_facing() {
        for facing in [0.0f32, 1.0, -2.5] {
            let inst = MeshInstance::unit(Vec3::new(5.0, 2.0, 7.0), facing, [1.0; 3], 1.0);
            let m = Mat4::from_cols_array_2d(&inst.model);
            let fwd = m.transform_vector3(Vec3::X);
            assert!((fwd - Vec3::new(facing.cos(), 0.0, facing.sin())).length() < 1e-5);
            assert_eq!(m.transform_point3(Vec3::ZERO), Vec3::new(5.0, 2.0, 7.0));
        }
    }
}
