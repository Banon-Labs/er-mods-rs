# check-no-magic-numbers: allow-file -- Blender scene layout and RGB constants are UI helper configuration, not reverse-engineered game offsets.
r"""Create a raw-game Blender scene for mushroom/player proportion work.

    blender --background --python scripts/create_mushroom_raw_game_blender_compare.py \
        [-- --variant child|adult]

The scene omits the generated Route A OBJ. It imports the ER player reference and one DSR
mushroom exactly through their Soulstruct game profiles, then adds an editable duplicate of the
raw mushroom, so manual shaping starts from the original DSR asset instead of our pre-tweaked
pipeline output. Variants:

- `child` (default): DSR c2280, the mushroom the Route A pipeline ports.
- `adult`: DSR c2270, the adult/parent mushroom, for shaping before the adult route export.

Writes `<name>.blend`, `<name>.metrics.json` and `<name>.log` under
target/mushroom-route-a-offline/blender-compare/. Run with Blender's Python;
`python3 <this script> --help` prints this text without Blender.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent

PLAYER_COLLECTION = "01 ER raw player FC_M_0000 reference"
COLOR_EDITABLE_RAW = (1.00, 0.55, 0.10, 0.55)

# Per variant: the FLVER (repo-relative parts; None is the base module's RAW_MUSHROOM_FLVER),
# output stem, collection names, duplicate prefix, the metrics keys (kept as each variant's own
# script wrote them, so older metrics files still compare), and the label text.
VARIANTS = {
    "child": {
        "flver_parts": None,
        "stem": "mushroom_raw_game_compare",
        "reference_collection": "02 DSR raw c2280 reference LOCKED",
        "edit_collection": "03 EDIT ME raw DSR c2280 copy (no Route A knobs)",
        "edit_prefix": "EDIT_ME_",
        "reference_key": "raw_c2280_reference",
        "edit_key": "raw_c2280_editable_copy",
        "source_key": "raw_mushroom_flver",
        "ratio_key": "raw_height_over_player_height",
        "bounds_name": "raw scene editable c2280 bounds",
        "label": (
            "Raw-game mushroom/player scene\n"
            "Blue locked: ER FC_M_0000 as imported from Elden Ring\n"
            "Green locked: DSR c2280 as imported from Dark Souls Remastered\n"
            "Orange editable: duplicate of raw DSR c2280, no Route A knobs\n"
            "Raw/player height ratio: {ratio:.3f}\n"
            "Edit orange when you want a clean source-shape target."
        ),
    },
    "adult": {
        "flver_parts": ("target", "mushroom-route-a-offline", "dsr", "dsr-loose-mushroom",
                        "c2270-chrbnd-dcx", "c2270.flver"),
        "stem": "mushroom_adult_raw_game_compare",
        "reference_collection": "02 DSR raw c2270 adult mushroom reference LOCKED",
        "edit_collection": "03 EDIT ME raw DSR c2270 adult copy",
        "edit_prefix": "EDIT_ME_ADULT_",
        "reference_key": "raw_c2270_adult_reference",
        "edit_key": "raw_c2270_adult_editable_copy",
        "source_key": "raw_adult_mushroom_flver",
        "ratio_key": "raw_adult_height_over_player_height",
        "bounds_name": "raw scene editable c2270 adult bounds",
        "label": (
            "Raw-game adult mushroom/player scene\n"
            "Blue locked: ER FC_M_0000 as imported from Elden Ring\n"
            "Green locked: DSR c2270 adult/parent mushroom as imported from DSR\n"
            "Orange editable: duplicate of raw DSR c2270 adult mushroom\n"
            "Adult/player height ratio: {ratio:.3f}\n"
            "Edit orange to loosely match the human reference before the adult route export."
        ),
    },
}


def parse_variant(argv: list[str]) -> str:
    args = argv[argv.index("--") + 1:] if "--" in argv else []
    if "--help" in argv[1:] or "-h" in argv[1:]:
        print(__doc__)
        sys.exit(0)
    if "--variant" not in args:
        return "child"
    variant = args[args.index("--variant") + 1]
    if variant not in VARIANTS:
        sys.exit(f"--variant must be one of {', '.join(VARIANTS)}, not {variant!r}")
    return variant


def lock_objects(objects) -> None:
    for obj in objects:
        obj.hide_select = True


def duplicate_collection_objects(base, objects, collection_name: str, prefix: str):
    collection = base.make_collection(collection_name)
    object_map = {}
    duplicates = []
    for obj in objects:
        duplicate = obj.copy()
        if obj.data is not None:
            duplicate.data = obj.data.copy()
        duplicate.name = f"{prefix}{obj.name}"
        object_map[obj] = duplicate
        duplicates.append(duplicate)
        collection.objects.link(duplicate)
    for source, duplicate in object_map.items():
        if source.parent in object_map:
            duplicate.parent = object_map[source.parent]
    return duplicates


def main() -> None:
    variant = VARIANTS[parse_variant(sys.argv)]
    sys.path.insert(0, str(SCRIPT_DIR))
    import create_mushroom_blender_compare as base  # noqa: E402

    parts = variant["flver_parts"]
    mushroom_flver = base.RAW_MUSHROOM_FLVER if parts is None else base.REPO_ROOT.joinpath(*parts)
    blend_path = base.OUT_DIR / f"{variant['stem']}.blend"
    metrics_path = base.OUT_DIR / f"{variant['stem']}.metrics.json"
    base.LOG_PATH = base.OUT_DIR / f"{variant['stem']}.log"
    base.prepare_dirs()
    base.require_path(mushroom_flver)
    base.require_path(base.PLAYER_FLVER)

    base.enable_soulstruct()
    base.clear_scene()
    base.make_collection(base.BBOX_COLLECTION)

    player_objects = base.import_flver(
        base.PLAYER_FLVER, "ELDEN_RING", PLAYER_COLLECTION, base.COLOR_PLAYER
    )
    raw_reference_objects = base.import_flver(
        mushroom_flver, "DARK_SOULS_DSR", variant["reference_collection"], base.COLOR_RAW
    )
    raw_edit_objects = duplicate_collection_objects(
        base, raw_reference_objects, variant["edit_collection"], variant["edit_prefix"]
    )

    lock_objects(player_objects)
    lock_objects(raw_reference_objects)
    base.color_mesh_objects(raw_edit_objects, COLOR_EDITABLE_RAW, display_type="TEXTURED")

    metrics = {
        "player_fc_m_0000_raw": base.bbox_metrics(player_objects),
        variant["reference_key"]: base.bbox_metrics(raw_reference_objects),
        variant["edit_key"]: base.bbox_metrics(raw_edit_objects),
        "sources": {
            "player_flver": str(base.PLAYER_FLVER),
            variant["source_key"]: str(mushroom_flver),
        },
    }
    player_height = metrics["player_fc_m_0000_raw"]["dims"][2]
    raw_height = metrics[variant["reference_key"]]["dims"][2]
    metrics["ratios"] = {
        variant["ratio_key"]: raw_height / player_height if player_height else None,
    }

    base.add_bbox(
        "raw scene player FC_M_0000 bounds",
        metrics["player_fc_m_0000_raw"],
        base.COLOR_PLAYER_BOUNDS,
    )
    base.add_bbox(variant["bounds_name"], metrics[variant["edit_key"]], base.COLOR_MUSHROOM_BOUNDS)
    base.add_label(variant["label"].format(ratio=metrics["ratios"][variant["ratio_key"]]),
                   (0.0, -1.3, 1.8))

    base.bpy.context.scene.unit_settings.system = "METRIC"
    base.bpy.context.scene.render.engine = "BLENDER_EEVEE_NEXT"
    base.bpy.ops.wm.save_as_mainfile(filepath=str(blend_path))
    metrics_path.write_text(json.dumps(metrics, indent=2), encoding="utf-8")
    base.log(f"blend={blend_path}")
    base.log(f"metrics={metrics_path}")
    base.bpy.ops.wm.quit_blender()


if __name__ == "__main__":
    main()
