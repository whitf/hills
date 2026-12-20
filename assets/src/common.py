"""Helpers shared by the model scripts.

Each script builds one model from code and exports it to
`assets/models/<name>.glb`. Conventions (see assets/README.md):

- Blender units are meters. Build with +Z up and the model's front along
  +X; the exporter converts to glTF's +Y up, and +X stays +X.
- Stand the model on z = 0, centered on the origin.
- Flat shading, one plain color per material, no textures. Faces with the
  material named "team" are drawn in the owner's team color by the game.
"""

import math
import os

import bmesh
import bpy
from mathutils import Matrix, Vector

MODELS_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "models")

_materials = {}


def reset():
    """Starts from an empty file."""
    bpy.ops.wm.read_factory_settings(use_empty=True)
    _materials.clear()


def _linear(c):
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def material(name, hex_color):
    """A plain material from an sRGB hex color like "8a5a2b"."""
    if name in _materials:
        return _materials[name]
    rgb = [_linear(int(hex_color[i : i + 2], 16) / 255.0) for i in (0, 2, 4)]
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    for node in mat.node_tree.nodes:
        if node.type == "BSDF_PRINCIPLED":
            node.inputs["Base Color"].default_value = (*rgb, 1.0)
            node.inputs["Roughness"].default_value = 1.0
            node.inputs["Metallic"].default_value = 0.0
    mat.diffuse_color = (*rgb, 1.0)
    _materials[name] = mat
    return mat


def team():
    """The material the game replaces with the team color."""
    return material("team", "ffffff")


def _link(name, bm, mat):
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    mesh = bpy.data.meshes.new(name)
    bm.to_mesh(mesh)
    bm.free()
    mesh.materials.append(mat)
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def box(name, lo, hi, mat, rot_z=0.0):
    """An axis-aligned box from corner `lo` to corner `hi`, optionally
    turned about its own vertical axis by `rot_z` radians."""
    lo, hi = Vector(lo), Vector(hi)
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0)
    center = (lo + hi) / 2
    m = (
        Matrix.Translation(center)
        @ Matrix.Rotation(rot_z, 4, "Z")
        @ Matrix.Diagonal((*(hi - lo), 1.0))
    )
    bmesh.ops.transform(bm, matrix=m, verts=bm.verts)
    return _link(name, bm, mat)


def frustum(name, r0, r1, z0, z1, segments, mat, center=(0.0, 0.0), axis="Z", turn=0.0):
    """A cone or cylinder with radius `r0` at `z0` and `r1` at `z1`, capped.
    With axis "X" it lies along +X instead (z0/z1 are then x positions and
    `center` is (y, z))."""
    bm = bmesh.new()
    bmesh.ops.create_cone(
        bm,
        cap_ends=True,
        segments=segments,
        radius1=max(r0, 1e-4),
        radius2=max(r1, 1e-4),
        depth=z1 - z0,
    )
    m = Matrix.Rotation(turn, 4, "Z")
    if axis == "X":
        m = (
            Matrix.Translation((0.5 * (z0 + z1), center[0], center[1]))
            @ Matrix.Rotation(math.pi / 2, 4, "Y")
            @ m
        )
    else:
        m = Matrix.Translation((center[0], center[1], 0.5 * (z0 + z1))) @ m
    bmesh.ops.transform(bm, matrix=m, verts=bm.verts)
    return _link(name, bm, mat)


def blob(name, center, radii, mat, subdivisions=1):
    """A low-poly ball (icosphere) stretched to `radii`."""
    bm = bmesh.new()
    bmesh.ops.create_icosphere(bm, subdivisions=subdivisions, radius=1.0)
    m = Matrix.Translation(center) @ Matrix.Diagonal((*radii, 1.0))
    bmesh.ops.transform(bm, matrix=m, verts=bm.verts)
    return _link(name, bm, mat)


def gable(name, lo, hi, ridge_z, mat):
    """A gable roof over the rectangle `lo..hi` (x, y) at height lo z: the
    ridge runs along X at `ridge_z`."""
    x0, y0, z0 = lo
    x1, y1, _ = hi
    ym = 0.5 * (y0 + y1)
    bm = bmesh.new()
    v = [
        bm.verts.new(p)
        for p in [
            (x0, y0, z0),
            (x1, y0, z0),
            (x1, y1, z0),
            (x0, y1, z0),
            (x0, ym, ridge_z),
            (x1, ym, ridge_z),
        ]
    ]
    for face in [(0, 1, 5, 4), (2, 3, 4, 5), (0, 4, 3), (1, 2, 5), (0, 3, 2, 1)]:
        bm.faces.new([v[i] for i in face])
    return _link(name, bm, mat)


def export(name):
    """Writes every object in the scene to assets/models/<name>.glb."""
    os.makedirs(MODELS_DIR, exist_ok=True)
    path = os.path.join(MODELS_DIR, name + ".glb")
    bpy.ops.export_scene.gltf(
        filepath=path,
        export_format="GLB",
        export_yup=True,
        export_apply=True,
        export_normals=True,
        export_materials="EXPORT",
        export_animations=False,
        export_cameras=False,
        export_lights=False,
    )
    print("wrote", os.path.normpath(path))
