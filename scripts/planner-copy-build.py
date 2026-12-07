#!/usr/bin/env python3
"""Copy a build planner build into a new short link, optionally changing its accessory colour.

    python3 scripts/planner-copy-build.py <build id> [--accessories-colour R,G,B]

Reads the build anonymously (`GET /inventories/<id>`) and stores the copy under the mod's own
anonymous planner session -- the file er-build-import-runtime's upload path keeps in the game
directory (er-build-planner-session.json) -- so it gets a fresh `?b=` link that whoever opens it
can save into their own account. Prints the link and what the planner reads back. The API calls
are scripts/planner_api.py's.
"""

from __future__ import annotations

import argparse
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import planner_api  # noqa: E402


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("build", help="the build id, the part after ?b=")
    ap.add_argument("--accessories-colour", help="R,G,B for sliders.sliders.accessoriesColour")
    args = ap.parse_args()

    # An HTTP error here propagates as a traceback, as it did before the API calls moved.
    doc = planner_api.request(f"{planner_api.API}/{args.build}", exit_on_http_error=False)
    for key in planner_api.SERVER_FIELDS:
        doc.pop(key, None)
    if args.accessories_colour:
        colour = [int(v) for v in args.accessories_colour.split(",")]
        if len(colour) != 3 or not all(0 <= v <= 255 for v in colour):
            ap.error("--accessories-colour takes three values 0..255")
        doc["sliders"]["sliders"]["accessoriesColour"] = colour

    stored = planner_api.upload(doc, planner_api.stored_session(), exit_on_http_error=False)
    new_id = stored.get("id")
    if not new_id:
        print(f"upload refused: {stored}", file=sys.stderr)
        return 1
    back = planner_api.request(f"{planner_api.API}/{new_id}", exit_on_http_error=False)
    print(f"{back['name']}  {planner_api.PLANNER}{new_id}  accessoriesColour={back['sliders']['sliders'].get('accessoriesColour')}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
