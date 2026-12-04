#!/usr/bin/env python3
"""Every R3 weapon board as one HTML page, read out of the generated Rust, no game needed.

    python3 scripts/er-r3-boards-page.py --out <dir>/r3-boards.html
    python3 scripts/er-mechanics-page-server.py <dir>      # then http://127.0.0.1:3000/r3-boards.html
    python3 scripts/er-r3-boards-page.py --selftest

It reads `crates/er-r3-view/src/weapon_boards.rs` (what the DLL draws), not the mechanics scripts,
so the page shows exactly the boards that ship. Names and classes come from the same
`weapon_list()` the generator uses.
"""
from __future__ import annotations

import argparse
import ast
import html
import importlib.util
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BOARDS_RS = ROOT / "crates" / "er-r3-view" / "src" / "weapon_boards.rs"
STRUCTS = ("Board", "Line", "Gear")


def rust_to_python(src: str) -> str:
    """The `WEAPON_BOARDS` slice body as a Python literal: structs become dicts, `&[` a list."""
    out, i, n = [], 0, len(src)
    while i < n:
        c = src[i]
        if c == '"':
            j = i + 1
            while src[j] != '"':
                j += 2 if src[j] == "\\" else 1
            lit = src[i:j + 1]
            # Rust's `\u{XXXX}` is Python's `\U000XXXXX`.
            lit = re.sub(r"\\u\{([0-9a-fA-F]+)\}", lambda m: "\\U%08x" % int(m.group(1), 16), lit)
            out.append(lit)
            i = j + 1
            continue
        m = re.compile(r"(%s)\s*\{" % "|".join(STRUCTS)).match(src, i)
        if m:
            out.append("{")
            i = m.end()
            continue
        m = re.compile(r"([a-z_][a-z0-9_]*)\s*:(?!:)").match(src, i)
        if m and (not out or not out[-1][-1:].isalnum()):
            out.append(repr(m.group(1)) + ":")
            i = m.end()
            continue
        if src.startswith("&[", i):
            out.append("[")
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def load_boards(path: Path = BOARDS_RS) -> list[tuple[int, dict]]:
    text = path.read_text(encoding="utf-8")
    start = text.index("WEAPON_BOARDS")
    body = text[text.index("= &[", start) + 2:text.rindex("];") + 1]
    return [(wid, board) for wid, board in ast.literal_eval(rust_to_python(body))]


def weapon_names() -> dict[int, tuple[str, str]]:
    spec = importlib.util.spec_from_file_location("gen_r3", ROOT / "scripts" / "gen-r3-weapon-boards.py")
    gen = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(gen)
    keep, skipped = gen.weapon_list()
    names = {wid: (nm, cls) for wid, nm, _row, cls in keep}
    names.update({wid: (nm, "") for wid, nm, _why in skipped})
    return names


def esc(s: str) -> str:
    return html.escape(s)


def section(title: str, intro: str, lines: list[dict]) -> str:
    rows = "".join(f"<tr><th>{esc(l['key'])}</th><td>{esc(l['text'])}</td></tr>" for l in lines)
    intro_p = f"<p>{esc(intro)}</p>" if intro else ""
    return f"<h3>{esc(title)}</h3>{intro_p}<table>{rows}</table>" if (intro or lines) else ""


def render(boards: list[tuple[int, dict]], names: dict[int, tuple[str, str]]) -> str:
    entries, toc = [], []
    order = sorted(boards, key=lambda wb: (names.get(wb[0], ("", ""))[1], names.get(wb[0], (str(wb[0]), ""))[0]))
    for wid, b in order:
        nm, cls = names.get(wid, (str(wid), ""))
        anchor = f"w{wid}"
        toc.append(f'<a href="#{anchor}">{esc(nm)}</a>')
        gear = "".join(f"<tr><th>{esc(g['name'])}</th><td>{esc(g['text'])}</td></tr>" for g in b["gear"])
        entries.append(
            f'<section id="{anchor}" data-name="{esc(nm.lower())}"><h2>{esc(nm)} '
            f'<small>{esc(cls)} &middot; {wid}</small></h2>'
            + section("What makes it unique", b["unique_intro"], b["unique"])
            + section(b["infusions_heading"], b["infusions_intro"], b["infusions"])
            + section("Speed", "", b["speed"])
            + section("Parry", b["parry_intro"], b["parry"])
            + (f"<h3>Gear</h3><table>{gear}</table>" if gear else "")
            + "</section>")
    return f"""<!doctype html><meta charset="utf-8"><title>R3 weapon boards</title>
<style>
body{{font:14px/1.4 system-ui,sans-serif;margin:16px;max-width:1100px;background:#fff;color:#111}}
@media (prefers-color-scheme:dark){{body{{background:#161616;color:#ddd}}a{{color:#8ab4f8}}}}
section{{border-top:1px solid #8884;padding:8px 0}} h2 small{{font-weight:normal;opacity:.6}}
table{{border-collapse:collapse}} th{{text-align:left;vertical-align:top;padding:2px 12px 2px 0;white-space:nowrap}}
td{{padding:2px 0}} #q{{position:sticky;top:0;width:100%;padding:6px;font-size:16px}}
details{{margin:8px 0}} details a{{margin-right:10px}}
</style>
<input id="q" placeholder="filter by weapon name" autofocus>
<details><summary>{len(boards)} weapons</summary>{''.join(toc)}</details>
{''.join(entries)}
<script>
document.getElementById('q').addEventListener('input',function(e){{var q=e.target.value.toLowerCase();
document.querySelectorAll('section').forEach(function(s){{s.style.display=s.dataset.name.includes(q)?'':'none'}})}});
</script>
"""


def selftest() -> None:
    sample = ('&[ (110000, Board { unique_intro: "a \\"q\\" b: c", unique: &[Line { key: "0.40 m", text: "x\\u{2014}y" }], '
              'infusions_heading: "Top", infusions_intro: "", infusions: &[], speed: &[], parry_intro: "", '
              'parry: &[], gear: &[Gear { icon_id: 7, name: "Ring", text: "t" }] }), ]')
    (wid, b), = ast.literal_eval(rust_to_python(sample))
    assert wid == 110000, wid
    assert b["unique_intro"] == 'a "q" b: c', b["unique_intro"]
    assert b["unique"][0]["text"] == "x\u2014y", b["unique"]
    assert b["gear"][0]["icon_id"] == 7
    page = render([(wid, b)], {110000: ("Unarmed", "Fist")})
    assert "Unarmed" in page and "a &quot;q&quot; b: c" in page
    real = load_boards()
    assert real and all(set(b) >= {"unique", "speed", "gear"} for _, b in real), "real boards did not parse"
    print(f"selftest ok: {len(real)} boards parse")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, help="HTML file to write")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args()
    if a.selftest:
        selftest()
        return 0
    if not a.out:
        ap.error("--out is required")
    boards = load_boards()
    a.out.parent.mkdir(parents=True, exist_ok=True)
    a.out.write_text(render(boards, weapon_names()), encoding="utf-8")
    print(f"wrote {a.out}: {len(boards)} boards")
    return 0


if __name__ == "__main__":
    sys.exit(main())
