r"""Measure a placed building in the local frame of one reference part, as text.

    blender --background <scene.blend> --python scripts/blender/measure.py -- \
        <mode> <reference-holder> <name-regex> [mode arguments]

Every mode works in the reference holder's local frame: the empty `assemble-msb-building.py`
makes per MSB part, which sits under the Y-up game frame, so y is height and x/z are the floor
plan. A building kit is modelled on a grid aligned with its pieces, so seen from one piece's frame
the whole ruin becomes axis-aligned and its walls, gaps and heights read off as plain numbers.
The measured geometry is every mesh under the `EMPTY` holders whose names match <name-regex>.

Modes:

    plan <ref> <regex> [slice-height ...] [--cell 1.0]
        Every matched part's bounds, then for each slice height which x/z cells of a grid hold
        geometry within 0.5 m of it, so a wall's gaps can be read without a render.

    inventory <ref> <regex> [column-height]
        Each part's materials (face counts), and its column centres: every vertex within 0.15 m
        of the column height (default 4 m, mid-shaft), clustered into 1.2 m blobs.

    elevation <ref> <regex> <axis x|z> <from> <to> [--cell 0.25] [--json out.json]
        A ray-cast elevation of one wall line. For axis `x`, rays travel along +x from <from> and
        count a hit only before <to>, over a grid of (z, y) cells: the face-on outline of the
        masonry between those two x planes, with openings as gaps. Axis `z` does the same across a
        gable or facade. Vertex slicing misses flat faces; rays do not.

    profile <ref> <regex> <x-from> <x-to> <height> [--step 0.05]
        Rays along x from <x-from> toward <x-to> at one height, one per z step from -3 to 44:
        the solid z intervals with the depth of first hit in each, so columns, piers and
        buttresses read off as exact numbers instead of slice cells.

Outside Blender, `python3 measure.py --help` prints this text; every mode needs `bpy`.
"""

import json
import math
import re
import sys


def take_option(args, name, default):
    """Remove `name value` from args and return the value as a float or string, or the default."""
    if name not in args:
        return default
    at = args.index(name)
    value = args[at + 1]
    del args[at : at + 2]
    return type(default)(value) if default is not None else value


def frame_of(reference):
    """The inverse world matrix of the reference holder: world to its local frame."""
    import bpy

    return bpy.data.objects[reference].matrix_world.inverted()


def holders(pattern, *, by_name=False):
    """The `EMPTY` objects whose names match the pattern, in scene order or sorted by name."""
    import bpy

    found = [o for o in bpy.data.objects if o.type == "EMPTY" and re.match(pattern, o.name)]
    return sorted(found, key=lambda o: o.name) if by_name else found


def meshes(holder):
    """The mesh objects anywhere under one holder."""
    return [obj for obj in holder.children_recursive if obj.type == "MESH"]


def plan(args):
    cell = take_option(args, "--cell", 1.0)
    reference, pattern = args[:2]
    slices = [float(h) for h in args[2:]]
    frame = frame_of(reference)
    points_by_part = {}
    for holder in holders(pattern):
        points = []
        for obj in meshes(holder):
            to_frame = frame @ obj.matrix_world
            points.extend(to_frame @ v.co for v in obj.data.vertices)
        points_by_part[holder.name] = points
        lo = [min(p[i] for p in points) for i in range(3)]
        hi = [max(p[i] for p in points) for i in range(3)]
        print(f"{holder.name:18} x {lo[0]:7.2f}..{hi[0]:7.2f}  y {lo[1]:7.2f}..{hi[1]:7.2f}  z {lo[2]:6.2f}..{hi[2]:6.2f}")

    every = [p for pts in points_by_part.values() for p in pts]
    lo = [math.floor(min(p[i] for p in every)) for i in range(3)]
    hi = [math.ceil(max(p[i] for p in every)) for i in range(3)]
    print(f"all x {lo[0]}..{hi[0]} y {lo[1]}..{hi[1]} z {lo[2]}..{hi[2]}")
    for height in slices:
        cells = set()
        for p in every:
            if height - 0.5 <= p.y < height + 0.5:
                cells.add((math.floor(p.x / cell), math.floor(p.z / cell)))
        columns = range(math.floor(lo[0] / cell), math.ceil(hi[0] / cell) + 1)
        print(f"slice y={height} (rows are z from high to low, columns x from {lo[0]} by {cell} m)")
        for z in range(math.ceil(hi[2] / cell), math.floor(lo[2] / cell) - 1, -1):
            row = "".join("#" if (x, z) in cells else "." for x in columns)
            print(f"{z * cell:7.2f} {row}")


def inventory(args):
    reference, pattern = args[:2]
    height = float(args[2]) if len(args) > 2 else 4.0
    frame = frame_of(reference)
    for holder in holders(pattern, by_name=True):
        materials = {}
        points = []
        for obj in meshes(holder):
            to_frame = frame @ obj.matrix_world
            for poly in obj.data.polygons:
                slot = obj.material_slots[poly.material_index].material if obj.material_slots else None
                key = slot.name.split(".")[0] if slot else "-"
                materials[key] = materials.get(key, 0) + 1
            for v in obj.data.vertices:
                p = to_frame @ v.co
                if abs(p.y - height) < 0.15:
                    points.append(p)
        blobs = []
        for p in points:
            for blob in blobs:
                if abs(blob["c"][0] - p.x) < 1.2 and abs(blob["c"][1] - p.z) < 1.2:
                    blob["pts"].append(p)
                    n = len(blob["pts"])
                    blob["c"] = ((blob["c"][0] * (n - 1) + p.x) / n, (blob["c"][1] * (n - 1) + p.z) / n)
                    break
            else:
                blobs.append({"c": (p.x, p.z), "pts": [p]})
        print(f"{holder.name}: materials {dict(sorted(materials.items()))}")
        for blob in sorted(blobs, key=lambda b: (round(b['c'][0]), b['c'][1])):
            xs = [p.x for p in blob["pts"]]
            zs = [p.z for p in blob["pts"]]
            print(f"   blob x {min(xs):6.2f}..{max(xs):6.2f}  z {min(zs):6.2f}..{max(zs):6.2f}  ({len(xs)} verts)")


def elevation(args):
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree

    cell = take_option(args, "--cell", 0.25)
    out = take_option(args, "--json", None)
    reference, pattern, axis, start, stop = args[:5]
    start, stop = float(start), float(stop)
    frame = frame_of(reference)
    verts, polys = [], []
    for holder in holders(pattern):
        for obj in meshes(holder):
            to_frame = frame @ obj.matrix_world
            base = len(verts)
            verts.extend(to_frame @ v.co for v in obj.data.vertices)
            polys.extend([base + i for i in p.vertices] for p in obj.data.polygons)
    tree = BVHTree.FromPolygons(verts, polys)
    lo = [min(v[i] for v in verts) for i in range(3)]
    hi = [max(v[i] for v in verts) for i in range(3)]
    other = 2 if axis == "x" else 0
    along = Vector((1, 0, 0)) if axis == "x" else Vector((0, 0, 1))
    reach = stop - start
    rows = []
    for yi in range(math.ceil(hi[1] / cell), math.floor(lo[1] / cell) - 1, -1):
        row = []
        for ui in range(math.floor(lo[other] / cell), math.ceil(hi[other] / cell) + 1):
            u = (ui + 0.5) * cell
            y = (yi + 0.5) * cell
            origin = Vector((start, y, u)) if axis == "x" else Vector((u, y, start))
            hit = tree.ray_cast(origin, along, reach)
            row.append(hit[0] is not None)
        rows.append((yi * cell, row))
    u0 = math.floor(lo[other] / cell) * cell
    print(f"elevation along {axis} from {start} to {stop}; columns are {'z' if axis == 'x' else 'x'} from {u0} by {cell}")
    for y, row in rows:
        print(f"{y:6.2f} " + "".join("#" if h else "." for h in row))
    if out:
        with open(out, "w") as handle:
            json.dump({"u0": u0, "cell": cell, "rows": [[y, row] for y, row in rows]}, handle)


def profile(args):
    import bmesh
    import bpy
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree

    step = take_option(args, "--step", 0.05)
    reference, pattern, x0, x1, height = args[0], args[1], float(args[2]), float(args[3]), float(args[4])
    frame = frame_of(reference)
    bm = bmesh.new()
    for holder in holders(pattern):
        for obj in meshes(holder):
            part = bmesh.new()
            part.from_mesh(obj.data)
            part.transform(frame @ obj.matrix_world)
            mesh = bpy.data.meshes.new("tmp")
            part.to_mesh(mesh)
            bm.from_mesh(mesh)
            part.free()
    tree = BVHTree.FromBMesh(bm)
    direction = Vector((1.0 if x1 > x0 else -1.0, 0, 0))
    span = abs(x1 - x0)
    z, run = -3.0, None
    rows = []
    while z <= 44.0:
        hit = tree.ray_cast(Vector((x0, height, z)), direction, span)
        depth = round(hit[0].x, 2) if hit[0] is not None else None
        if depth is not None and run is None:
            run = [z, z, [depth]]
        elif depth is not None:
            run[1] = z
            run[2].append(depth)
        elif run is not None:
            rows.append(run)
            run = None
        z = round(z + step, 4)
    if run:
        rows.append(run)
    for a, b, depths in rows:
        print(f"z {a:6.2f}..{b:6.2f}  width {b - a:5.2f}  face x {min(depths):6.2f}..{max(depths):6.2f}")


MODES = {"plan": plan, "inventory": inventory, "elevation": elevation, "profile": profile}


def main():
    args = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else sys.argv[1:]
    if not args or args[0] in ("-h", "--help") or args[0] not in MODES:
        print(__doc__)
        sys.exit(0 if args and args[0] in ("-h", "--help") else 2)
    MODES[args[0]](args[1:])


main()
