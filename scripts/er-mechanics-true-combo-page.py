#!/usr/bin/env python3
"""The true-combo table as one HTML page: every row, filtered and sorted in the browser.

    python3 scripts/er-mechanics-true-combo-page.py DIR --out <file.html>
    python3 scripts/er-mechanics-true-combo-page.py table.jsonl[.gz] --out <file.html>
    python3 scripts/er-mechanics-true-combo-page.py DIR --verdicts true,tie --out <file.html>
    python3 scripts/er-mechanics-true-combo-page.py --selftest

The input is what `er-mechanics-true-combo-sweep.py` writes: a `--full DIR` (its `meta.json` and
`w<id>.jsonl.gz` files) or a table file of JSON lines (`--table WEAPON --json`, or a sweep's stdout).
Several inputs are read in order. Rows are read by column and nothing here names the set of row
kinds or columns: a kind or column the sweep adds later shows up in the kind filter and in each
row's detail without a change to this file.

The page is self-contained. The rows go in as one gzip'd, base64'd JSON object holding, for each
column, its distinct values and one index per row into them (`encode`). The browser unpacks it with
its own `DecompressionStream` and filters, sorts and pages the index arrays, rendering one page of
rows at a time, so a table of 100,000 rows stays quick. The filters (weapon text, kind, grip, buff,
moveset, off-hand weapon, victim poise, verdict, robust), the sort, what a line is (`show`: one per
weapon's link, the default, which folds the rows that differ only in off-hand, victim poise or string;
one per link across weapons; every row) and the grouping (weapon, animation set, none) live in the
URL's hash, so the page server's hot reload (`er-mechanics-page-server.py`) keeps them.

User, 2026-12-03: "A user cannot clearly tell how the first row and the second row are different aside
from the prime and they don't know what causes the difference". So the page works out each row's
`margin` (escape - gap, the frames it is true by; `derive`, in the browser, not in the payload or
the db), names the hand in the weapon cell, writes a primed step's press beside it ("L1'' (3rd)"),
highlights the cells of a line that differ from the line above it in its group (`differ`), and
explains each column and chip on hover (`HEAD`, `KIND`, `PRIOR`, `VIA_TIP`, `POISE_TIP`, each cited
to the sweep code it describes).

Each row gets `anim_set` (its weapon's EquipParamWeapon wepmotionCategory and spAtkcategory, read
from the installed regulation: `anim_sets_of_regulation`), `link_id` (its link's signature,
`SIGNATURE_COLUMNS`) and `link_weapons` (how many weapons have that link). `--sqlite` adds table
`link_groups` (one row per link, its weapons), table `anim_sets`, and views `links` / `true_links`
(one row per weapon's link with its off-hands, poise ranges and strings). `--sharing` prints how
many weapons share the true links instead of writing anything.

`--verdicts` keeps only rows of those verdicts in the page (all by default). The page's own verdict
filter starts at `true`.

`--selftest` builds a page from synthetic rows, then runs the page's own filter, sort and render code
under node on the page's own payload (skipped, and said so, without node).
"""
from __future__ import annotations

import argparse
import array
import base64
import datetime
import gzip
import hashlib
import html
import importlib.util
import io
import json
import os
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def _files_of(src: Path) -> tuple[list[Path], dict | None]:
    """The row files of one input and the `meta.json` of a `--full` directory (None for a file)."""
    src = Path(src)
    if src.is_dir():
        meta_p = src / "meta.json"
        meta = json.loads(meta_p.read_text()) if meta_p.exists() else None
        files = sorted(src.glob("w*.jsonl.gz"), key=lambda p: int(re.sub(r"\D", "", p.name) or 0))
        if not files:
            raise SystemExit(f"{src}: no w<id>.jsonl.gz files (not a --full directory)")
        return files, meta
    return [src], None


def iter_rows(files: list[Path]):
    """The rows of the files, one at a time: a sweep of 6 million rows does not fit in memory as dicts."""
    for f in files:
        opener = gzip.open if f.suffix == ".gz" else open
        with opener(f, "rt", encoding="utf-8") as fh:
            for n, line in enumerate(fh, 1):
                line = line.strip()
                if not line:
                    continue
                r = json.loads(line)
                if not isinstance(r, dict):
                    raise SystemExit(f"{f}:{n}: a row is a JSON object, got {type(r).__name__}")
                yield r



def read_rows(src: Path) -> tuple[list[dict], dict | None]:
    """The rows of one input and the `meta.json` of a `--full` directory (None for a file)."""
    files, meta = _files_of(src)
    return list(iter_rows(files)), meta


def _key(v):
    """A dictionary key for value `v` that keeps 1, 1.0 and True apart."""
    if v is None or isinstance(v, (str, int, float, bool)):
        return (type(v).__name__, v)
    return ("json", json.dumps(v, sort_keys=True, separators=(",", ":"), default=str))


class Encoder:
    """The rows by column, fed one row at a time: the columns in order of first appearance, each
    column's distinct values (`dicts`), and per column one entry per row (`idx`): 0 when the row has
    no such column, else 1 + the value's place in the column's dictionary. Each index array is the
    narrowest unsigned type its dictionary allows (1, 2 or 4 bytes), widened as the dictionary grows."""

    WIDTHS = (("B", 0xFF), ("H", 0xFFFF), ("I", 0xFFFFFFFF))

    def __init__(self):
        self.n, self.columns, self.col, self.dicts, self.keys, self.idx = 0, [], {}, [], [], []

    def _column(self, c: str, rows: int) -> int:
        self.col[c] = len(self.columns)
        self.columns.append(c)
        self.dicts.append([])
        self.keys.append({})
        self.idx.append(array.array("B", bytes(rows)))
        return self.col[c]

    def _put(self, j: int, v):
        k = _key(v)
        keys = self.keys[j]
        i = keys.get(k)
        if i is None:
            dic = self.dicts[j]
            i = keys[k] = len(dic) + 1
            dic.append(json.loads(k[1]) if k[0] == "json" else v)
            a = self.idx[j]
            for code, top in self.WIDTHS:
                if i <= top:
                    break
            if code != a.typecode:
                self.idx[j] = array.array(code, a)
        self.idx[j].append(i)

    def add(self, r: dict):
        for c in r:
            if c not in self.col:
                self._column(c, self.n)
        for j, c in enumerate(self.columns):
            if c not in r:
                self.idx[j].append(0)
                continue
            self._put(j, r[c])
        self.n += 1

    def add_column(self, c: str, values):
        """Column `c` after the rows are in, one value per row in row order (None: the row has no
        such column), for a value known only once every row has been read (`link_weapons`)."""
        if c in self.col:
            raise ValueError(f"column {c} is already in the table")
        j = self._column(c, 0)
        got = 0
        for v in values:
            if v is None:
                self.idx[j].append(0)
            else:
                self._put(j, v)
            got += 1
        if got != self.n:
            raise ValueError(f"column {c}: {got} values for {self.n} rows")

    def result(self) -> dict:
        return {"n": self.n, "columns": self.columns, "dicts": self.dicts, "idx": self.idx}


def encode(rows) -> dict:
    """{n, columns, dicts, idx} of the rows (see `Encoder`)."""
    e = Encoder()
    for r in rows:
        e.add(r)
    return e.result()


# The longest string V8 (Chrome, node) can make: String::kMaxLength on 64-bit, 2**29 - 24 UTF-16
# units. The full sweep's table as one JSON text was 641,398,915 characters, so `Response.text()`
# could not hold it and the page said "Unexpected end of JSON input". Since then only the header (the
# column names and their distinct values) is text; the per-row indices are binary arrays.
MAX_JS_STRING = 2 ** 29 - 24
MAGIC = b"TCB1"


def pack(enc: dict) -> str:
    """The encoding as base64 of gzip of: `MAGIC`, the header's byte length (`uint32`, little-endian), the header
    (UTF-8 JSON: n, columns, dicts, and each index array's width and byte offset from the first
    4-aligned byte after the header), then the index arrays, little-endian, each aligned to its width."""
    widths = [a.itemsize for a in enc["idx"]]
    offsets, at = [], 0
    for w in widths:
        at = -(-at // w) * w
        offsets.append(at)
        at += w * enc["n"]
    head = json.dumps({"n": enc["n"], "columns": enc["columns"], "dicts": enc["dicts"], "width": widths, "offset": offsets},
                      separators=(",", ":"), default=str)
    units = len(head.encode("utf-16-le")) // 2
    if units > MAX_JS_STRING:
        raise SystemExit(f"the page's header text is {units} characters, over the browser's string limit of "
                         f"{MAX_JS_STRING}: too many distinct values; filter the rows (--verdicts) or use --sqlite")
    hb = head.encode("utf-8")
    buf = io.BytesIO()
    with gzip.GzipFile(fileobj=buf, mode="wb", compresslevel=6, mtime=0) as gz:
        gz.write(MAGIC + struct.pack("<I", len(hb)) + hb)
        gz.write(bytes(-(8 + len(hb)) % 4))
        pos = 0
        for a, off in zip(enc["idx"], offsets):
            gz.write(bytes(off - pos))
            if sys.byteorder != "little":
                a = array.array(a.typecode, a)
                a.byteswap()
            gz.write(memoryview(a).cast("B"))
            pos = off + a.itemsize * enc["n"]
    return base64.b64encode(buf.getvalue()).decode()


def unpack_parts(b64: str) -> tuple[str, dict]:
    """(header text, decoded payload) of a page payload; `idx` back as lists of 0 / 1 + index."""
    raw = gzip.decompress(base64.b64decode(b64))
    if raw[:4] != MAGIC:
        raise ValueError("payload does not start with " + MAGIC.decode())
    hlen = struct.unpack("<I", raw[4:8])[0]
    text = raw[8:8 + hlen].decode("utf-8")
    d = json.loads(text)
    base = -(-(8 + hlen) // 4) * 4
    idx = []
    for w, off in zip(d.pop("width"), d.pop("offset")):
        a = array.array({1: "B", 2: "H", 4: "I"}[w])
        a.frombytes(raw[base + off:base + off + w * d["n"]])
        if sys.byteorder != "little":
            a.byteswap()
        idx.append(a.tolist())
    d["idx"] = idx
    return text, d


def unpack(b64: str):
    return unpack_parts(b64)[1]


def payload_of(page: str) -> str:
    m = re.search(r'<script type="application/octet-stream" id="tc-data">([^<]*)</script>', page)
    if not m:
        raise ValueError("no tc-data payload in the page")
    return m.group(1)


# ----------------------------------------------------------------------------- the page's code
#
# `CORE_JS` holds everything that does not touch the document: unpacking, labels, facets, the
# filter, the sort, the weapon groups and each row's cells and detail as HTML text. The selftest
# runs it under node on the page's own payload. `UI_JS` builds the controls and draws a page of rows.

CORE_JS = r"""
"use strict";
const TC = (() => {
  const esc = s => String(s).replace(/[&<>"']/g, c => ({"&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;"}[c]));
  // The payload (see `pack`): only the header is text, so no string grows with the row count past
  // the engine's string limit; the index arrays are views on the unpacked buffer, not copies.
  async function decode(b64) {
    const bin = atob(b64.trim());
    const u = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) u[i] = bin.charCodeAt(i);
    const s = new Blob([u]).stream().pipeThrough(new DecompressionStream("gzip"));
    const buf = await new Response(s).arrayBuffer();
    const b = new Uint8Array(buf);
    if (String.fromCharCode(b[0], b[1], b[2], b[3]) !== "TCB1") throw new Error("the payload is not a TCB1 table");
    const hlen = new DataView(buf).getUint32(4, true);
    const d = JSON.parse(new TextDecoder().decode(b.subarray(8, 8 + hlen)));
    const base = Math.ceil((8 + hlen) / 4) * 4;
    const T = {1: Uint8Array, 2: Uint16Array, 4: Uint32Array};
    d.idx = d.columns.map((_, j) => new T[d.width[j]](buf, base + d.offset[j], d.n));
    d.col = {};
    d.columns.forEach((c, j) => { d.col[c] = j; });
    d.ranks = {};
    return derive(d);
  }
  // Columns the page works out from the payload's own, appended to d like any column (so they
  // sort, range and list in the detail) and named in d.derived (so a check of the rows as written
  // leaves them out). `margin`: escape - gap, the frames a link is true by (FA.judge,
  // er-mechanics-frame-advantage.py 417-429: true when gap < escape, tie when equal); absent when
  // escape is 0 or missing, which FA.judge reads as "nothing locked him" (line 423), not as a
  // margin. Rounded to 0.1 frame, the precision the sweep writes gap and escape in.
  function derive(d) {
    d.derived = [];
    const jg = d.col.gap, je = d.col.escape;
    if (d.col.margin !== undefined || jg === undefined || je === undefined) return d;
    const G = d.idx[jg], E = d.idx[je], gd = d.dicts[jg], ed = d.dicts[je];
    const dict = [], at = new Map(), pair = new Map(), out = new Uint32Array(d.n);
    for (let i = 0; i < d.n; i++) {
      const pk = G[i] * 4294967296 + E[i];
      let k = pair.get(pk);
      if (k === undefined) {
        const g = G[i] ? gd[G[i] - 1] : undefined, e = E[i] ? ed[E[i] - 1] : undefined;
        k = 0;
        if (typeof g === "number" && typeof e === "number" && e) {
          const m = Math.round((e - g) * 10) / 10;
          k = at.get(m);
          if (k === undefined) { dict.push(m); k = dict.length; at.set(m, k); }
        }
        pair.set(pk, k);
      }
      out[i] = k;
    }
    d.col.margin = d.columns.length;
    d.columns.push("margin");
    d.dicts.push(dict);
    d.idx.push(out);
    d.derived.push("margin");
    return d;
  }
  // The value of column c in row i; undefined when the row (or the whole table) has no such column.
  // An index entry is 0 for an absent value, else 1 + the value's place in the column's dictionary.
  function val(d, c, i) {
    const j = d.col[c];
    if (j === undefined) return undefined;
    const k = d.idx[j][i];
    return k === 0 ? undefined : d.dicts[j][k - 1];
  }
  function fmt(v) {
    if (v === undefined) return "";
    if (v === null) return "-";
    if (typeof v === "number") return String(Math.round(v * 100) / 100);
    if (typeof v === "object") return JSON.stringify(v);
    return String(v);
  }
  function poiseRanges(v) {
    if (!Array.isArray(v) || !v.length) return null;
    if (Array.isArray(v[0])) return v;
    return [v];
  }
  const LABEL = {
    buff: v => v === undefined ? "(absent)" : v === null ? "none" : (Array.isArray(v.skills) && v.skills.length ? v.skills.join(" / ") : JSON.stringify(v)),
    offhand: v => v === undefined ? "(absent)" : v === null ? "none (same weapon)" : String(v),
    verdict: v => v === "no" ? "not true" : fmt(v),
    poise: v => { const r = poiseRanges(v); return r ? r.map(([lo, hi]) => hi == null ? `${fmt(lo)}+` : `${fmt(lo)}-${fmt(hi)}`).join(", ") : "-"; },
  };
  const label = (c, v) => (LABEL[c] || (x => x === undefined ? "(absent)" : x === null ? "none" : fmt(x)))(v);
  // A facet: the distinct labels of column c with their row counts, the dictionary entries that
  // share a label merged.
  function facet(d, c) {
    const j = d.col[c], n = d.n;
    const by = new Map();
    const add = (lab, cnt) => by.set(lab, (by.get(lab) || 0) + cnt);
    if (j === undefined) { add(label(c, undefined), n); }
    else {
      const dict = d.dicts[j], cnt = new Int32Array(dict.length + 1), a = d.idx[j];
      for (let i = 0; i < n; i++) cnt[a[i]]++;
      if (cnt[0]) add(label(c, undefined), cnt[0]);
      dict.forEach((v, k) => { if (cnt[k + 1]) add(label(c, v), cnt[k + 1]); });
    }
    return [...by.entries()].map(([lab, count]) => ({label: lab, count}))
      .sort((x, y) => y.count - x.count || x.label.localeCompare(y.label));
  }
  // mask[k + 1] says whether dictionary entry k of column c passes; mask[0] is the absent value.
  function mask(d, c, ok) {
    const j = d.col[c];
    if (j === undefined) return {a: null, m: Uint8Array.of(ok(undefined) ? 1 : 0)};
    const dict = d.dicts[j], m = new Uint8Array(dict.length + 1);
    m[0] = ok(undefined) ? 1 : 0;
    dict.forEach((v, k) => { m[k + 1] = ok(v) ? 1 : 0; });
    return {a: d.idx[j], m};
  }
  const num = s => (s === "" || s == null || isNaN(+s)) ? null : +s;
  const SETS = ["kind", "grip", "buff", "moveset", "prior_hits", "verdict"];
  // What a table line is (`st.view`) and what the header lines group (`st.group`). "link": one line
  // per weapon's link (WLINK), whose rows differ only in off-hand, victim poise and the string or
  // moveset around it; "shared": one line per distinct link (`link_id`, the same signature on every
  // weapon listed); "rows": every row. A hash from before the views held group true / false.
  const VIEWS = {link: "one per weapon's link", shared: "one per link, across weapons", rows: "every row"};
  const GROUPS = {weapon: "weapon", anim: "animation set", none: "none"};
  const GROUP_COLS = {weapon: ["weapon", "weapon_id"], anim: ["anim_set"], none: []};
  const GROUP_LABEL = {weapon: "weapon", anim: "anim_set"};
  // `prior_hits` keeps a link's "own hits" rows (the earlier steps of its string missed) apart from
  // its "landed" / "held" rows (they all hit), whose verdicts differ (sweep `string_link_rows`).
  const WLINK = ["weapon_id", "weapon", "grip", "kind", "from", "to", "via", "buff", "prior_hits"];
  function mode(st) {
    const view = VIEWS[st.view] ? st.view : "link";
    let group = st.group === true ? "weapon" : (st.group === false || st.group == null) ? "none" : GROUPS[st.group] ? st.group : "weapon";
    // A shared line spans weapons, so it has no weapon to head it.
    if (view === "shared" && group === "weapon") group = "none";
    return {view, group};
  }
  // The row indices passing state st, in table order. A set filter that is null (every box ticked)
  // or empty (every box unticked) does not filter: no ticked value is not "no row".
  function filter(d, st) {
    const tests = [];
    for (const c of SETS) {
      const sel = st[c];
      if (sel == null || !sel.length) continue;
      const s = new Set(sel);
      tests.push(mask(d, c, v => s.has(label(c, v))));
    }
    const q = (st.q || "").trim().toLowerCase();
    if (q) tests.push(mask(d, "weapon", v => v != null && String(v).toLowerCase().includes(q)));
    if (st.offhand) tests.push(mask(d, "offhand", v => label("offhand", v) === st.offhand));
    const lo = num(st.pmin), hi = num(st.pmax);
    if (lo !== null || hi !== null) {
      tests.push(mask(d, "poise", v => {
        const r = poiseRanges(v);
        return !!r && r.some(([a, b]) => (hi === null || a <= hi) && (lo === null || b == null || b >= lo));
      }));
    }
    if (st.robust === "yes") tests.push(mask(d, "robust", v => v === true));
    if (st.robust === "no") tests.push(mask(d, "robust", v => v !== true));
    const out = new Int32Array(d.n);
    let m = 0;
    rows: for (let i = 0; i < d.n; i++) {
      for (const t of tests) if (!t.m[t.a ? t.a[i] : 0]) continue rows;
      out[m++] = i;
    }
    return out.slice(0, m);
  }
  function cmp(a, b) {
    const na = a == null, nb = b == null;
    if (na || nb) return na === nb ? 0 : na ? 1 : -1;
    if (typeof a === "number" && typeof b === "number") return a - b;
    if (typeof a === "boolean" && typeof b === "boolean") return (b ? 1 : 0) - (a ? 1 : 0);
    const ra = poiseRanges(a), rb = poiseRanges(b);
    if (ra && rb && typeof ra[0][0] === "number") return (ra[0][0] - rb[0][0]) || ((ra[0][1] ?? Infinity) - (rb[0][1] ?? Infinity));
    const sa = typeof a === "object" ? label("buff", a) : String(a), sb = typeof b === "object" ? label("buff", b) : String(b);
    return sa.localeCompare(sb, undefined, {numeric: true});
  }
  // rank[k + 1]: the sort position of dictionary entry k of column c; absent values last.
  function rank(d, c) {
    if (d.ranks[c]) return d.ranks[c];
    const j = d.col[c];
    if (j === undefined) return (d.ranks[c] = {a: null, r: Int32Array.of(0)});
    const dict = d.dicts[j], order = dict.map((_, k) => k).sort((x, y) => cmp(dict[x], dict[y]));
    const r = new Int32Array(dict.length + 1);
    order.forEach((k, p) => { r[k + 1] = p; });
    r[0] = dict.length;
    return (d.ranks[c] = {a: d.idx[j], r});
  }
  // The sortable columns of the table and the table columns each sorts by.
  const SORT = {weapon: ["weapon", "weapon_id"], grip: ["grip"], kind: ["kind"], link: ["string", "from", "to"],
                buff: ["buff"], moveset: ["moveset"], offhand: ["offhand"], poise: ["poise"], prior_hits: ["prior_hits"],
                via: ["via"], gap: ["gap"], escape: ["escape"], margin: ["margin"], verdict: ["verdict"], hitstop: ["hitstop"], robust: ["robust"],
                shared: ["link_weapons"], anim_set: ["anim_set"]};
  function sort(d, rows, st) {
    const keys = [];
    for (const c of GROUP_COLS[mode(st).group]) keys.push([rank(d, c), 1]);
    for (const c of SORT[st.sort] || [st.sort]) keys.push([rank(d, c), st.dir < 0 ? -1 : 1]);
    const out = Int32Array.from(rows);
    // A row without the column sorts last in either direction (a descending margin starts with the
    // widest true link, not with the rows that have no margin).
    out.sort((x, y) => {
      for (const [{a, r}, s] of keys) {
        const ix = a ? a[x] : 0, iy = a ? a[y] : 0;
        if (ix !== iy && (ix === 0 || iy === 0)) return ix === 0 ? 1 : -1;
        const dx = r[ix], dy = r[iy];
        if (dx !== dy) return (dx - dy) * s;
      }
      return x - y;
    });
    return out;
  }
  // {label of column c: {rows, true}} over the rows; for a column other than weapon also the
  // number of weapons under each label.
  function groups(d, rows, c = "weapon") {
    const g = new Map(), ws = new Map();
    for (const i of rows) {
      const w = fmt(val(d, c, i));
      const e = g.get(w) || {rows: 0, true: 0};
      e.rows++;
      if (val(d, "verdict", i) === "true") e.true++;
      g.set(w, e);
      if (c !== "weapon") { if (!ws.has(w)) ws.set(w, new Set()); ws.get(w).add(fmt(val(d, "weapon", i))); }
    }
    for (const [w, s] of ws) g.get(w).weapons = s.size;
    return g;
  }
  // A function giving each row the key of columns cols (their dictionary indices, as one number
  // while the product of the dictionary sizes is a safe integer, else as text).
  function keyFn(d, cols) {
    const arrs = cols.map(c => d.col[c] === undefined ? null : d.idx[d.col[c]]);
    const sizes = cols.map(c => d.col[c] === undefined ? 1 : d.dicts[d.col[c]].length + 1);
    if (sizes.reduce((a, b) => a * b, 1) < Number.MAX_SAFE_INTEGER) {
      return i => { let k = 0; for (let j = 0; j < arrs.length; j++) k = k * sizes[j] + (arrs[j] ? arrs[j][i] : 0); return k; };
    }
    return i => arrs.map(a => a ? a[i] : 0).join(",");
  }
  // The table lines of `mode(st).view` over the sorted rows: null for "rows", else {view, rows:
  // the first row of each line in sort order, members(i): every row of the line row i heads}.
  // "shared" keys on link_id (and the animation set when grouping by it); a row without one stays
  // its own line.
  function collapse(d, rows, st) {
    const {view, group} = mode(st);
    if (view === "rows") return null;
    let key;
    if (view === "link") key = keyFn(d, WLINK);
    else {
      const jl = d.col.link_id;
      if (jl === undefined) return null;
      const L = d.idx[jl], k2 = group === "anim" ? keyFn(d, ["anim_set", "link_id"]) : null;
      key = i => L[i] === 0 ? -(i + 1) : (k2 ? k2(i) : L[i]);
    }
    const slot = new Map(), head = [], tail = [], next = new Int32Array(rows.length).fill(-1);
    for (let p = 0; p < rows.length; p++) {
      const k = key(rows[p]);
      const g = slot.get(k);
      if (g === undefined) { slot.set(k, head.length); head.push(p); tail.push(p); }
      else { next[tail[g]] = p; tail[g] = p; }
    }
    const groupOf = new Map();
    head.forEach((p, g) => groupOf.set(rows[p], g));
    const members = i => {
      const g = groupOf.get(i);
      if (g === undefined) return [i];
      const out = [];
      for (let p = head[g]; p >= 0; p = next[p]) out.push(rows[p]);
      return out;
    };
    return {view, rows: Int32Array.from(head, p => rows[p]), members};
  }
  // A row's string and moveset as one label (the SQLite views' `contexts` write the same).
  function context(d, i) {
    const s = val(d, "string", i), m = val(d, "moveset", i);
    const t = ((s != null ? fmt(s) : "") + (m != null && m !== "plain" ? ` [${fmt(m)}]` : "")).trim();
    return t || "(none)";
  }
  // What the rows of one line hold: the distinct weapons, off-hands, poise ranges and contexts, the
  // gap / escape / hitstop / link_weapons ranges, the verdict counts and how many are robust.
  function summarize(d, members) {
    const uniq = f => [...new Set(members.map(f))];
    const range = c => {
      let lo = null, hi = null;
      for (const i of members) { const v = val(d, c, i); if (typeof v === "number") { lo = lo === null || v < lo ? v : lo; hi = hi === null || v > hi ? v : hi; } }
      return lo === null ? null : [lo, hi];
    };
    const verdicts = {};
    let robust = 0;
    for (const i of members) {
      const v = label("verdict", val(d, "verdict", i));
      verdicts[v] = (verdicts[v] || 0) + 1;
      if (val(d, "robust", i) === true) robust++;
    }
    return {n: members.length, weapons: uniq(i => fmt(val(d, "weapon", i))), offhands: uniq(i => label("offhand", val(d, "offhand", i))),
            poise: uniq(i => label("poise", val(d, "poise", i))), contexts: uniq(i => context(d, i)),
            gap: range("gap"), escape: range("escape"), margin: range("margin"), hitstop: range("hitstop"),
            shared: range("link_weapons"), verdicts, robust};
  }
  const rng = r => r == null ? "" : r[0] === r[1] ? fmt(r[0]) : `${fmt(r[0])}&ndash;${fmt(r[1])}`;
  // A margin with its sign: "+2" is true by 2 frames, "0" a tie, "-3" out of reach by 3.
  const sgn = x => x == null ? "" : x > 0 ? "+" + fmt(x) : fmt(x);
  const srng = r => r == null ? "" : r[0] === r[1] ? sgn(r[0]) : `${sgn(r[0])}&ndash;${sgn(r[1])}`;
  const chip = (t, title, cls) => `<span class="chip${cls ? " " + cls : ""}" title="${esc(title)}">${esc(t)}</span>`;
  // A string's n-th attack is its button with n - 1 primes (the page's Python `primed`); the words
  // beside it say which press of its string it is, so "L1''" reads "L1'' (3rd)". A bare button (the
  // first press) is left as it is.
  const ORD = n => n + ((n % 100 >= 11 && n % 100 <= 13) ? "th" : ({1: "st", 2: "nd", 3: "rd"}[n % 10] || "th"));
  const steps = s => String(s).replace(/\b(R1|R2|L1)('+)/g, (m, b, p) => `${b}${p} (${ORD(p.length + 1)})`);
  // The hand the row's weapon is in, by its grip (er-mechanics-true-combo-sweep.py, the worktree
  // copy of 2026-12-03): `base_columns` (lines 1411-1417) writes the grip the weapon's own table is
  // run in, "one" (right hand, one-handed; a cross row's right weapon, line 1554, and a powerstance
  // row's, line 1212, are "one" too) or "both" (two-handed); `offhand_rows` writes "left" for the
  // off-hand's own L1 -> next L1 rows, whose weapon is the left one (lines 1313, 1567-1573).
  const HAND = {one: "right hand", both: "two-handed", left: "left hand"};
  // What each kind of link is, in game words (the sweep's module docstring, lines 7-64).
  const KIND = {
    chain: "The next attack of the same string straight out of this one: R1 into R1', a jump R1 into R1', R2 into R2'",
    substart: "R1' out of an R2 or a movement attack, through the short SubStart lead-in clip the game plays first",
    route: "Any other R1 or R2 the attack allows: the last R1 into R1 again, R1 into R2, R2' into R2, a charged R2 into R2' and the like",
    guard_counter: "Out of the guard counter, which needs a blocked hit first",
    both_l1: "Into or out of a two-handed L1 of a weapon with its own two-handed L1 string, such as Rellana's Twin Blades",
    guard_r1: "Into or out of a two-handed dueling shield's R1 thrown from a raised guard with L1 held",
    guard_attack: "The R1 thrown while guarding (L1 held) with a spear, rapier, great spear or heavy thrusting sword, per left-hand guard style",
    powerstance: "The right weapon one-handed with a left weapon it powerstances with: the paired L1s, the hits inside them, and R1 or R2 out of them",
    cross: "The right weapon one-handed with a different left weapon whose L1 is its own off-hand swing (not powerstanced): a right-hand attack into the off-hand L1, an off-hand L1 into the right-hand R1, or into the next off-hand L1",
    skill: "The weapon's own skill into the attack pressed out of it",
    special_r2: "The R2 a buff such as Barbaric Roar swaps in, its hits and what it chains into",
  };
  // `prior_hits`: which earlier hits the escape clock counts (sweep, the table's notes, lines
  // 1327-1329). "own hits": `combo.Model.verdict_side` (er-mechanics-combo.py 538-577) walks only
  // the first attack's own landing hits, each restarting the clock from itself if it staggers, and
  // counts gap and escape from the last one before the follow-up (line 569); the attacks before it
  // in the string are not counted (sweep line 1526). "landed": `hold_walk` (sweep 415-445) walks the
  // whole string given every earlier hit landed (line 875). "held": `stagger_walk` (sweep 367-391),
  // every earlier hit of the skill kept him staggered (line 1380). "one hit": a row filled in by
  // `finish` from the first attack's first hit alone (line 1373).
  const PRIOR = {
    "own hits": "Counts only the first attack's own hits: the clock starts at its last hit that staggers him before the follow-up lands; the attacks before it in the string are not counted",
    "landed": "Assumes every earlier hit of the string landed (he did not take an escape he had); the clock runs from the hit whose stagger still holds him",
    "held": "Assumes every earlier hit of the skill kept him staggered; the clock runs from the hit whose stagger decides",
    "one hit": "Counts only the first attack's first hit",
  };
  // `via`: the button and route that start the follow-up (sweep `VIA`, lines 1493-1497, and the
  // page's `VIA_LABELS`).
  const VIA_TIP = "The button that starts the follow-up: R1 or L1 pressed in the attack's own cancel window; R2 pays its charge-up lead-in before it hits; \"SubStart lead-in\" plays a short lead-in clip first, counted in the gap";
  // `poise` / `poise_break`: the victims' menu poise range (lo, hi] the row is about and whether the
  // deciding hit breaks it (sweep 1324-1325). For a one-attack link, [0, q] are the victims the
  // first attack's hit breaks and [q, open] those it does not (`model_link_rows`, line 1524; q is
  // the hit's PvP poise damage, combo.py `pvp_poise` 528-532).
  const POISE_TIP = "The victims' poise (as the equipment menu shows it) this row is about; (breaks): the hit that decides breaks their poise, (holds): it does not, so they take a lighter stagger or none";
  // The table's columns: [sort key ("" = not sortable), CSS name, header text, header tooltip].
  // gap / escape: `combo.Model.verdict_side` (combo.py 538-577), both counted from the deciding
  // hit; escape is the earlier of his roll and guard (line 561). Frames are TAE frames, 30 a second
  // (sweep `TAE_FPS`, line 149). verdict: `FA.judge` (frame-advantage.py 417-429). hitstop: the
  // first attack's AtkParam hitStopTime in frames (combo.py 595-597), or the deciding hit's for a
  // string row (sweep 871-873). robust: gap + hitstop < escape (sweep `row`, line 1349; combo.py 606).
  const HEAD = [
    ["", "exp", "", "Opens the line's rows, citations and every column"],
    ["weapon", "weapon", "weapon", "The weapon whose attacks these are and the hand it is in: right hand (one-handed), two-handed, or left hand for an off-hand L1 into its next L1"],
    ["grip", "grip", "grip", "How the weapon is held: one (right hand, one-handed), both (two-handed), left (in the left hand)"],
    ["kind", "kind", "kind", "Which part of the moveset the link comes from; hover a value for what it means"],
    ["link", "link", "link: string, from → to", "The attack that hits first and the attack that follows it; a prime marks the press in its string (R1' is the 2nd R1, L1'' the 3rd L1)"],
    ["", "cond", "conditions", "What has to hold for this row: buff, moveset, off-hand weapon, victim poise, which earlier hits count, and the button that starts the follow-up; hover a chip for what it means"],
    ["gap", "gap", "gap", "Frames (30 a second) from the hit that staggers him to the follow-up's first hit"],
    ["escape", "escape", "escape", "Frames from that same hit to his first chance to roll or guard; 0 when the hit does not stagger him"],
    ["margin", "margin", "margin", "escape − gap: +2 means the follow-up lands 2 frames before he can roll or guard, 0 is a tie on the same frame, negative means he gets out first; blank when the hit does not stagger him"],
    ["verdict", "verdict", "verdict", "true when the follow-up lands before his first escape frame (gap < escape), tie on that frame, not true after it or when nothing staggered him"],
    ["hitstop", "hitstop", "hitstop", "Frames the deciding hit's hitstop lasts (its hitStopTime); gap and escape leave it out, as if it froze both characters alike"],
    ["robust", "robust", "robust", "yes: still true if the hitstop froze only the attacker while the victim's clock kept running (gap + hitstop < escape); blank: true only if it freezes both alike, or not true"],
    ["shared", "shared", "on weapons", "How many weapons have this exact link with the same numbers"],
  ];
  // Two lines' cells: the places (in HEAD order, the button left out) where line b differs from
  // line a, when they differ in at least one and at most DIFF_MAX places; else none, since lines
  // that differ almost everywhere are not variants of each other.
  const DIFF_MAX = 4;
  function differ(a, b) {
    if (!a || !b) return [];
    const out = [];
    for (let k = 1; k < b.length; k++) if (a[k] !== b[k]) out.push(k);
    return out.length <= DIFF_MAX ? out : [];
  }
  // One line's cells, in the order of HEAD: of row i alone, or, with `sum` (`summarize` of the
  // line's rows), of the line: counts where its rows differ, ranges of the numbers.
  function cells(d, i, open, sum, view) {
    const v = c => val(d, c, i);
    const many = !!sum && sum.n > 1;
    const s = v("string");
    const ctxs = many && sum.contexts.length > 1;
    const link = (s != null && s !== "" && !ctxs ? `<span class="str">${esc(steps(fmt(s)))}</span> ` : "")
      + `${esc(steps(fmt(v("from"))))} <span class="arrow">&rarr;</span> ${esc(steps(fmt(v("to"))))}`;
    const kind = v("kind");
    const cond = [];
    if (v("buff") != null) cond.push(chip("buff: " + label("buff", v("buff")), "The buff that must be on when the link starts", "buff"));
    const mv = v("moveset");
    if (ctxs) cond.push(chip(`${sum.contexts.length} strings`, "The strings and movesets this link holds in; the ▸ button lists them", "mv"));
    else if (mv != null && mv !== "plain") cond.push(chip(fmt(mv), "The moveset in play: a buff's swapped-in R2, powerstance, or the left hand's guard style", "mv"));
    // A cross row's left weapon swings its own off-hand L1; a powerstance row's pairs with the
    // right one (sweep, the table's notes, lines 1316-1318).
    const offTip = kind === "powerstance" ? "The left-hand weapon the right one powerstances with; L1 swings both"
      : "The left-hand weapon; its L1 is its own off-hand swing, with the right weapon held one-handed";
    if (many && sum.offhands.length > 1) cond.push(chip(`${sum.offhands.length} off-hands`, "The left-hand weapons this link holds with; the ▸ button lists them", "off"));
    else if (v("offhand") != null) cond.push(chip("off-hand: " + fmt(v("offhand")), offTip, "off"));
    if (many && sum.poise.length > 1) cond.push(chip(`${sum.poise.length} poise ranges`, "The victims' poise ranges this line covers; the ▸ button lists them", "poise"));
    else if (v("poise") !== undefined) {
      const pb = v("poise_break");
      cond.push(chip("poise " + label("poise", v("poise")) + (pb === true ? " (breaks)" : pb === false ? " (holds)" : ""), POISE_TIP, "poise"));
    }
    const ph = v("prior_hits");
    if (ph != null) cond.push(chip(fmt(ph), PRIOR[ph] || "Which earlier hits the escape clock counts", ""));
    if (v("via") != null) cond.push(chip("via " + fmt(v("via")), VIA_TIP, ""));
    if (v("skill") != null) cond.push(chip("skill: " + fmt(v("skill")), "The weapon's own skill", ""));
    if (v("ash") != null) cond.push(chip("ash: " + fmt(v("ash")), "Holds only with this ash mounted", "buff"));
    const verdict = v("verdict");
    const vcls = verdict === "true" ? "v-true" : verdict === "tie" ? "v-tie" : "v-no";
    const rob = v("robust");
    const vs = many ? Object.entries(sum.verdicts) : null;
    const verdictCell = vs && vs.length > 1 ? esc(vs.map(([k, c]) => `${k} ${c}`).join(", "))
      : `<span class="${vcls}">${esc(label("verdict", verdict))}</span>`;
    let weapon = esc(fmt(v("weapon")));
    if (many && view === "shared" && sum.weapons.length > 1) {
      const w = sum.weapons;
      weapon = `<b>${w.length} weapons</b>: ${esc(w.slice(0, 3).join(", "))}${w.length > 3 ? ` <span class="cnt">+${w.length - 3} more</span>` : ""}`;
    }
    const hand = HAND[v("grip")];
    if (hand) weapon = `<span class="hand">${hand}:</span> ${weapon}`;
    return [`<button class="exp" data-i="${i}" aria-expanded="${open ? "true" : "false"}" title="${many ? "the line's rows, " : ""}citations and every column">${open ? "&#9662;" : "&#9656;"}</button>`,
            weapon, esc(fmt(v("grip"))), `<span class="kind" title="${esc(KIND[kind] || "")}">${esc(fmt(kind))}</span>`, link,
            cond.join(" "), many ? rng(sum.gap) : esc(fmt(v("gap"))), many ? rng(sum.escape) : esc(fmt(v("escape"))),
            many ? srng(sum.margin) : sgn(v("margin")), verdictCell,
            many ? rng(sum.hitstop) : esc(fmt(v("hitstop"))),
            many ? (sum.robust === sum.n ? "yes" : sum.robust ? `${sum.robust}/${sum.n}` : "") : rob === true ? "yes" : rob === false ? "" : esc(fmt(rob)),
            many ? rng(sum.shared) : esc(fmt(v("link_weapons")))];
  }
  // At most this many of a line's rows are listed in its detail.
  const MEMBERS_SHOWN = 300;
  // One line's detail: with `members` (the line's rows, more than one) its weapons (shared view)
  // and one entry per row; then the first row's citations and every column it has, in table order.
  function detail(d, i, sum, members, view) {
    const cite = val(d, "cite", i);
    const kv = d.columns.filter(c => c !== "cite" && val(d, c, i) !== undefined)
      .map(c => `<tr><th>${esc(c)}</th><td>${esc(JSON.stringify(val(d, c, i)))}</td></tr>`).join("");
    let rows = "";
    if (members && members.length > 1) {
      const wcol = view === "shared";
      const head = (wcol ? ["weapon"] : []).concat(["off-hand", "poise", "string / moveset", "gap", "escape", "margin", "verdict", "hitstop", "on weapons"]);
      const line = m => {
        const u = c => val(d, c, m);
        return "<tr>" + (wcol ? [fmt(u("weapon"))] : []).concat([label("offhand", u("offhand")), label("poise", u("poise")) +
          (u("poise_break") === true ? " (breaks)" : u("poise_break") === false ? " (holds)" : ""), context(d, m), fmt(u("gap")),
          fmt(u("escape")), sgn(u("margin")), label("verdict", u("verdict")), fmt(u("hitstop")), fmt(u("link_weapons"))]).map(x => `<td>${esc(x)}</td>`).join("") + "</tr>";
      };
      const shown = members.slice(0, MEMBERS_SHOWN);
      rows = (wcol && sum ? `<div class="wl"><h4>${sum.weapons.length} weapons share this link</h4><p>${esc(sum.weapons.join(", "))}</p></div>` : "")
        + `<div><h4>${members.length} rows in this line</h4><table class="kv m"><tr>${head.map(h => `<th>${esc(h)}</th>`).join("")}</tr>`
        + shown.map(line).join("") + `</table>${members.length > shown.length ? `<p class="cnt">${members.length - shown.length} more not listed</p>` : ""}</div>`;
    }
    return `<div class="detail">${rows}<div><h4>cite</h4><pre>${esc(cite === undefined ? "(none)" : JSON.stringify(cite, null, 2))}</pre></div>`
      + `<div><h4>every column</h4><table class="kv">${kv}</table></div></div>`;
  }
  return {decode, derive, val, fmt, label, facet, filter, sort, groups, collapse, summarize, context, mode, cells, detail,
          differ, steps, HEAD, SORT, SETS, VIEWS, GROUPS, GROUP_LABEL, WLINK, KIND, HAND, poiseRanges, esc};
})();
if (typeof module !== "undefined") module.exports = TC;
"""

UI_JS = r"""
(async () => {
  const $ = id => document.getElementById(id);
  const status = $("tc-status");
  if (typeof DecompressionStream === "undefined") { status.textContent = "This browser has no DecompressionStream; the rows cannot be unpacked."; return; }
  const d = await TC.decode($("tc-data").textContent);
  const DEF = {q: "", kind: null, grip: null, buff: null, moveset: null, prior_hits: null, verdict: ["true"], offhand: "", pmin: "", pmax: "",
               robust: "any", sort: "weapon", dir: 1, group: "weapon", view: "link", page: 0, size: 100};
  let st = {...DEF};
  try { Object.assign(st, JSON.parse(decodeURIComponent(location.hash.slice(1)) || "{}")); } catch (e) {}
  if (st.group === true) st.group = "weapon";
  if (st.group === false) st.group = "none";
  const save = () => {
    const diff = {};
    for (const k in st) if (JSON.stringify(st[k]) !== JSON.stringify(DEF[k])) diff[k] = st[k];
    try { history.replaceState(null, "", Object.keys(diff).length ? "#" + encodeURIComponent(JSON.stringify(diff)) : location.pathname + location.search); } catch (e) {}
  };
  const facets = {};
  for (const c of TC.SETS) facets[c] = TC.facet(d, c);
  // A set filter: a dropdown of checkboxes. null (every box ticked) and [] (none ticked) both mean
  // every value (`TC.filter`); the boxes show which of the two the hash holds, and the count says "all".
  function setFilter(c, title) {
    const box = $("f-" + c);
    if (!Array.isArray(st[c])) st[c] = null;
    const sel = () => st[c] == null ? new Set(facets[c].map(f => f.label)) : new Set(st[c]);
    const draw = () => {
      const s = sel(), all = facets[c].length;
      const cnt = s.size === all ? "all" : s.size === 0 ? "all (none ticked)" : s.size + "/" + all;
      box.innerHTML = `<summary>${title} <span class="cnt">${cnt}</span></summary><div class="opts">`
        + `<div class="row"><button data-a="all">all</button><button data-a="none">none</button></div>`
        + facets[c].map(f => `<label><input type="checkbox" value="${TC.esc(f.label)}"${s.has(f.label) ? " checked" : ""}> ${TC.esc(f.label)} <span class="cnt">${f.count}</span></label>`).join("")
        + `</div>`;
    };
    box.addEventListener("change", e => {
      const s = sel();
      e.target.checked ? s.add(e.target.value) : s.delete(e.target.value);
      st[c] = s.size === facets[c].length ? null : [...s];
      st.page = 0; draw(); box.open = true; run();
    });
    box.addEventListener("click", e => {
      const a = e.target.dataset && e.target.dataset.a;
      if (!a) return;
      e.preventDefault();
      st[c] = a === "all" ? null : [];
      st.page = 0; draw(); box.open = true; run();
    });
    draw();
  }
  setFilter("kind", "kind"); setFilter("grip", "grip"); setFilter("buff", "buff"); setFilter("moveset", "moveset");
  setFilter("prior_hits", "earlier hits"); setFilter("verdict", "verdict");
  const off = $("f-offhand");
  off.innerHTML = `<option value="">any</option>` + TC.facet(d, "offhand").map(f => `<option value="${TC.esc(f.label)}">${TC.esc(f.label)} (${f.count})</option>`).join("");
  const bind = (id, key, ev, get) => {
    const el = $(id);
    if (el.type === "checkbox") el.checked = !!st[key]; else el.value = st[key];
    let t = null;
    el.addEventListener(ev, () => { clearTimeout(t); t = setTimeout(() => { st[key] = get(el); st.page = 0; run(); }, ev === "input" ? 150 : 0); });
  };
  bind("f-q", "q", "input", el => el.value);
  bind("f-offhand", "offhand", "change", el => el.value);
  bind("f-pmin", "pmin", "input", el => el.value);
  bind("f-pmax", "pmax", "input", el => el.value);
  bind("f-robust", "robust", "change", el => el.value);
  $("f-view").innerHTML = Object.entries(TC.VIEWS).map(([k, t]) => `<option value="${k}">${TC.esc(t)}</option>`).join("");
  $("f-group").innerHTML = Object.entries(TC.GROUPS).map(([k, t]) => `<option value="${k}">${TC.esc(t)}</option>`).join("");
  bind("f-view", "view", "change", el => el.value);
  bind("f-group", "group", "change", el => el.value);
  bind("f-size", "size", "change", el => +el.value);
  $("f-reset").addEventListener("click", () => { location.hash = ""; location.reload(); });
  // A click outside an open set filter closes it. The event's path is taken at dispatch, because
  // the filter's own handler has redrawn it (detaching the clicked button) by the time this runs.
  document.addEventListener("click", e => {
    const path = e.composedPath();
    for (const el of document.querySelectorAll("details.set[open]")) if (!path.includes(el)) el.open = false;
  });
  const head = $("tc-head");
  head.innerHTML = "<tr>" + TC.HEAD.map(([k, , t, tip]) => k ? `<th class="s" data-s="${k}" title="${TC.esc(tip)}">${TC.esc(t)}<span class="ar"></span></th>`
    : `<th title="${TC.esc(tip)}">${TC.esc(t)}</th>`).join("") + "</tr>";
  head.addEventListener("click", e => {
    const th = e.target.closest("th[data-s]");
    if (!th) return;
    const k = th.dataset.s;
    if (st.sort === k) st.dir = -st.dir; else { st.sort = k; st.dir = 1; }
    st.page = 0; run(false);
  });
  const open = new Set();
  let filtered = null, sorted = null, grp = null, col = null, units = null, md = null;
  const body = $("tc-body");
  body.addEventListener("click", e => {
    const b = e.target.closest("button.exp");
    if (!b) return;
    const i = +b.dataset.i;
    open.has(i) ? open.delete(i) : open.add(i);
    draw();
  });
  for (const [id, f] of [["p-first", () => 0], ["p-prev", p => p - 1], ["p-next", p => p + 1], ["p-last", () => 1e9]]) {
    for (const el of document.querySelectorAll("." + id)) el.addEventListener("click", () => { st.page = f(st.page); draw(); });
  }
  const NC = TC.HEAD.length;
  function draw() {
    const pages = Math.max(1, Math.ceil(units.length / st.size));
    st.page = Math.max(0, Math.min(st.page, pages - 1));
    save();
    const a = st.page * st.size, b = Math.min(units.length, a + st.size);
    const hc = TC.GROUP_LABEL[md.group];
    const what = col ? "lines" : "rows";
    const out = [];
    let last = null, prev = null;
    for (let p = a; p < b; p++) {
      const i = units[p];
      if (hc) {
        const w = TC.fmt(TC.val(d, hc, i));
        if (w !== last) {
          const g = grp.get(w);
          out.push(`<tr class="grp"><td colspan="${NC}">${TC.esc(w)}${p === a && p > 0 && TC.fmt(TC.val(d, hc, units[p - 1])) === w ? " <small>(continued)</small>" : ""}`
            + ` <span class="cnt">${g.rows} ${what}, ${g.true} true${g.weapons !== undefined ? `, ${g.weapons} weapons` : ""}</span></td></tr>`);
          last = w;
          prev = null;
        }
      }
      const isOpen = open.has(i);
      const members = col ? col.members(i) : null;
      const sum = members && members.length > 1 ? TC.summarize(d, members) : null;
      // The cells that differ from the line above in the same group, when the two are variants
      // of one link (`TC.differ`), show that line's value on hover (user, 2026-12-03: "You can
      // remove the yellow background and change the hover tip"). A cell is escaped HTML, so its
      // text with the tags taken out is already safe in an attribute.
      const cs = TC.cells(d, i, isOpen, sum, md.view), dif = new Set(TC.differ(prev, cs)), above = prev;
      prev = cs;
      out.push(`<tr class="r${isOpen ? " open" : ""}">` + cs.map((c, k) => `<td class="c-${TC.HEAD[k][1]}${dif.has(k) ? " dif" : ""}"`
        + `${dif.has(k) ? ` title="line above: ${above[k].replace(/<[^>]*>/g, "") || "(blank)"}"` : ""}>${c}</td>`).join("") + "</tr>");
      if (isOpen) out.push(`<tr class="det"><td colspan="${NC}">${TC.detail(d, i, sum, members, md.view)}</td></tr>`);
    }
    body.innerHTML = out.join("") || `<tr><td colspan="${NC}" class="empty">No rows pass these filters.</td></tr>`;
    for (const th of head.querySelectorAll("th[data-s]")) th.querySelector(".ar").textContent = th.dataset.s === st.sort ? (st.dir < 0 ? " ▾" : " ▴") : "";
    const info = units.length ? `${what} ${a + 1}-${b} of ${units.length}` + (col ? ` (${sorted.length} rows)` : "")
      + ` shown by the filters (${d.n} rows in the page), page ${st.page + 1}/${pages}` : `0 of ${d.n} rows`;
    for (const el of document.querySelectorAll(".p-info")) el.textContent = info;
  }
  function run(refilter = true) {
    if (refilter || !filtered) filtered = TC.filter(d, st);
    md = TC.mode(st);
    sorted = TC.sort(d, filtered, st);
    col = TC.collapse(d, sorted, st);
    units = col ? col.rows : sorted;
    grp = TC.GROUP_LABEL[md.group] ? TC.groups(d, units, TC.GROUP_LABEL[md.group]) : null;
    draw();
  }
  status.textContent = "";
  $("tc-main").hidden = false;
  run();
})().catch(e => { document.getElementById("tc-status").textContent = "Failed to load the rows: " + e; });
"""

CSS = """
:root{--bg:#fbfbfa;--fg:#1d1d1f;--mute:#6b6b70;--line:#d9d9dc;--head:#eeeef0;--grp:#e4e8f0;--chip:#ececef;
--buff:#f3e3c7;--off:#d8e6f5;--mv:#e6dcf3;--poise:#dcefe0;--true:#1f7a3a;--tie:#a36a00;--no:#8a8a90;--hover:#f2f4f8;--det:#f6f6f4}
@media (prefers-color-scheme: dark){:root:not([data-theme="light"]){--bg:#17181b;--fg:#e6e6e9;--mute:#9a9aa2;--line:#34353a;
--head:#23242a;--grp:#26303f;--chip:#2c2d33;--buff:#4a3b20;--off:#203448;--mv:#382a4a;--poise:#1f3a28;--true:#5fd07e;--tie:#e0a94a;
--no:#7c7c84;--hover:#20232a;--det:#1d1e22}}
:root[data-theme="dark"]{--bg:#17181b;--fg:#e6e6e9;--mute:#9a9aa2;--line:#34353a;--head:#23242a;--grp:#26303f;--chip:#2c2d33;
--buff:#4a3b20;--off:#203448;--mv:#382a4a;--poise:#1f3a28;--true:#5fd07e;--tie:#e0a94a;--no:#7c7c84;--hover:#20232a;--det:#1d1e22}
body{background:var(--bg);color:var(--fg);font-family:system-ui,sans-serif;font-size:14px;margin:16px 24px}
h2{margin:0 0 4px}p.sub{color:var(--mute);margin:0 0 8px}.filters{display:flex;flex-wrap:wrap;gap:8px 12px;align-items:flex-start;margin:8px 0;position:sticky;top:0;background:var(--bg);
padding:8px 0;z-index:3;border-bottom:1px solid var(--line)}
.filters label.f{display:flex;flex-direction:column;font-size:12px;color:var(--mute);gap:2px}
.filters input,.filters select,.filters button{font:inherit;color:var(--fg);background:var(--bg);border:1px solid var(--line);border-radius:4px;padding:3px 6px}
.filters input[type=number]{width:6em}
details.set{position:relative;font-size:13px}
details.set summary{cursor:pointer;border:1px solid var(--line);border-radius:4px;padding:3px 8px;list-style:none;margin-top:16px}
details.set .opts{position:absolute;background:var(--bg);border:1px solid var(--line);border-radius:4px;padding:6px 8px;z-index:4;
max-height:60vh;overflow:auto;min-width:16em;box-shadow:0 4px 16px rgba(0,0,0,.15)}
details.set .opts label{display:block;white-space:nowrap;padding:1px 0}
.row{display:flex;gap:6px;margin-bottom:4px}
.cnt{color:var(--mute);font-size:11px}
.pager{display:flex;gap:6px;align-items:center;margin:6px 0;font-size:13px}
table.t{border-collapse:collapse;width:100%}
table.t th,table.t td{border-bottom:1px solid var(--line);padding:3px 6px;vertical-align:top;text-align:left}
table.t th{background:var(--head);position:sticky;top:0;z-index:2;white-space:nowrap}
table.t th.s{cursor:pointer}
table.t tr.r:hover{background:var(--hover)}
table.t td.c-gap,table.t td.c-escape,table.t td.c-margin,table.t td.c-hitstop,table.t td.c-shared{text-align:right;
font-variant-numeric:tabular-nums}
.hand{color:var(--mute);font-size:12px}
tr.grp td{background:var(--grp);font-weight:600}
tr.det td{background:var(--det)}
.detail{display:flex;gap:24px;flex-wrap:wrap}.detail pre{margin:0;font-size:12px}
table.kv th,table.kv td{border:none;padding:0 8px 0 0;font-size:12px;font-weight:normal;text-align:left}
table.kv th{color:var(--mute);background:none;position:static}
table.kv.m td,table.kv.m th{border-bottom:1px solid var(--line);padding:1px 8px 1px 0}.wl p{max-width:80ch;margin:0;font-size:12px}
.chip{display:inline-block;background:var(--chip);border-radius:10px;padding:0 7px;margin:1px 0;font-size:12px;white-space:nowrap}
.chip.buff{background:var(--buff)}.chip.off{background:var(--off)}.chip.mv{background:var(--mv)}.chip.poise{background:var(--poise)}
.str{color:var(--mute)}.arrow{color:var(--mute)}.kind{font-family:ui-monospace,monospace;font-size:12px}
.v-true{color:var(--true);font-weight:600}.v-tie{color:var(--tie);font-weight:600}.v-no{color:var(--no)}
button.exp{border:none;background:none;color:var(--fg);cursor:pointer;padding:0 4px}
.empty{color:var(--mute);padding:16px}
"""

# User, 2026-12-03, of the paragraph that stood here: "Nobody will read this". Each column's header,
# each chip and the show / group-by menus say what they mean on hover (`CORE_JS` `HEAD`, `PRIOR`,
# `VIA_TIP`, `POISE_TIP` and `KIND`, each cited there to the code it describes, and `VIEW_TIP` /
# `GROUP_TIP` below), so the line under the title only says so and holds the table's source on hover.
HINT = "Frames are 1/30 s. Hover a column, tag or menu to see what it means; &#9656; opens a line."
VIEW_TIP = ("one per weapon's link: a weapon's rows that differ only in off-hand, victim poise or the string "
            "around the link, as one line; one per link, across weapons: the weapons sharing a link, as one "
            "line; every row: no folding")
GROUP_TIP = "animation set: weapons whose attacks play the same clips"


def render(enc: dict, title: str, subtitle: str) -> str:
    """The page of an encoding (`encode`, `Encoder`)."""
    data = pack(enc)
    filters = (
        '<label class="f">weapon<input id="f-q" type="search" placeholder="name contains"></label>'
        '<details class="set" id="f-kind"></details><details class="set" id="f-grip"></details>'
        '<details class="set" id="f-buff"></details><details class="set" id="f-moveset"></details>'
        '<details class="set" id="f-prior_hits"></details>'
        '<label class="f">off-hand weapon<select id="f-offhand"></select></label>'
        '<label class="f">victim poise from<input id="f-pmin" type="number" step="any" min="0"></label>'
        '<label class="f">to<input id="f-pmax" type="number" step="any" min="0"></label>'
        '<details class="set" id="f-verdict"></details>'
        '<label class="f">robust<select id="f-robust"><option value="any">any</option><option value="yes">robust only'
        '</option><option value="no">not robust</option></select></label>'
        f'<label class="f" title="{html.escape(VIEW_TIP)}">show<select id="f-view"></select></label>'
        f'<label class="f" title="{html.escape(GROUP_TIP)}">group by<select id="f-group"></select></label>'
        '<label class="f">rows a page<select id="f-size"><option>50</option><option>100</option><option>250</option>'
        '<option>500</option></select></label>'
        '<label class="f">&nbsp;<button id="f-reset">reset</button></label>')
    pager = ('<div class="pager"><button class="p-first">first</button><button class="p-prev">prev</button>'
             '<span class="p-info"></span><button class="p-next">next</button><button class="p-last">last</button></div>')
    return "\n".join([
        "<!doctype html>",
        '<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">',
        f"<title>{html.escape(title)}</title><style>{CSS}</style></head><body>",
        f"<h2>{html.escape(title)}</h2><p class=\"sub\" title=\"{html.escape(subtitle)}\">{HINT}</p>",
        '<p id="tc-status">Unpacking the rows...</p>',
        f'<div id="tc-main" hidden><div class="filters">{filters}</div>{pager}',
        '<table class="t"><thead id="tc-head"></thead><tbody id="tc-body"></tbody></table>', pager, "</div>",
        f'<script type="application/octet-stream" id="tc-data">{data}</script>',
        f"<script>{CORE_JS}</script><script>{UI_JS}</script>",
        "</body></html>"])


META_KEYS = ("stamp", "buffs", "all", "offhand", "affinities")
# Every node run: the selftest's small pages, and `--node-check` on a full sweep's page.
NODE_TIMEOUT_S = 30


# ----------------------------------------------------------------------------- labels
#
# The sweep writes some rows' `from` / `to` as its internal attack keys (`r2_1`, `left_1`) and
# others as labels ("R2 #1 hit 1"). Each key below takes the label its defining table gives it;
# file names are the sweep's own scripts/ files, line numbers as of 2026-12-03.

#: er-mechanics-attacks.py `SLOTS_ONE_HAND` (lines 392-413): (key, label, judge, anim, state).
ONE_HAND_LABELS = {
    **{f"r1_{n}": f"R1 #{n}" for n in range(1, 7)},           # lines 393-398, AttackRightLight1..6
    "r2_1": "R2 #1", "r2_2": "R2 #2",                         # lines 399, 401, AttackRightHeavy<n>End
    "r2_1c": "R2 #1 charged", "r2_2c": "R2 #2 charged",       # lines 400, 402, AttackRightHeavy<n>Start
    "run_r1": "running R1", "run_r2": "running R2",           # lines 403-404, AttackRight*Dash
    "roll_r1": "rolling R1",                                  # line 405, AttackRightLightStep
    "bstep_r1": "backstep R1",                                # line 406, AttackRightBackstep
    "crouch_r1": "crouch R1",                                 # line 409, AttackRightLightStealth
    "jump_r1": "jump R1", "jump_r2": "jump R2",               # lines 410-411, Jump_LandAttack_*
    "counter": "guard counter",                               # line 412, AttackRightHeavyCounter
}
MOVE_LABELS = {
    **ONE_HAND_LABELS,
    # er-mechanics-attacks.py `weapon_attacks` (line 1162): each two-handed slot is the one-handed
    # one with key '2h_' + key and label '2H ' + label.
    **{"2h_" + k: "2H " + v for k, v in ONE_HAND_LABELS.items()},
    # er-mechanics-attacks.py `SLOTS_TWO_HAND_ONLY` (lines 432-437): two-handed L1 #1-#5 of a
    # spAtkcategory-249 weapon (AttackBothLeftSpecial<n>) and a dueling shield's guard R1.
    **{f"2h_l1_{n}": f"2H L1 #{n}" for n in range(1, 6)},     # line 433
    "2h_guard_r1": "2H guard R1",                             # line 435, AttackBothLightGuard
    # er-mechanics-combo.py `OFFHAND` (lines 153-156): the left weapon's own L1 chain
    # (W_AttackLeftHeavy<n>, clips 035000..035050) when L1 is its off-hand attack.
    **{f"left_{n}": f"off-hand L1 #{n}" for n in range(1, 7)},
    # er-mechanics-true-combo-sweep.py `guard_attack_row` (line 1026): R1 with the guard raised
    # and L1 held (AttackRightWhileGuard); the guard style is the row's `moveset` / `string`.
    "guard_attack": "guard R1",
}
#: er-mechanics-true-combo-sweep.py `VIA` (lines 1493-1497): the button that starts the follow-up.
#: `substart` is "r1 via SubStart", R1 #2 after the SubStart clip (`follow_target`, line 928);
#: `r2_substart` is "r2 via Heavy1SubStart", R2 #1 after the plain R2 SubStart clip (line 934).
VIA_LABELS = {"r1": "R1", "r2": "R2", "l1": "L1",
              "substart": "R1 (SubStart lead-in)", "r2_substart": "R2 (SubStart lead-in)"}
#: The columns whose values are labelled, each with its table; the raw value is kept in `<col>_key`.
LABELLED = {"from": MOVE_LABELS, "to": MOVE_LABELS, "via": VIA_LABELS}
#: Columns whose sweep-written labels ("R1 #1 > R2 #1", "R2 #1 hit 2") take the prime form too.
PRIMED = ("from", "to", "via", "string", "deciding")
_HIT = re.compile(r"(.+?)( hit \d+)")
# User, 2026-12-03: "Maybe we can do R1 and R1' and R1'' for prime and double prime". A string's
# n-th attack is its button with n - 1 primes, since "R1 #2" read as the second press, which a
# jump attack's R1 #2 is not.
_STRING_STEP = re.compile(r"\b(R1|R2|L1) #(\d+)")


def primed(text):
    """`text` with each "R1 #n" / "R2 #n" / "L1 #n" as the button and n - 1 primes."""
    if not isinstance(text, str):
        return text
    return _STRING_STEP.sub(lambda m: m.group(1) + "'" * (int(m.group(2)) - 1), text)


def key_label(column: str, value):
    """The label of a raw `value` of `column` (`LABELLED`), or None when it is not a key this file
    knows (already a label, or a key no table places). A key followed by " hit N" keeps that."""
    table = LABELLED.get(column)
    if table is None or not isinstance(value, str):
        return None
    if value in table:
        return primed(table[value])
    m = _HIT.fullmatch(value)
    if m and m.group(1) in table:
        return primed(table[m.group(1)]) + m.group(2)
    return None


def relabel(r: dict) -> dict:
    """Row `r` with each `LABELLED` column it has as its label (`key_label`, else its own text in
    the `primed` form) and the value as written in `<column>_key` right after it, and the other
    `PRIMED` columns in the `primed` form. A row that already has a `<column>_key` column is
    returned as it is."""
    if not any(c in r for c in PRIMED) or any(c + "_key" in r for c in LABELLED):
        return r
    out = {}
    for c, v in r.items():
        out[c] = primed(v) if c in PRIMED else v
        if c in LABELLED:
            got = key_label(c, v)
            if got is not None:
                out[c] = got
            out[c + "_key"] = v
    return out


# ----------------------------------------------------------------------------- shared links
#
# User, 2026-12-03: "Can we group by distinct moveset? I believe many weapons share partial or full
# movesets". A weapon's attacks play the clips of `a<spAtkcategory>.tae` where that TAE binds the
# animation, else `a<wepmotionCategory>.tae` (`FUN_1403f1f70`, er-mechanics-attacks.py
# `motion_category`), so the pair is the weapon's animation set (`anim_sets_of`). Its hits resolve
# to AtkParam rows through its own `behaviorVariationId` (`ResolveBehaviorId`, same file), so two
# weapons of one set can share a link's timing and still differ in hitstop, escape or poise; a
# link's signature (`signature_values`) holds all of those, and `Links` gives each distinct one an
# id and counts the weapons that have it.

#: The columns of a link's signature: which link it is and under which conditions (grip .. delay),
#: which victims it is about (poise, poise_break), and what it came to (gap .. robust). That is every
#: column the verdict depends on, the weapon's identity left out: verdict is `FA.judge(gap, escape)`
#: (er-mechanics-frame-advantage.py `judge`), robust is gap + hitstop < escape (the sweep's
#: `TABLE_COLUMNS` notes), and poise / poise_break say for which victims the verdict holds. Left out:
#: the weapon's identity (weapon, weapon_id, affinity, offhand_id, anim_set); what is folded into gap
#: (press, lead_in, first_hit, next_first_hit, deciding_hit, clamped) or escape (damage_count,
#: reaction_level), or is read by no verdict (escape_by, knockback, stagger: the pool's share inside
#: `poise`); gap_hitstop (gap + hitstop); and the citations (cite, clip), whose AtkParam rows and
#: clip names are per weapon by construction. from / to / via are compared by their raw `_key`.
SIGNATURE_COLUMNS = ("grip", "kind", "string", "from", "to", "via", "deciding", "buff", "moveset", "offhand",
                     "requires", "skill", "ash", "prior_hits", "delay", "poise", "poise_break",
                     "gap", "escape", "hitstop", "verdict", "robust")
#: A signature's off-hand when it is the row's own weapon (a left-hand L1 chain, a powerstance of two
#: copies), so Dagger + Dagger and Parrying Dagger + Parrying Dagger can be one link.
SAME_WEAPON = "(this weapon)"


def _norm(v):
    """`v` with every number as a float rounded to 6 places, so 10 and 10.0 compare equal."""
    if v is None or isinstance(v, (bool, str)):
        return v
    if isinstance(v, (int, float)):
        return round(float(v), 6)
    if isinstance(v, (list, tuple)):
        return [_norm(x) for x in v]
    if isinstance(v, dict):
        return {k: _norm(x) for k, x in v.items()}
    return v


def same_weapon_offhand(r: dict) -> bool:
    """Whether row `r`'s off-hand is its own weapon (by id when both ids are there, else by name)."""
    if r.get("offhand") is None:
        return False
    if r.get("offhand_id") is not None and r.get("weapon_id") is not None:
        return r["offhand_id"] == r["weapon_id"]
    return r.get("offhand") == r.get("weapon")


def signature_values(r: dict) -> list:
    """The `SIGNATURE_COLUMNS` values of row `r`, as compared: numbers normalized (`_norm`), from /
    to / via as their raw `_key` when the row has one, the off-hand `SAME_WEAPON` when it is the
    row's own weapon."""
    same = same_weapon_offhand(r)
    out = []
    for c in SIGNATURE_COLUMNS:
        v = r.get(c + "_key", r.get(c)) if c in LABELLED else r.get(c)
        out.append(SAME_WEAPON if c == "offhand" and same else _norm(v))
    return out


def signature_digest(r: dict) -> bytes:
    text = json.dumps(signature_values(r), sort_keys=True, separators=(",", ":"), default=str)
    return hashlib.blake2b(text.encode(), digest_size=16).digest()


class Links:
    """Distinct link signatures, fed one row at a time: `add` gives a row its link id (1, 2, ... in
    order of first appearance) and records (link, weapon) per row in arrays, so the weapons of every
    link are counted after the last row (`counts`, `groups`) without a set per link."""

    def __init__(self):
        self.ids, self.first = {}, array.array("Q")
        self.row_link, self.row_weapon = array.array("I"), array.array("I")
        self.weapon_index, self.weapons = {}, []

    def __len__(self):
        return len(self.ids)

    def add(self, r: dict) -> int:
        d = signature_digest(r)
        i = self.ids.get(d)
        if i is None:
            i = self.ids[d] = len(self.ids) + 1
            self.first.append(len(self.row_link))
        wk = (r.get("weapon_id"), r.get("weapon"))
        w = self.weapon_index.get(wk)
        if w is None:
            w = self.weapon_index[wk] = len(self.weapons)
            self.weapons.append(wk)
        self.row_link.append(i)
        self.row_weapon.append(w)
        return i

    def _pairs(self):
        import numpy as np
        link = np.frombuffer(self.row_link, dtype=np.uint32).astype(np.int64)
        weapon = np.frombuffer(self.row_weapon, dtype=np.uint32).astype(np.int64)
        return np, link, np.unique((link << 32) | weapon)

    def counts(self):
        """Per link id (index 0 unused): the number of distinct weapons that have it."""
        np, _, pairs = self._pairs()
        return np.bincount(pairs >> 32, minlength=len(self.ids) + 1)

    def row_counts(self) -> list:
        """Per row, in row order: its link's weapon count."""
        import numpy as np
        return self.counts()[np.frombuffer(self.row_link, dtype=np.uint32)].tolist()

    def groups(self, anim_of=None):
        """(link id, first row (0-based), weapon count, row count, weapons JSON, animation sets JSON)
        of every link, in id order; weapons in order of first appearance, `anim_of` maps a weapon id
        to its animation set."""
        np, link, pairs = self._pairs()
        rows = np.bincount(link, minlength=len(self.ids) + 1).tolist()
        lk, wi = (pairs >> 32).tolist(), (pairs & 0xFFFFFFFF).tolist()
        names = [w[1] for w in self.weapons]
        anims = [(anim_of or {}).get(w[0]) for w in self.weapons]
        p, n = 0, len(lk)
        for i in range(1, len(self.ids) + 1):
            q = p
            while q < n and lk[q] == i:
                q += 1
            ws = wi[p:q]
            seen = list(dict.fromkeys(anims[w] for w in ws if anims[w] is not None))
            yield (i, self.first[i - 1], q - p, rows[i], json.dumps([names[w] for w in ws]), json.dumps(seen))
            p = q


def anim_sets_of(weapons: dict, names: dict, classes: dict, bound=None) -> tuple[dict, dict]:
    """({weapon id: animation set}, {animation set: info}) of EquipParamWeapon rows `weapons`
    ({id: {wepmotionCategory, spAtkcategory, wepType}}): the set is the pair (wepmotionCategory,
    spAtkcategory), with spAtkcategory 0 when `bound(sp)` says its TAE binds no animation (then
    `FUN_1403f1f70` falls through to wepmotionCategory for every clip). A set is named by the class
    of the base weapons of its motion category (`classes`: wepType -> class; the most common first)
    and its TAE files: "Dagger a020", "Dagger a020 + a103 (Black Knife)", the weapon in brackets the
    first base weapon carrying that spAtkcategory."""
    base = {wid: w for wid, w in weapons.items() if wid % 10000 == 0 and names.get(wid)}
    cls = {}
    for wid, w in base.items():
        c = classes.get(w.get("wepType"), f"wepType {w.get('wepType')}")
        per = cls.setdefault(w["wepmotionCategory"], {})
        per[c] = per.get(c, 0) + 1
    sp_owner = {}
    for wid in sorted(base):
        sp = base[wid].get("spAtkcategory") or 0
        if sp:
            sp_owner.setdefault(sp, names[wid])
    of, info = {}, {}
    for wid, w in weapons.items():
        cat, sp = w["wepmotionCategory"], w.get("spAtkcategory") or 0
        if sp and bound is not None and not bound(sp):
            sp = 0
        counts = cls.get(cat) or {}
        label = "/".join(sorted(counts, key=lambda c: (-counts[c], c))) or "weapon"
        name = f"{label} a{cat:03d}" + (f" + a{sp:03d} ({sp_owner.get(sp, names.get(wid) or wid)})" if sp else "")
        of[wid] = name
        e = info.setdefault(name, {"wepmotionCategory": cat, "spAtkcategory": sp, "classes": label, "weapons": []})
        if wid in base:
            e["weapons"].append(names[wid])
    return of, info


def _load_module(name: str, file: str):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).resolve().parent / file)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


def anim_sets_of_regulation() -> tuple[dict, dict]:
    """`anim_sets_of` the installed regulation.bin's EquipParamWeapon (er-mechanics-attacks.py
    `Regulation`), weapon classes named as er-duel-rules-gen.py's `WEAPON_CLASS_NAMES` exemplars
    read them, a spAtkcategory bound when `a<sp>.tae` has entries (`tae_animations`; when no TAE is
    on disk at all every spAtkcategory is kept)."""
    atk = _load_module("er_mechanics_attacks", "er-mechanics-attacks.py")
    drg = _load_module("er_duel_rules_gen", "er-duel-rules-gen.py")
    reg = atk.Regulation()
    classes = {}
    for label, exemplar in drg.WEAPON_CLASS_NAMES.items():
        try:
            classes.setdefault(reg.weapon[reg.find_weapon(exemplar)]["wepType"], label)
        except SystemExit:
            pass
    have_tae = atk.tae_animations(20) is not None
    return anim_sets_of(reg.weapon, reg.weapon_names, classes,
                        (lambda sp: bool(atk.tae_animations(sp))) if have_tae else None)


def annotate(r: dict, links, anim_of) -> dict:
    """Row `r` with `anim_set` right after `weapon_id` (when `anim_of` is given) and `link_id` last
    (when `links` is)."""
    if anim_of is not None:
        out = {}
        for c, v in r.items():
            out[c] = v
            if c == "weapon_id":
                out["anim_set"] = anim_of.get(v)
        if "weapon_id" not in r:
            out["anim_set"] = None
        r = out
    if links is not None:
        r = {**r, "link_id": links.add(r)}
    return r


def scan(srcs, verdicts, sink, links=None, anim_of=None):
    """Feed the rows of the inputs, keeping only `verdicts` when given, to `sink` one at a time,
    each with its attack keys as labels (`relabel`) and its `anim_set` and `link_id` (`annotate`).
    Returns (rows read, rows kept, distinct weapons kept, [(input, its meta.json or None, its rows)])."""
    read = kept = 0
    weapons, sources = set(), []
    for s in srcs:
        files, meta = _files_of(s)
        got = 0
        for r in iter_rows(files):
            got += 1
            if verdicts and r.get("verdict") not in verdicts:
                continue
            kept += 1
            weapons.add(r.get("weapon"))
            sink(annotate(relabel(r), links, anim_of))
        read += got
        sources.append((s, meta, got))
    return read, kept, len(weapons), sources


def build(srcs, verdicts=None, anim_of=None):
    """(encoding, subtitle) of the inputs, keeping only `verdicts` when given; each row with its
    `anim_set` (from `anim_of`), `link_id` and `link_weapons` (the weapons that have its link)."""
    e = Encoder()
    links = Links()
    read, kept, weapons, sources = scan(srcs, verdicts, e.add, links, anim_of)
    e.add_column("link_weapons", links.row_counts() if len(links) else [])
    parts = []
    for s, meta, got in sources:
        part = f"{s} ({got} rows"
        if meta:
            part += ", " + ", ".join(f"{k} {meta[k]}" for k in META_KEYS if k in meta)
        parts.append(part + ")")
    sub = (f"{kept} rows of {weapons} weapons, {len(links)} distinct links"
           + (f" (verdicts {', '.join(sorted(verdicts))} of {read} read)" if verdicts else "")
           + "; from " + "; ".join(parts) + f"; made {datetime.datetime.now():%Y-%m-%d %H:%M}")
    return e.result(), sub


#: The signature columns that say what a link came to, and for which victims (`SIGNATURE_COLUMNS`
#: minus these is the link's identity: what the player does, under which conditions).
OUTCOME_COLUMNS = ("poise", "poise_break", "gap", "escape", "hitstop", "verdict", "robust")


def sharing(srcs, anim_of: dict, verdict: str = "true") -> dict:
    """How many weapons share the links of `verdict` rows (`--sharing`).

    Links: distinct signatures (`Links`) against rows, and how many are on two weapons or more.
    Weapons: those whose whole set of links is another weapon's (full), those sharing some links
    but not the whole set (partial; with the partner sharing the most and the share), and those
    sharing none. Animation sets, read over every row of the weapon's own attacks (no off-hand):
    whether weapons of one set play the same clip for each attack (the `anim_set` hypothesis), how
    often their AtkParam rows differ, and, per link identity on two weapons or more of one set, which
    of gap, escape, hitstop and poise differ between them."""
    import numpy as np
    links = Links()
    # The victim side (poise_break) stays in the identity: a link's break and intact rows differ in
    # escape by construction, not by weapon.
    ident_cols = [c for c in SIGNATURE_COLUMNS if c not in OUTCOME_COLUMNS or c == "poise_break"]
    clips, atk_rows, outcomes = {}, {}, {}

    def sink(r):
        if r.get("verdict") == verdict:
            links.add(r)
        if r.get("offhand") is not None:
            return
        a, wid, cite = r.get("anim_set"), r.get("weapon_id"), r.get("cite") or {}
        for side in ("from", "to"):
            clip, key = cite.get(side + "_clip"), r.get(side + "_key")
            if clip and key:
                clips.setdefault((a, r.get("grip"), key), {}).setdefault(clip, set()).add(wid)
                row = cite.get(side + "_atk_row")
                if row is not None:
                    atk_rows.setdefault((a, r.get("grip"), key), set()).add(row)
        vals = signature_values(r)
        ident = json.dumps([v for c, v in zip(SIGNATURE_COLUMNS, vals) if c in ident_cols], default=str)
        got = outcomes.setdefault((a, ident), {"weapons": set(), **{c: set() for c in ("gap", "escape", "hitstop", "poise")}})
        got["weapons"].add(wid)
        for c, v in zip(SIGNATURE_COLUMNS, vals):
            if c in got and c != "weapons":
                got[c].add(json.dumps(v))

    read, kept, weapons, _ = scan(srcs, None, sink, None, anim_of)
    np_, link, pairs = links._pairs()
    lk, wi = pairs >> 32, pairs & 0xFFFFFFFF
    per_link = np.bincount(lk, minlength=len(links) + 1)
    W = len(links.weapons)
    names = [w[1] for w in links.weapons]
    sets = [set() for _ in range(W)]
    for l_, w_ in zip(lk.tolist(), wi.tolist()):
        sets[w_].add(l_)
    by_set = {}
    for w_ in range(W):
        by_set.setdefault(frozenset(sets[w_]), []).append(w_)
    co = np.zeros((W, W), dtype=np.float64)
    shared_links = np.flatnonzero(per_link >= 2)
    keep = np.isin(lk, shared_links)
    lk2, wi2 = lk[keep], wi[keep]
    if len(lk2):
        cols = np.searchsorted(shared_links, lk2)
        step = 8192
        for s0 in range(0, len(shared_links), step):
            m = (cols >= s0) & (cols < s0 + step)
            A = np.zeros((W, step), dtype=np.float32)
            A[wi2[m], cols[m] - s0] = 1
            co += A @ A.T
    full = {w_ for ws in by_set.values() if len(ws) > 1 for w_ in ws}
    partial, alone = [], []
    for w_ in range(W):
        if w_ in full:
            continue
        row = co[w_].copy()
        row[w_] = 0
        best = int(row.argmax()) if W > 1 else w_
        n = len(sets[w_])
        if W > 1 and row[best] > 0:
            partial.append((names[w_], n, names[best], int(row[best])))
        else:
            alone.append(names[w_])
    full_groups = sorted(([names[w_] for w_ in ws] for ws in by_set.values() if len(ws) > 1), key=len, reverse=True)
    # A key may play several clips on every weapon (a guard R1's one clip per guard style); it is a
    # conflict only when some weapons of the set play a clip the others do not.
    conflicts = {k: v for k, v in clips.items() if len({frozenset(w) for w in v.values()}) > 1}
    differ = {c: 0 for c in ("gap", "escape", "hitstop", "poise")}
    multi = 0
    same_gap_other_differs = 0
    for g in outcomes.values():
        if len(g["weapons"]) < 2:
            continue
        multi += 1
        for c in differ:
            differ[c] += len(g[c]) > 1
        same_gap_other_differs += len(g["gap"]) == 1 and any(len(g[c]) > 1 for c in ("escape", "hitstop", "poise"))
    return {
        "rows read": read, f"{verdict} rows": int(len(link)), "distinct links": len(links),
        "links on 2+ weapons": int((per_link >= 2).sum()),
        f"{verdict} rows whose link is on 2+ weapons": int((per_link[link] >= 2).sum()) if len(link) else 0,
        "weapons with a link": W,
        "weapons whose whole link set another weapon has (full)": len(full),
        "full groups": len(full_groups), "largest full groups": full_groups[:5],
        "weapons sharing part of their links (partial)": len(partial),
        "partial examples (weapon, its links, partner sharing most, shared)":
            list(dict.fromkeys(sorted(partial, key=lambda p: -p[3])[:5]
                               + sorted(partial, key=lambda p: p[3] / max(p[1], 1))[:3])),
        "weapons sharing none": len(alone), "unshared examples": alone[:8],
        "anim sets": len({a for a in anim_of.values()}) if anim_of else 0,
        "own-attack keys (anim set, grip, key)": len(clips),
        "keys whose weapons of one anim set play different clips": len(conflicts),
        "clip conflicts": [(k, {c: sorted(w)[:4] for c, w in v.items()}) for k, v in list(conflicts.items())[:5]],
        "keys whose weapons of one anim set hit with different AtkParam rows": sum(len(v) > 1 for v in atk_rows.values()),
        "link identities on 2+ weapons of one anim set (own attacks, every verdict)": multi,
        "of those, how many differ in": differ,
        "of those, same gap but escape, hitstop or poise differs": same_gap_other_differs,
    }


# ----------------------------------------------------------------------------- SQLite

# The columns the page filters by, plus the weapon's id; each gets an index when the table has it.
INDEXED = ("weapon", "weapon_id", "kind", "grip", "buff", "moveset", "offhand", "verdict", "robust", "skill", "ash",
           "anim_set", "link_id")
SQL_TYPE = {bool: "int", int: "int", float: "real", str: "text"}


def _q(name: str) -> str:
    return '"' + name.replace('"', '""') + '"'


def _sql_value(v):
    """A row value as SQLite stores it: lists and objects as JSON text, booleans as 0/1."""
    if isinstance(v, (list, dict)):
        return json.dumps(v, separators=(",", ":"), default=str)
    return v


def declared_type(kinds: set) -> str:
    """The column type of the value kinds a column held ("int", "real", "text", "json"; None ignored):
    `INTEGER`, `REAL` or `TEXT`, or no type (values kept as given) when it mixed numbers and text."""
    if not kinds or kinds <= {"int"}:
        return "INTEGER" if kinds else ""
    if kinds <= {"int", "real"}:
        return "REAL"
    if kinds <= {"text", "json"}:
        return "TEXT"
    return ""


def link_group_columns(col: dict) -> str:
    """The select list of `link_groups`' signature columns over `combos c`: the `SIGNATURE_COLUMNS`
    the table has, from / to / via with their `_key` beside them, the off-hand `SAME_WEAPON` when it
    is the row's own weapon (`same_weapon_offhand`)."""
    out = []
    for c in SIGNATURE_COLUMNS:
        if c not in col:
            continue
        if c == "offhand":
            ids = "offhand_id" in col and "weapon_id" in col
            by_id = "(c.offhand_id IS NOT NULL AND c.weapon_id IS NOT NULL AND c.offhand_id = c.weapon_id)" if ids else "0"
            by_name = ("((c.offhand_id IS NULL OR c.weapon_id IS NULL) AND c.offhand = c.weapon)" if ids
                       else "c.offhand = c.weapon" if "weapon" in col else "0")
            out.append(f"CASE WHEN c.offhand IS NOT NULL AND ({by_id} OR {by_name}) THEN '{SAME_WEAPON}' "
                       f"ELSE c.offhand END AS offhand")
            continue
        out.append(f"c.{_q(c)}")
        if c in LABELLED and c + "_key" in col:
            out.append(f"c.{_q(c + '_key')}")
    return ", ".join(out)


#: The key of one weapon's link (user, 2026-12-03: "How do I filter the duplicates?"): the rows of
#: one key differ only in the off-hand, the victim's poise range and the string or moveset around
#: the link, which `links` / `true_links` list and count, and the page collapses by default.
WEAPON_LINK_KEY = ("weapon_id", "weapon", "grip", "kind", "from", "to", "via", "buff", "prior_hits")


def context_sql(col: dict) -> str:
    """A row's string and moveset as one label, as the page's `context` writes it: the string, then
    the moveset in brackets unless plain; "(none)" when there is neither."""
    s = "coalesce(string, '')" if "string" in col else "''"
    m = ("CASE WHEN moveset IS NULL OR moveset = 'plain' THEN '' ELSE ' [' || moveset || ']' END"
         if "moveset" in col else "''")
    return f"coalesce(nullif(ltrim({s} || {m}), ''), '(none)')"


def weapon_links_sql(table: str, col: dict) -> str:
    """The select of view `links` over `table`: one row per `WEAPON_LINK_KEY`, its row count, the
    off-hands (null: none), poise ranges and contexts (`context_sql`) it holds for as JSON lists with
    their counts, its verdicts, how many rows are true, and its gap and escape ranges."""
    key = ", ".join(_q(c) for c in WEAPON_LINK_KEY)
    anim = ", anim_set" if "anim_set" in col else ""
    offh = "json_group_array(DISTINCT offhand)" if "offhand" in col else "'[null]'"
    poise = "json_group_array(DISTINCT json(poise))" if "poise" in col else "'[null]'"
    inner = (f"SELECT {key}{anim}, count(*) AS row_count, {offh} AS offhands, {poise} AS poise_ranges, "
             f"json_group_array(DISTINCT {context_sql(col)}) AS contexts, group_concat(DISTINCT verdict) AS verdicts, "
             f"sum(verdict = 'true') AS true_rows, min(gap) AS gap_min, max(gap) AS gap_max, "
             f'min("escape") AS escape_min, max("escape") AS escape_max FROM {table} GROUP BY {key}{anim}')
    return (f"SELECT *, json_array_length(offhands) AS offhand_count, json_array_length(poise_ranges) AS poise_count, "
            f"json_array_length(contexts) AS context_count FROM ({inner})")


def to_sqlite(srcs, out: Path, verdicts=None, batch: int = 50_000, anim_of=None, anim_info=None) -> dict:
    """Write the rows of the inputs to `out` as table `combos` (one column per row key, in order of
    first appearance, typed from the values; `anim_set` from `anim_of`, `link_id` and `link_weapons`
    from `Links`), table `link_groups` (one row per distinct link, the weapons that have it), table
    `anim_sets` (from `anim_info`), table `meta` (each input's meta.json entries), indexes on the
    `INDEXED` columns it has, and views `true_combos`, `links` and `true_links` (one row per weapon's
    link, `weapon_links_sql`). Rows stream through an untyped staging table in a side file, because a
    column's type is known only after its last row; the typed copy is then made inside SQLite. The
    database is built under a temporary name and renamed when done."""
    out = Path(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    tmp, stage = out.with_name(out.name + ".tmp"), out.with_name(out.name + ".stage")
    for p in (tmp, stage):
        p.unlink(missing_ok=True)
    t0 = time.monotonic()
    db = sqlite3.connect(tmp)
    try:
        for pragma in ("journal_mode=OFF", "synchronous=OFF", "cache_size=-262144", "temp_store=MEMORY"):
            db.execute("PRAGMA " + pragma)
        db.execute("ATTACH DATABASE ? AS stage", (str(stage),))
        db.execute("PRAGMA stage.journal_mode=OFF")
        db.execute("PRAGMA stage.synchronous=OFF")
        db.execute("CREATE TABLE stage.combos (_dummy)")
        columns, col, kinds, pending = [], {}, [], []
        sql = None

        def flush():
            if pending:
                db.executemany(sql, pending)
                db.commit()
                pending.clear()

        def sink(r):
            nonlocal sql
            new = [c for c in r if c not in col]
            if new:
                flush()
                for c in new:
                    col[c] = len(columns)
                    columns.append(c)
                    kinds.append(set())
                    db.execute(f"ALTER TABLE stage.combos ADD COLUMN {_q(c)}")
                sql = (f"INSERT INTO stage.combos ({', '.join(_q(c) for c in columns)}) "
                       f"VALUES ({', '.join('?' * len(columns))})")
            vals = []
            for j, c in enumerate(columns):
                v = r.get(c)
                if v is not None:
                    kinds[j].add(SQL_TYPE.get(type(v), "json"))
                vals.append(_sql_value(v))
            pending.append(vals)
            if len(pending) >= batch:
                flush()

        links = Links()
        read, kept, weapons, sources = scan(srcs, verdicts, sink, links, anim_of)
        flush()
        types = [declared_type(k) for k in kinds]
        has_links = "link_id" in col
        if has_links:
            columns.append("link_weapons")
            types.append("INTEGER")
            col["link_weapons"] = len(columns) - 1
            db.execute("CREATE TABLE stage.links (link_id INTEGER PRIMARY KEY, first_row INTEGER, weapon_count INTEGER, "
                       "row_count INTEGER, weapons TEXT, anim_sets TEXT)")
            db.executemany("INSERT INTO stage.links VALUES (?, ?, ?, ?, ?, ?)",
                           ((i, f + 1, wc, rc, ws, an) for i, f, wc, rc, ws, an in links.groups(anim_of)))
            db.commit()
        cols_sql = ", ".join(f"{_q(c)} {t}".rstrip() for c, t in zip(columns, types)) or "_empty"
        db.execute(f"CREATE TABLE main.combos ({cols_sql})")
        if has_links:
            names = ", ".join(_q(c) for c in columns)
            src = ", ".join(f"s.{_q(c)}" for c in columns[:-1])
            db.execute(f"INSERT INTO main.combos ({names}) SELECT {src}, l.weapon_count FROM stage.combos s "
                       "LEFT JOIN stage.links l ON l.link_id = s.link_id ORDER BY s.rowid")
        elif columns:
            names = ", ".join(_q(c) for c in columns)
            db.execute(f"INSERT INTO main.combos ({names}) SELECT {names} FROM stage.combos ORDER BY rowid")
        db.commit()
        if has_links:
            # One row per distinct link (its first row's signature columns), with the weapons that
            # have it. `first_row` + 1 is that row's rowid: the copy above numbers rows in scan order.
            db.execute(f"CREATE TABLE link_groups AS SELECT l.link_id, l.weapon_count, l.row_count, l.weapons, "
                       f"l.anim_sets, {link_group_columns(col)} FROM stage.links l JOIN main.combos c "
                       "ON c.rowid = l.first_row ORDER BY l.link_id")
            db.commit()
        db.execute("DETACH DATABASE stage")
        stage.unlink(missing_ok=True)
        indexed = [c for c in INDEXED if c in col]
        for c in indexed:
            db.execute(f"CREATE INDEX {_q('combos_' + c)} ON combos ({_q(c)})")
        if "verdict" in col:
            db.execute("CREATE VIEW true_combos AS SELECT * FROM combos WHERE verdict = 'true'")
        if has_links:
            for c in ("link_id", "weapon_count", "verdict"):
                db.execute(f"CREATE INDEX {_q('link_groups_' + c)} ON link_groups ({_q(c)})")
        if all(c in col for c in WEAPON_LINK_KEY):
            db.execute(f"CREATE VIEW links AS {weapon_links_sql('combos', col)}")
            if "verdict" in col:
                db.execute(f"CREATE VIEW true_links AS {weapon_links_sql('true_combos', col)}")
        if anim_info:
            db.execute("CREATE TABLE anim_sets (anim_set TEXT PRIMARY KEY, wepmotionCategory INTEGER, spAtkcategory "
                       "INTEGER, classes TEXT, weapon_count INTEGER, weapons TEXT, game_weapons TEXT)")
            swept = {}
            for wid, name in links.weapons:
                a = (anim_of or {}).get(wid)
                if a is not None:
                    swept.setdefault(a, []).append(name)
            db.executemany("INSERT INTO anim_sets VALUES (?, ?, ?, ?, ?, ?, ?)",
                           [(a, i["wepmotionCategory"], i["spAtkcategory"], i["classes"], len(swept[a]),
                             json.dumps(swept[a]), json.dumps(i["weapons"])) for a, i in anim_info.items() if a in swept])
        db.execute("CREATE TABLE meta (source TEXT, key TEXT, value TEXT)")
        made = datetime.datetime.now().isoformat(timespec="seconds")
        for s, meta, got in sources:
            entries = [("rows", got), ("made", made)] + ([("verdicts", sorted(verdicts))] if verdicts else [])
            entries += list((meta or {}).items())
            db.executemany("INSERT INTO meta VALUES (?, ?, ?)", [(str(s), k, json.dumps(v)) for k, v in entries])
        db.commit()
        n = db.execute("SELECT count(*) FROM combos").fetchone()[0]
    finally:
        db.close()
        stage.unlink(missing_ok=True)
    if n != kept:
        tmp.unlink(missing_ok=True)
        raise SystemExit(f"{out}: wrote {n} rows of {kept}; not kept")
    tmp.replace(out)
    return {"read": read, "rows": n, "weapons": weapons, "columns": dict(zip(columns, types)), "indexed": indexed,
            "links": len(links), "seconds": round(time.monotonic() - t0, 1), "bytes": out.stat().st_size}


# ----------------------------------------------------------------------------- selftest

def synthetic_rows() -> list[dict]:
    base = {"weapon_id": 1000000, "affinity": None, "delay": 0, "cite": {"from_atk_row": 1, "to_atk_row": 2}}
    roar = {"skills": ["Barbaric Roar"], "speffects": [1681], "heavy_special_type": 0}
    rows = [
        {**base, "weapon": "Dagger", "grip": "one", "kind": "chain", "buff": None, "moveset": "plain", "offhand": None,
         "string": None, "from": "r1_1", "to": "r1_2", "via": "r1", "poise": [0.0, 40.5], "poise_break": True,
         "prior_hits": "own hits", "gap": 8.0, "escape": 10, "verdict": "true", "hitstop": 1.0, "robust": True},
        {**base, "weapon": "Dagger", "grip": "one", "kind": "chain", "buff": None, "moveset": "plain", "offhand": None,
         "string": None, "from": "r1_1", "to": "r1_2", "via": "r1", "poise": [40.5, None], "poise_break": False,
         "prior_hits": "own hits", "gap": 8.0, "escape": 0, "verdict": "no", "hitstop": 1.0, "robust": False},
        {**base, "weapon": "Dagger", "grip": "one", "kind": "cross", "buff": None, "moveset": "plain", "offhand": "Estoc",
         "string": None, "from": "r1_1", "to": "left_1", "via": "l1", "poise": [0.0, 40.5], "poise_break": True,
         "prior_hits": "own hits", "gap": 10.0, "escape": 10, "verdict": "tie", "hitstop": 2.4, "robust": False},
        {**base, "weapon": "Battle Axe", "weapon_id": 14000000, "grip": "both", "kind": "special_r2", "buff": roar,
         "moveset": "AttackRightHeavySpecialType 0", "offhand": None, "string": "R2 #1", "from": "R2 #1 hit 1",
         "to": "R2 #1 hit 2", "via": None, "poise": [0.0, 150.0], "poise_break": True, "prior_hits": "landed",
         "gap": 6.0, "escape": 10.0, "verdict": "true", "hitstop": 0.9, "robust": True},
        {**base, "weapon": "Halberd", "weapon_id": 18000000, "grip": "one", "kind": "skill", "buff": None,
         "moveset": "plain", "offhand": None, "from": "Charge Forth opening", "to": "r1_1", "poise": [[0.0, 540.0]],
         "poise_break": True, "prior_hits": "held", "gap": 30.0, "escape": 36.0, "verdict": "true", "hitstop": 0.9,
         "robust": True, "skill": "Charge Forth", "ash": "Charge Forth"},
        # A kind and a column this page has never heard of, and a row without most columns.
        {"weapon": "Zweihander <b>", "grip": "both", "kind": "warp_cancel", "from": "r2_1", "to": "<i>r1_1</i>",
         "gap": 3, "escape": 9, "verdict": "true", "mystery_column": {"frames": [1, 2]}, "poise": [100.0, 200.0]},
    ]
    return rows


#: The synthetic weapons of `link_rows` and their animation sets.
LINK_WEAPONS = {"Dagger": 1000000, "Parrying Dagger": 1020000, "Black Knife": 1010000, "Misericorde": 1030000,
                "Reduvia": 1040000}
LINK_ANIM = {1000000: "Dagger a020", 1020000: "Dagger a020", 1040000: "Dagger a020",
             1010000: "Dagger a020 + a103 (Black Knife)", 1030000: "Dagger a020 + a101 (Misericorde)"}


def link_rows() -> list[dict]:
    """Rows for the link signature, the views and `link_groups`: 0-2 one link on three weapons (row 1
    with other citations, stagger and press, and integer gap / escape); 3 the same but escape 13; 4
    the same but hitstop 2.4; 5 Dagger's row 0 for the victims whose poise holds; 6-7 Dagger + Dagger
    and Parrying Dagger + Parrying Dagger, one link; 8 Dagger + Parrying Dagger; 9 row 6 in another
    string; 10 a chain R1' -> R1'' on Dagger alone."""
    def w(name, **kw):
        return {"weapon": name, "weapon_id": LINK_WEAPONS[name], "affinity": None, **kw}
    chain = {"grip": "one", "kind": "chain", "buff": None, "moveset": "plain", "offhand": None, "offhand_id": None,
             "string": None, "from": "r1_1", "to": "r1_2", "via": "r1", "press": 14, "poise": [0.0, 40.0],
             "poise_break": True, "stagger": 0.1, "prior_hits": "own hits", "delay": 0, "gap": 8.0, "escape": 12.0,
             "verdict": "true", "hitstop": 1.0, "robust": True, "cite": {"from_atk_row": 100000, "from_clip": "a020_030000"}}
    pw = {"grip": "one", "kind": "powerstance", "buff": None, "moveset": "powerstance", "string": "paired L1 #1 > paired L1 #2",
          "from": "paired L1 #1 hit 1", "to": "paired L1 #1 hit 2", "poise": [0.0, 6.0], "poise_break": True,
          "prior_hits": "landed", "delay": 0, "gap": 7.2, "escape": 10.0, "verdict": "true", "hitstop": 1.2, "robust": True,
          "deciding": "paired L1 #1 hit 1"}
    return [
        w("Dagger", **chain),
        w("Parrying Dagger", **{**chain, "press": 15, "stagger": 0.3, "gap": 8, "escape": 12,
                                "cite": {"from_atk_row": 100001, "from_clip": "a020_030000"}}),
        w("Black Knife", **chain),
        w("Misericorde", **{**chain, "escape": 13.0}),
        w("Reduvia", **{**chain, "hitstop": 2.4}),
        w("Dagger", **{**chain, "poise": [40.0, None], "poise_break": False, "escape": 0, "verdict": "no", "robust": False}),
        w("Dagger", **pw, offhand="Dagger", offhand_id=1000000),
        w("Parrying Dagger", **pw, offhand="Parrying Dagger", offhand_id=1020000),
        w("Dagger", **pw, offhand="Parrying Dagger", offhand_id=1020000),
        w("Dagger", **{**pw, "string": "R1 #1 > paired L1 #1"}, offhand="Dagger", offhand_id=1000000),
        w("Dagger", **{**chain, "from": "r1_2", "to": "r1_3"}),
    ]


NODE_LINKS = r"""
const fs = require("fs");
const TC = require(process.argv[2]);
const page = fs.readFileSync(process.argv[3], "utf8");
const b64 = page.match(/<script type="application\/octet-stream" id="tc-data">([^<]*)<\/script>/)[1];
(async () => {
  const d = await TC.decode(b64);
  const base = {q: "", kind: null, grip: null, buff: null, moveset: null, verdict: null, offhand: "", pmin: "", pmax: "",
                robust: "any", sort: "weapon", dir: 1, group: "weapon", view: "link"};
  const lines = st => {
    const s = {...base, ...st};
    const sorted = TC.sort(d, TC.filter(d, s), s);
    const c = TC.collapse(d, sorted, s);
    const units = c ? Array.from(c.rows) : Array.from(sorted);
    return {units, members: units.map(i => c ? c.members(i) : [i]), c, sorted};
  };
  const L = lines({}), S = lines({view: "shared"}), A = lines({view: "shared", group: "anim"}), R = lines({view: "rows"});
  const T = lines({verdict: ["true"]});
  const sumOf = (o, i) => TC.summarize(d, o.c.members(i));
  const dChain = L.units.find(i => TC.val(d, "weapon", i) === "Dagger" && TC.val(d, "kind", i) === "chain" && TC.val(d, "from_key", i) === "r1_1");
  const dPw = L.units.find(i => TC.val(d, "weapon", i) === "Dagger" && TC.val(d, "kind", i) === "powerstance");
  const sChain = S.units.find(i => TC.val(d, "kind", i) === "chain" && TC.val(d, "link_weapons", i) === 3);
  const sAnimGroups = Object.fromEntries(TC.groups(d, A.units, "anim_set").entries());
  const out = {
    n: d.n,
    link_lines: L.members.map(m => m.slice().sort((a, b) => a - b)),
    shared_lines: S.members.map(m => m.slice().sort((a, b) => a - b)),
    anim_lines: A.members.map(m => m.slice().sort((a, b) => a - b)),
    rows_lines: R.units.length,
    true_link_lines: T.units.length,
    d_chain: sumOf(L, dChain), d_chain_cells: TC.cells(d, dChain, false, sumOf(L, dChain), "link"),
    d_pw: sumOf(L, dPw), d_pw_cells: TC.cells(d, dPw, false, sumOf(L, dPw), "link"),
    d_pw_detail: TC.detail(d, dPw, sumOf(L, dPw), L.c.members(dPw), "link"),
    s_chain_cells: TC.cells(d, sChain, false, sumOf(S, sChain), "shared"),
    s_chain_detail: TC.detail(d, sChain, sumOf(S, sChain), S.c.members(sChain), "shared"),
    anim_groups: sAnimGroups,
    modes: [TC.mode({group: true}), TC.mode({group: false}), TC.mode({view: "shared", group: "weapon"}), TC.mode({view: "x", group: "x"}),
            TC.mode({view: "rows", group: "anim"})],
    shared_desc: Array.from(TC.sort(d, TC.filter(d, {...base, view: "rows"}), {...base, view: "rows", group: "none", sort: "shared", dir: -1}))
      .map(i => TC.val(d, "link_weapons", i)),
    contexts: [6, 9, 10].map(i => TC.context(d, i)),
    derived: d.derived,
    margins: Array.from({length: d.n}, (_, i) => TC.val(d, "margin", i) ?? null),
    margin_desc: Array.from(TC.sort(d, TC.filter(d, {...base, view: "rows"}), {...base, view: "rows", group: "none", sort: "margin", dir: -1}))
      .map(i => TC.val(d, "margin", i) ?? null),
    margin_asc: Array.from(TC.sort(d, TC.filter(d, {...base, view: "rows"}), {...base, view: "rows", group: "none", sort: "margin", dir: 1}))
      .map(i => TC.val(d, "margin", i) ?? null),
    chain10: TC.cells(d, 10, false),
    pw6: TC.cells(d, 6, false),
    head: TC.HEAD.map(h => [h[0], h[1]]),
  };
  process.stdout.write("TC-LINKS " + JSON.stringify(out) + "\n");
})().catch(e => { console.error(e); process.exit(1); });
"""


def cross_rows_pasted() -> list[dict]:
    """The two cross lines the user could not tell apart (2026-12-03), as the full sweep's rows hold
    them (Alabaster Lord's Sword, `true-combos.db`): Rakshasa's Great Katana's off-hand L1 #2 and #3
    into the right hand's R1, the same but for gap 24 / 23; then that katana's own L1 -> L1' in the
    left hand, a line that differs from them almost everywhere."""
    base = {"weapon": "Alabaster Lord's Sword", "weapon_id": 2140000, "affinity": None, "grip": "one", "kind": "cross",
            "string": None, "buff": None, "moveset": "plain", "offhand": "Rakshasa's Great Katana", "offhand_id": 9070000,
            "requires": None, "poise": [0.0, 115.0], "poise_break": True, "prior_hits": "own hits", "delay": 0,
            "via": "r1", "escape": 25.0, "escape_by": "roll", "verdict": "true", "hitstop": 2.4, "robust": False}
    return [
        {**base, "from": "left_2", "to": "r1_1", "gap": 24.0},
        {**base, "from": "left_3", "to": "r1_1", "gap": 23.0},
        {**base, "weapon": "Rakshasa's Great Katana", "weapon_id": 9070000, "grip": "left", "from": "left_1",
         "to": "left_2", "via": "l1", "poise": [0.0, 228.9], "gap": 30.0, "verdict": "no"},
    ]


NODE_CROSS = r"""
const fs = require("fs");
const TC = require(process.argv[2]);
const page = fs.readFileSync(process.argv[3], "utf8");
const b64 = page.match(/<script type="application\/octet-stream" id="tc-data">([^<]*)<\/script>/)[1];
(async () => {
  const d = await TC.decode(b64);
  const c = [0, 1, 2].map(i => TC.cells(d, i, false));
  const out = {cells: c, diff01: TC.differ(c[0], c[1]), diff02: TC.differ(c[0], c[2]), diff_first: TC.differ(null, c[0]),
               same: TC.differ(c[0], c[0]), steps: ["R1'''''", "2H R2' charged", "paired L1'' hit 2", "R1 > R2'", "off-hand L1"].map(TC.steps),
               head: TC.HEAD.map(h => h[1])};
  process.stdout.write("TC-CROSS " + JSON.stringify(out) + "\n");
})().catch(e => { console.error(e); process.exit(1); });
"""


NODE_CHECK = r"""
const fs = require("fs");
const TC = require(process.argv[2]);
const page = fs.readFileSync(process.argv[3], "utf8");
const b64 = page.match(/<script type="application\/octet-stream" id="tc-data">([^<]*)<\/script>/)[1];
(async () => {
  const d = await TC.decode(b64);
  const base = {q: "", kind: null, grip: null, buff: null, moveset: null, verdict: null, offhand: "", pmin: "", pmax: "",
                robust: "any", sort: "weapon", dir: 1, group: true};
  const run = st => Array.from(TC.sort(d, TC.filter(d, {...base, ...st}), {...base, ...st}));
  const out = {
    n: d.n,
    facets: Object.fromEntries(["kind", "grip", "buff", "moveset", "verdict", "offhand"].map(c => [c, TC.facet(d, c).map(f => [f.label, f.count])])),
    all: run({}),
    only_true: run({verdict: ["true"]}),
    true_tie: run({verdict: ["true", "tie"]}),
    q_dag: run({q: "DAG"}),
    kind_unknown: run({kind: ["warp_cancel"]}),
    grip_both: run({grip: ["both"]}),
    buff_none: run({buff: ["none"]}),
    buff_empty: run({buff: []}),
    buff_null: run({buff: null}),
    every_set_empty: run({kind: [], grip: [], buff: [], moveset: [], verdict: []}),
    buff_roar: run({buff: ["Barbaric Roar"]}),
    moveset_special: run({moveset: ["AttackRightHeavySpecialType 0"]}),
    offhand_estoc: run({offhand: "Estoc"}),
    offhand_none: run({offhand: "none (same weapon)"}),
    poise_45_60: run({pmin: "45", pmax: "60"}),
    poise_300: run({pmin: "300"}),
    poise_to_20: run({pmax: "20"}),
    robust_yes: run({robust: "yes"}),
    robust_no: run({robust: "no"}),
    gap_desc_nogroup: run({sort: "gap", dir: -1, group: false}),
    gap_asc_group: run({sort: "gap", dir: 1, group: true}),
    groups: Object.fromEntries(TC.groups(d, run({})).entries()),
    cells0: TC.cells(d, 0, false),
    cells5: TC.cells(d, 5, false),
    detail5: TC.detail(d, 5),
    cells3: TC.cells(d, 3, true),
  };
  process.stdout.write("TC-RESULT " + JSON.stringify(out) + "\n");
})().catch(e => { console.error(e); process.exit(1); });
"""


NODE_DECODE = r"""
const fs = require("fs");
const TC = require(process.argv[2]);
const page = fs.readFileSync(process.argv[3], "utf8");
const m = page.match(/<script type="application\/octet-stream" id="tc-data">([^<]*)<\/script>/);
if (!m) { console.log("TC-DECODE no tc-data payload in the page"); process.exit(2); }
// A row as the payload holds it: the columns the page works out itself (`derive`) left out.
const row = (d, i) => Object.fromEntries(d.columns.filter(c => !d.derived.includes(c)).map(c => [c, TC.val(d, c, i)])
  .filter(([, v]) => v !== undefined));
TC.decode(m[1]).then(d => {
  const verdict = Object.fromEntries(TC.facet(d, "verdict").map(f => [f.label, f.count]));
  // The lines each view shows with the page's default filter (true rows), and the time it took.
  const lines = {};
  const st0 = {q: "", kind: null, grip: null, buff: null, moveset: null, verdict: ["true"], offhand: "", pmin: "", pmax: "",
               robust: "any", sort: "weapon", dir: 1};
  for (const [view, group] of [["link", "weapon"], ["shared", "none"], ["shared", "anim"], ["rows", "weapon"]]) {
    const t0 = Date.now(), st = {...st0, view, group};
    const sorted = TC.sort(d, TC.filter(d, st), st), c = TC.collapse(d, sorted, st);
    lines[view + "/" + group] = {lines: c ? c.rows.length : sorted.length, ms: Date.now() - t0};
  }
  console.log("TC-DECODE " + JSON.stringify({n: d.n, columns: d.columns.length, width: d.width, verdict, lines,
    first: d.n ? row(d, 0) : null, last: d.n ? row(d, d.n - 1) : null}));
}).catch(e => { console.log("TC-DECODE failed: " + e); process.exit(1); });
"""


def selftest() -> int:
    fails = []

    def check(label, got, want):
        ok = got == want
        print(f"{'ok' if ok else 'FAIL'}  {label}: {got}" + ("" if ok else f" (want {want})"))
        if not ok:
            fails.append(label)

    # Labels: every attack key and `via` value the full sweep of 2026-12-03 wrote (its 6.1 million
    # rows, distinct values of from / to / via read from its SQLite table) gets a label, or is
    # named in `unplaced`.
    vocab_moves = ("2h_bstep_r1 2h_counter 2h_crouch_r1 2h_guard_r1 2h_jump_r1 2h_jump_r2 2h_l1_1 2h_l1_2 2h_l1_3 "
                   "2h_l1_4 2h_l1_5 2h_r1_1 2h_r1_2 2h_r1_3 2h_r1_4 2h_r1_5 2h_r1_6 2h_r2_1 2h_r2_1c 2h_r2_2 2h_r2_2c "
                   "2h_roll_r1 2h_run_r1 2h_run_r2 bstep_r1 counter crouch_r1 guard_attack jump_r1 jump_r2 left_1 left_2 "
                   "left_3 left_4 left_5 left_6 r1_1 r1_2 r1_3 r1_4 r1_5 r1_6 r2_1 r2_1c r2_2 r2_2c roll_r1 run_r1 "
                   "run_r2").split()
    vocab_via = ["l1", "r1", "r2", "r2_substart", "substart"]
    unplaced = []
    got = {(c, k): key_label(c, k) for c in ("from", "to") for k in vocab_moves} | {("via", k): key_label("via", k)
                                                                                   for k in vocab_via}
    check("labels: every key of the full sweep has a label that is not the key, or is listed as unplaced",
          sorted(k for (c, k), v in got.items() if (v is None or v == k) and k not in unplaced), [])
    check("labels: the families",
          [key_label("from", k) for k in ("r1_2", "r2_1", "r2_1c", "2h_r2_2c", "bstep_r1", "2h_jump_r2", "left_1",
                                          "2h_l1_3", "counter", "2h_counter", "guard_attack", "2h_guard_r1", "run_r2")],
          ["R1'", "R2", "R2 charged", "2H R2' charged", "backstep R1", "2H jump R2", "off-hand L1",
           "2H L1''", "guard counter", "2H guard counter", "guard R1", "2H guard R1", "running R2"])
    check("labels: a string's n-th attack is its button with n - 1 primes, in sweep-written text too",
          (key_label("from", "r1_6"), primed("2H R1 #1 > R2 #2"), primed("paired L1 #3 hit 2"), primed(None),
           primed("Kick opening")),
          ("R1'''''", "2H R1 > R2'", "paired L1'' hit 2", None, "Kick opening"))
    check("labels: via", [key_label("via", k) for k in vocab_via],
          ["L1", "R1", "R2", "R2 (SubStart lead-in)", "R1 (SubStart lead-in)"])
    check("labels: a key's hit index stays; a label, an unknown key and another column are left alone",
          (key_label("to", "r2_1c hit 3"), key_label("from", "R2 #1 hit 1"), key_label("from", "r1_7"),
           key_label("to", "Black Flame Tornado tap"), key_label("weapon", "r1_1"), key_label("via", None)),
          ("R2 charged hit 3", None, None, None, None, None))
    lab = relabel({"kind": "substart", "from": "r2_1", "to": "r1_2", "via": "substart", "gap": 1})
    check("relabel: labels in place, each raw value in <column>_key right after it",
          list(lab.items()), [("kind", "substart"), ("from", "R2"), ("from_key", "r2_1"), ("to", "R1'"),
                              ("to_key", "r1_2"), ("via", "R1 (SubStart lead-in)"), ("via_key", "substart"), ("gap", 1)])
    check("relabel: a labelled row and a row without the columns are returned as they are",
          (relabel(lab) == lab, relabel({"weapon": "x"})), (True, {"weapon": "x"}))

    raw = synthetic_rows()
    rows = [relabel(r) for r in raw]
    enc = encode(rows)
    check("encode keeps every row", enc["n"], len(rows))
    check("columns in order of first appearance, the unknown one included",
          enc["columns"][:3] + enc["columns"][-1:], ["weapon_id", "affinity", "delay", "mystery_column"])
    def rows_of(e):
        return [{c: e["dicts"][j][e["idx"][j][i] - 1] for j, c in enumerate(e["columns"]) if e["idx"][j][i]}
                for i in range(e["n"])]

    check("encode round-trips every row exactly", rows_of(enc) == [json.loads(json.dumps(r)) for r in rows], True)
    check("1, 1.0 and True stay distinct values", _key(1) != _key(1.0) != _key(True) and len({_key(1), _key(True)}) == 2, True)
    page = render(enc, "selftest", "synthetic rows")
    check("payload unpacks to the encoding", rows_of(unpack(payload_of(page))) == rows_of(json.loads(json.dumps(
        {**enc, "idx": [a.tolist() for a in enc["idx"]]}))), True)
    check("the page names no foreign script or stylesheet", re.search(r'<(script|link)[^>]+(src|href)=', page) is None, True)
    check("no literal </body> before the end (the page server's reload script goes there)", page.count("</body>"), 1)

    # The full sweep's page failed because its rows went in as one JSON text of 641 million
    # characters, past the 2**29 - 24 a V8 string can hold. The text the browser has to make a string
    # of must not grow with the row count: the same rows repeated 3000 times change only the digits of
    # the row count and the arrays' offsets in the header (one JSON text of them was 18000 rows long).
    many = rows * 3000
    big = encode(many)
    head_small = unpack_parts(payload_of(page))[0]
    big_page = render(big, "selftest", "repeated rows")
    head_big, big_dec = unpack_parts(payload_of(big_page))
    check("the page's text part does not grow with the row count (18000 rows vs 6: under 200 more characters)",
          (len(head_big) - len(head_small) < 200, big_dec["n"]), (True, len(many)))
    check("18000 repeated rows round-trip", rows_of(big_dec)[-6:] == rows_of(unpack(payload_of(page))), True)
    wide = encode([{"w": i, "x": i % 7} for i in range(70_000)] + [{"y": "late"}])
    check("index width widens with the dictionary (70000 distinct: 4 bytes; 7: 1 byte; a late column: 1 byte)",
          [a.itemsize for a in wide["idx"]], [4, 1, 1])
    wide_dec = unpack(pack(wide))
    check("widened indices round-trip, absent values included",
          (wide_dec["idx"][0][69_999], wide_dec["dicts"][0][wide_dec["idx"][0][69_999] - 1], wide_dec["idx"][0][70_000],
           wide_dec["idx"][2][:2], wide_dec["idx"][2][70_000]), (70_000, 69_999, 0, [0, 0], 1))
    mid = encode([{"w": i} for i in range(300)])
    check("300 distinct values take 2-byte indices", (mid["idx"][0].itemsize, unpack(pack(mid))["idx"][0][-1]), (2, 300))
    global MAX_JS_STRING
    saved, MAX_JS_STRING = MAX_JS_STRING, 100
    try:
        pack(enc)
        refused = None
    except SystemExit as e:
        refused = str(e)
    finally:
        MAX_JS_STRING = saved
    check("a header past the browser's string limit is refused, not written", bool(refused and "string limit" in refused), True)

    # SQLite: a --full directory of synthetic rows with an unknown key, mixed types and nested values.
    with tempfile.TemporaryDirectory() as td:
        full = Path(td, "full")
        full.mkdir()
        (full / "meta.json").write_text(json.dumps({"stamp": "abc123", "buffs": True, "all": False, "weapons": [1000000]}))
        extra = [{"weapon": "Dagger", "kind": "chain", "verdict": "true", "mixed": 1, "nested": {"a": [1, {"b": None}]}},
                 {"weapon": "Dagger", "kind": "new_kind", "verdict": "no", "mixed": "text", "late_key": 2.5}]
        srows = raw + extra
        with gzip.open(full / "w1000000.jsonl.gz", "wt", encoding="utf-8") as fh:
            fh.write("".join(json.dumps(r) + "\n" for r in srows[:4]))
        with gzip.open(full / "w14000000.jsonl.gz", "wt", encoding="utf-8") as fh:
            fh.write("".join(json.dumps(r) + "\n" for r in srows[4:]))
        out = Path(td, "db", "t.db")
        got = to_sqlite([full], out, batch=3)
        db = sqlite3.connect(out)
        try:
            check("sqlite: every source row, the leftovers gone",
                  (got["read"], db.execute("SELECT count(*) FROM combos").fetchone()[0], sorted(p.name for p in out.parent.iterdir())),
                  (len(srows), len(srows), ["t.db"]))
            info = {r[1]: r[2] for r in db.execute("PRAGMA table_info(combos)")}
            check("sqlite: columns typed from their values (gap int and float: REAL; mixed number and text: no type)",
                  {c: info.get(c) for c in ("weapon", "weapon_id", "gap", "robust", "poise", "buff", "mystery_column", "mixed", "late_key")},
                  {"weapon": "TEXT", "weapon_id": "INTEGER", "gap": "REAL", "robust": "INTEGER", "poise": "TEXT", "buff": "TEXT",
                   "mystery_column": "TEXT", "mixed": "", "late_key": "REAL"})
            check("sqlite: a column first seen in the last row is there",
                  db.execute("SELECT weapon, late_key FROM combos WHERE late_key IS NOT NULL").fetchall(), [("Dagger", 2.5)])
            check("sqlite: nested values query as JSON",
                  (db.execute("SELECT json_extract(mystery_column, '$.frames[1]') FROM combos WHERE kind = 'warp_cancel'").fetchone()[0],
                   db.execute("SELECT json_extract(nested, '$.a[1].b') IS NULL, json_extract(nested, '$.a[0]') FROM combos "
                              "WHERE nested IS NOT NULL").fetchone(),
                   db.execute("SELECT count(*) FROM combos WHERE json_extract(buff, '$.skills[0]') = 'Barbaric Roar'").fetchone()[0]),
                  (2, (1, 1), 1))
            check("sqlite: mixed values kept as given", db.execute("SELECT typeof(mixed), mixed FROM combos WHERE mixed IS NOT NULL "
                                                                    "ORDER BY rowid").fetchall(), [("integer", 1), ("text", "text")])
            back = [dict(zip([d[0] for d in cur.description], r)) for cur in [db.execute("SELECT * FROM combos ORDER BY rowid")]
                    for r in cur.fetchall()]
            src0 = raw[0]
            check("sqlite: a row round-trips (booleans as 0/1, lists as JSON)",
                  {k: back[0][k] for k in ("weapon", "gap", "escape", "robust", "poise", "cite")},
                  {"weapon": src0["weapon"], "gap": 8.0, "escape": 10.0, "robust": 1,
                   "poise": "[0.0,40.5]", "cite": json.dumps(src0["cite"], separators=(",", ":"))})
            cols = [r[1] for r in db.execute("PRAGMA table_info(combos)")]
            check("sqlite: from / to / via hold labels and the raw keys sit beside them",
                  ([b.get(k) for b in back[:3] for k in ("from", "from_key", "to", "to_key", "via", "via_key")],
                   cols[cols.index("from"):cols.index("from") + 6]),
                  (["R1", "r1_1", "R1'", "r1_2", "R1", "r1"] * 2
                   + ["R1", "r1_1", "off-hand L1", "left_1", "L1", "l1"],
                   ["from", "from_key", "to", "to_key", "via", "via_key"]))
            check("sqlite: a label the sweep wrote is primed, its _key the text as written; an unknown key stays raw",
                  db.execute("SELECT \"from\", from_key, \"to\", to_key FROM combos WHERE kind IN ('special_r2', 'warp_cancel') "
                             "ORDER BY rowid").fetchall(),
                  [("R2 hit 1", "R2 #1 hit 1", "R2 hit 2", "R2 #1 hit 2"), ("R2", "r2_1", "<i>r1_1</i>", "<i>r1_1</i>")])
            check("sqlite: true_combos view", db.execute("SELECT count(*) FROM true_combos").fetchone()[0],
                  sum(r.get("verdict") == "true" for r in srows))
            idx = {r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type = 'index'")}
            check("sqlite: indexes on the filter columns it has",
                  sorted(i.removeprefix("combos_") for i in idx), sorted(["weapon", "weapon_id", "kind", "grip", "buff", "moveset",
                                                                          "offhand", "verdict", "robust", "skill", "ash", "link_id",
                                                                          "link_groups_link_id", "link_groups_verdict",
                                                                          "link_groups_weapon_count"]))
            plan = " ".join(str(r) for r in db.execute("EXPLAIN QUERY PLAN SELECT * FROM combos WHERE verdict = 'true'"))
            check("sqlite: a verdict filter uses its index", "combos_verdict" in plan, True)
            meta = dict(db.execute("SELECT key, value FROM meta"))
            check("sqlite: meta holds meta.json's stamp and flags and the row count",
                  (json.loads(meta["stamp"]), json.loads(meta["buffs"]), json.loads(meta["all"]), json.loads(meta["rows"])),
                  ("abc123", True, False, len(srows)))
        finally:
            db.close()
        out2 = Path(td, "t2.db")
        got2 = to_sqlite([full], out2, verdicts={"true"})
        check("sqlite: --verdicts keeps only those rows", (got2["read"], got2["rows"]), (len(srows), got["rows"] - 3))

    # Shared links: the signature, `Links`, the animation sets, the page's columns and the database's
    # link tables and views, over `link_rows`.
    lr = link_rows()
    rl = [relabel(r) for r in lr]
    sig = [signature_digest(r) for r in rl]
    check("signature: one link on three weapons whatever their citations, stagger, press and int / float numbers",
          (sig[0] == sig[1] == sig[2], signature_values(rl[0]) == signature_values(rl[1])), (True, True))
    check("signature: a different escape, hitstop or victim side splits it",
          (sig[3] != sig[0], sig[4] != sig[0], sig[5] != sig[0], len({sig[3], sig[4], sig[5]})), (True, True, True, 3))
    check("signature: an off-hand that is the row's own weapon is one value, another off-hand or string splits",
          (sig[6] == sig[7], sig[8] != sig[6], sig[9] != sig[6],
           signature_values(rl[7])[SIGNATURE_COLUMNS.index("offhand")]), (True, True, True, SAME_WEAPON))
    check("signature: the same-weapon test goes by id, else by name",
          (same_weapon_offhand({"weapon": "A", "weapon_id": 1, "offhand": "A", "offhand_id": 2}),
           same_weapon_offhand({"weapon": "A", "offhand": "A"}), same_weapon_offhand({"weapon": "A", "offhand": None})),
          (False, True, False))
    links = Links()
    ann = [annotate(r, links, LINK_ANIM) for r in rl]
    check("links: ids in order of first appearance", [r["link_id"] for r in ann], [1, 1, 1, 2, 3, 4, 5, 5, 6, 7, 8])
    check("links: weapons per row's link", links.row_counts(), [3, 3, 3, 1, 1, 1, 2, 2, 1, 1, 1])
    check("annotate: anim_set right after weapon_id, link_id last",
          (list(ann[0])[:4], list(ann[0])[-1], ann[2]["anim_set"]),
          (["weapon", "weapon_id", "anim_set", "affinity"], "link_id", "Dagger a020 + a103 (Black Knife)"))
    grp = list(links.groups(LINK_ANIM))
    check("links: groups (id, first row, weapons, rows, names, animation sets)", (grp[0], grp[4]),
          ((1, 0, 3, 3, '["Dagger", "Parrying Dagger", "Black Knife"]', '["Dagger a020", "Dagger a020 + a103 (Black Knife)"]'),
           (5, 6, 2, 2, '["Dagger", "Parrying Dagger"]', '["Dagger a020"]')))
    wp = {1000000: {"wepmotionCategory": 20, "spAtkcategory": 0, "wepType": 1},
          1010000: {"wepmotionCategory": 20, "spAtkcategory": 103, "wepType": 1},
          1020000: {"wepmotionCategory": 20, "spAtkcategory": 0, "wepType": 1},
          1030000: {"wepmotionCategory": 20, "spAtkcategory": 101, "wepType": 1},
          2000000: {"wepmotionCategory": 23, "spAtkcategory": 0, "wepType": 3},
          1000100: {"wepmotionCategory": 20, "spAtkcategory": 0, "wepType": 1}}
    wn = {1000000: "Dagger", 1010000: "Black Knife", 1020000: "Parrying Dagger", 1030000: "Misericorde",
          2000000: "Longsword", 1000100: "Heavy Dagger"}
    a_of, a_info = anim_sets_of(wp, wn, {1: "Dagger", 3: "Straight Sword"}, bound=lambda sp: sp == 103)
    check("anim sets: (wepmotionCategory, spAtkcategory) named by class and TAE; an unbound spAtkcategory falls through",
          (a_of, a_info["Dagger a020"]["weapons"], a_info["Dagger a020 + a103 (Black Knife)"]["spAtkcategory"]),
          ({1000000: "Dagger a020", 1010000: "Dagger a020 + a103 (Black Knife)", 1020000: "Dagger a020",
            1030000: "Dagger a020", 2000000: "Straight Sword a023", 1000100: "Dagger a020"},
           ["Dagger", "Parrying Dagger", "Misericorde"], 103))
    try:
        live_of, _ = anim_sets_of_regulation()
    except Exception as e:  # no regulation.bin on this machine
        print(f"SKIP  anim sets from the installed regulation: {e}")
    else:
        check("anim sets from the regulation: Dagger and Parrying Dagger share one, Black Knife adds its a103",
              (live_of[1000000], live_of[1020000] == live_of[1000000], live_of[1010000]),
              ("Dagger a020", True, "Dagger a020 + a103 (Black Knife)"))
    e2 = Encoder()
    e2.add({"a": 1})
    e2.add({"a": 2})
    e2.add_column("late", [5, None])
    try:
        e2.add_column("short", [1])
        short = None
    except ValueError as e:
        short = str(e)
    check("encoder: a column added after the rows, absent values included; a wrong length refused",
          (unpack(pack(e2.result()))["idx"][1], bool(short and "1 values for 2 rows" in short)), ([1, 0], True))
    with tempfile.TemporaryDirectory() as td:
        lfull = Path(td, "links")
        lfull.mkdir()
        with gzip.open(lfull / "w1000000.jsonl.gz", "wt", encoding="utf-8") as fh:
            fh.write("".join(json.dumps(r) + "\n" for r in lr))
        lenc, lsub = build([lfull], None, LINK_ANIM)
        ldec = unpack(pack(lenc))
        lcols = ldec["columns"]
        lvals = lambda c: [ldec["dicts"][lcols.index(c)][k - 1] if k else None for k in ldec["idx"][lcols.index(c)]]  # noqa: E731
        check("page: link_id, link_weapons and anim_set columns",
              ("link_id" in lcols, lcols[-1], lvals("link_weapons"), lvals("anim_set")[2], "8 distinct links" in lsub),
              (True, "link_weapons", [3, 3, 3, 1, 1, 1, 2, 2, 1, 1, 1], "Dagger a020 + a103 (Black Knife)", True))
        link_page = render(lenc, "selftest links", lsub)
        ldb = Path(td, "links.db")
        lgot = to_sqlite([lfull], ldb, anim_of=LINK_ANIM, anim_info={
            "Dagger a020": {"wepmotionCategory": 20, "spAtkcategory": 0, "classes": "Dagger", "weapons": ["Dagger"]},
            "Dagger a020 + a103 (Black Knife)": {"wepmotionCategory": 20, "spAtkcategory": 103, "classes": "Dagger",
                                                 "weapons": ["Black Knife"]},
            "Unused a999": {"wepmotionCategory": 999, "spAtkcategory": 0, "classes": "x", "weapons": []}})
        db = sqlite3.connect(ldb)
        try:
            check("sqlite: link_groups, the query the user runs",
                  db.execute("SELECT weapon_count, weapons, anim_sets, kind, \"from\", offhand, gap, \"escape\", hitstop "
                             "FROM link_groups WHERE verdict = 'true' ORDER BY weapon_count DESC, link_id LIMIT 2").fetchall(),
                  [(3, '["Dagger", "Parrying Dagger", "Black Knife"]', '["Dagger a020", "Dagger a020 + a103 (Black Knife)"]',
                    "chain", "R1", None, 8.0, 12.0, 1.0),
                   (2, '["Dagger", "Parrying Dagger"]', '["Dagger a020"]', "powerstance", "paired L1 hit 1", SAME_WEAPON,
                    7.2, 10.0, 1.2)])
            check("sqlite: one link_groups row per link, rows counted",
                  (lgot["links"], db.execute("SELECT count(*), sum(row_count) FROM link_groups").fetchone()), (8, (8, 11)))
            cols = [r[1] for r in db.execute("PRAGMA table_info(combos)")]
            check("sqlite: anim_set after weapon_id, link_id there, link_weapons last, per row",
                  (cols[cols.index("weapon_id") + 1], ("link_id" in cols, cols[-1]),
                   [r[0] for r in db.execute("SELECT link_weapons FROM combos ORDER BY rowid")]),
                  ("anim_set", (True, "link_weapons"), [3, 3, 3, 1, 1, 1, 2, 2, 1, 1, 1]))
            check("sqlite: links view, one row per weapon's link with its off-hands, poise ranges and strings",
                  db.execute("SELECT weapon, kind, row_count, offhand_count, offhands, poise_count, poise_ranges, context_count, "
                             "contexts, verdicts, true_rows, gap_min, escape_min, escape_max FROM links WHERE weapon = 'Dagger' "
                             "ORDER BY kind, \"from\"").fetchall(),
                  [("Dagger", "chain", 2, 1, "[null]", 2, "[[0.0,40.0],[40.0,null]]", 1, '["(none)"]', "true,no", 1, 8.0, 0.0, 12.0),
                   ("Dagger", "chain", 1, 1, "[null]", 1, "[[0.0,40.0]]", 1, '["(none)"]', "true", 1, 8.0, 12.0, 12.0),
                   ("Dagger", "powerstance", 3, 2, '["Dagger","Parrying Dagger"]', 1, "[[0.0,6.0]]", 2,
                    '["paired L1 > paired L1\' [powerstance]","R1 > paired L1 [powerstance]"]', "true", 3, 7.2, 10.0, 10.0)])
            check("sqlite: links over every row, true_links over the true ones",
                  (db.execute("SELECT count(*) FROM links").fetchone()[0], db.execute("SELECT count(*) FROM true_links").fetchone()[0]),
                  (8, 8))
            check("sqlite: anim_sets, the sets the table's weapons are in",
                  db.execute("SELECT anim_set, spAtkcategory, weapon_count, weapons FROM anim_sets ORDER BY anim_set").fetchall(),
                  [("Dagger a020", 0, 3, '["Dagger", "Parrying Dagger", "Reduvia"]'),
                   ("Dagger a020 + a103 (Black Knife)", 103, 1, '["Black Knife"]')])
        finally:
            db.close()

    node = shutil.which("node")
    if not node:
        print("SKIP  the page's own filter code: no node on PATH")
    else:
        with tempfile.TemporaryDirectory() as td:
            core, pg, chk = Path(td, "core.js"), Path(td, "page.html"), Path(td, "check.js")
            core.write_text(CORE_JS)
            pg.write_text(page)
            chk.write_text(NODE_CHECK)
            ui = Path(td, "ui.js")
            ui.write_text(UI_JS)
            p = subprocess.run([node, "--check", str(ui)], capture_output=True, text=True, timeout=NODE_TIMEOUT_S)
            check("node: the page's UI code parses", (p.returncode, p.stderr.strip()), (0, ""))
            bigp = Path(td, "big.html")
            bigp.write_text(big_page)
            rc, out = node_decode(bigp, node)
            o = json.loads(out) if rc == 0 else {"error": out}
            want_first, want_last = (json.loads(json.dumps(r)) for r in (many[0], many[-1]))
            check("node: the 18000-row page unpacks, first and last rows exact",
                  (o.get("n"), o.get("first") == want_first, o.get("last") == want_last, o.get("verdict")),
                  (len(many), True, True, {"true": 12000, "not true": 3000, "tie": 3000}))
            p = subprocess.run([node, str(chk), str(core), str(pg)], capture_output=True, text=True, timeout=NODE_TIMEOUT_S)
            if p.returncode:
                print(p.stderr)
                check("node ran the page's code", p.returncode, 0)
            else:
                # A version-manager shim in front of node (proto) can print its own line to stdout,
                # so the result is the marked line.
                res = [ln for ln in p.stdout.splitlines() if ln.startswith("TC-RESULT ")]
                check("node: one result line", len(res), 1)
                o = json.loads(res[-1][len("TC-RESULT "):])
                idx = lambda *names: sorted(names)  # noqa: E731
                check("node: rows unpacked", o["n"], len(rows))
                check("node: kind facet, the unknown kind included",
                      sorted(o["facets"]["kind"]), sorted([["chain", 2], ["cross", 1], ["special_r2", 1], ["skill", 1], ["warp_cancel", 1]]))
                check("node: grip facet", sorted(o["facets"]["grip"]), [["both", 2], ["one", 4]])
                check("node: buff facet with none and an absent column",
                      sorted(o["facets"]["buff"]), [["(absent)", 1], ["Barbaric Roar", 1], ["none", 4]])
                check("node: moveset facet", sorted(o["facets"]["moveset"]),
                      [["(absent)", 1], ["AttackRightHeavySpecialType 0", 1], ["plain", 4]])
                check("node: verdict facet", sorted(o["facets"]["verdict"]), [["not true", 1], ["tie", 1], ["true", 4]])
                check("node: offhand facet", sorted(o["facets"]["offhand"]),
                      [["(absent)", 1], ["Estoc", 1], ["none (same weapon)", 4]])
                check("node: no filter keeps every row", sorted(o["all"]), list(range(len(rows))))
                check("node: verdict true only", sorted(o["only_true"]), idx(0, 3, 4, 5))
                check("node: verdict true and tie", sorted(o["true_tie"]), idx(0, 2, 3, 4, 5))
                check("node: weapon text, any case", sorted(o["q_dag"]), idx(0, 1, 2))
                check("node: the unknown kind filters", o["kind_unknown"], [5])
                check("node: grip both", sorted(o["grip_both"]), idx(3, 5))
                check("node: buff none (the absent column is not none)", sorted(o["buff_none"]), idx(0, 1, 2, 4))
                check("node: buff with every box unticked ({buff: []}) keeps the rows {buff: null} keeps",
                      (o["buff_empty"], len(o["buff_empty"])), (o["buff_null"], len(rows)))
                check("node: every set filter empty filters nothing", sorted(o["every_set_empty"]), list(range(len(rows))))
                check("node: the link reads in labels, a primed step with its press in words", o["cells0"][4],
                      'R1 <span class="arrow">&rarr;</span> R1&#39; (2nd)')
                check("node: via chip in labels", 'via R1</span>' in o["cells0"][5], True)
                check("node: buff Barbaric Roar", o["buff_roar"], [3])
                check("node: moveset", o["moveset_special"], [3])
                check("node: off-hand Estoc", o["offhand_estoc"], [2])
                check("node: off-hand none", sorted(o["offhand_none"]), idx(0, 1, 3, 4))
                check("node: poise 45-60 overlaps the open range and the skill's", sorted(o["poise_45_60"]), idx(1, 3, 4))
                check("node: poise from 300: open range, skill's 540", sorted(o["poise_300"]), idx(1, 4))
                check("node: poise to 20", sorted(o["poise_to_20"]), idx(0, 2, 3, 4))
                check("node: robust only", sorted(o["robust_yes"]), idx(0, 3, 4))
                check("node: not robust (absent counts as not)", sorted(o["robust_no"]), idx(1, 2, 5))
                check("node: gap descending, stable on ties", o["gap_desc_nogroup"], [4, 2, 0, 1, 3, 5])
                check("node: grouped by weapon, then gap", o["gap_asc_group"], [3, 0, 1, 2, 4, 5])
                check("node: groups count rows and true rows", o["groups"],
                      {"Battle Axe": {"rows": 1, "true": 1}, "Dagger": {"rows": 3, "true": 1},
                       "Halberd": {"rows": 1, "true": 1}, "Zweihander <b>": {"rows": 1, "true": 1}})
                check("node: an unknown kind renders", "warp_cancel" in o["cells5"][3], True)
                check("node: names are escaped", "Zweihander &lt;b&gt;" in o["cells5"][1] and "&lt;i&gt;r1_1" in o["cells5"][4], True)
                check("node: an unknown column renders in the detail", "mystery_column" in o["detail5"] and "frames" in o["detail5"], True)
                check("node: a row with no cite says so", "(none)" in o["detail5"], True)
                check("node: buff, moveset and poise chips", all(s in o["cells3"][5] for s in
                      ("buff: Barbaric Roar", "AttackRightHeavySpecialType 0", "poise 0-150 (breaks)", "landed")), True)
                check("node: string shown in the link", "R2</span> R2 hit 1" in o["cells3"][4], True)
            lpg, lchk = Path(td, "links.html"), Path(td, "links.js")
            lpg.write_text(link_page)
            lchk.write_text(NODE_LINKS)
            p = subprocess.run([node, str(lchk), str(core), str(lpg)], capture_output=True, text=True, timeout=NODE_TIMEOUT_S)
            res = [ln for ln in p.stdout.splitlines() if ln.startswith("TC-LINKS ")]
            if p.returncode or not res:
                print(p.stderr)
                check("node ran the link page's code", p.returncode, 0)
            else:
                o = json.loads(res[-1][len("TC-LINKS "):])
                check("node links: one line per weapon's link: Dagger's poise sides fold, its powerstance off-hands and strings fold",
                      o["link_lines"], [[2], [0, 5], [6, 8, 9], [10], [3], [1], [7], [4]])
                check("node links: one line per link across weapons (escape and hitstop differences stay apart)",
                      o["shared_lines"], [[0, 1, 2], [5], [6, 7], [8], [9], [10], [3], [4]])
                check("node links: across weapons within an animation set (Black Knife's a103 set apart)",
                      o["anim_lines"], [[0, 1], [5], [6, 7], [8], [9], [10], [4], [3], [2]])
                check("node links: every row, and true rows by weapon's link", (o["rows_lines"], o["true_link_lines"]), (11, 8))
                s = o["d_chain"]
                check("node links: a line's summary: poise ranges, verdicts, ranges, robust count",
                      (s["n"], s["poise"], s["verdicts"], s["escape"], s["shared"], s["robust"], s["offhands"]),
                      (2, ["0-40", "40+"], {"true": 1, "not true": 1}, [0, 12], [1, 3], 1, ["none (same weapon)"]))
                c = o["d_chain_cells"]
                check("node links: its cells: a poise-range count chip, verdict counts, escape range, the margin of the row "
                      "that staggers (the other has none), robust 1/2, on-weapons range",
                      ("2 poise ranges" in c[5], c[9], c[7], c[8], c[11], c[12]),
                      (True, "true 1, not true 1", "0&ndash;12", "+4", "1/2", "1&ndash;3"))
                c = o["d_pw_cells"]
                check("node links: off-hand and string counts, the single poise range as its own chip, no string in the link",
                      ("2 off-hands" in c[5], "2 strings" in c[5], "poise 0-6 (breaks)" in c[5], 'class="str"' in c[4],
                       o["d_pw"]["offhands"], o["d_pw"]["contexts"]),
                      (True, True, True, False, ["Dagger", "Parrying Dagger"],
                       ["paired L1 > paired L1' [powerstance]", "R1 > paired L1 [powerstance]"]))
                check("node links: the detail lists the line's rows", ("3 rows in this line" in o["d_pw_detail"],
                      o["d_pw_detail"].count("<tr><td>")), (True, 3))
                check("node links: a shared line names its weapons, the detail lists them all",
                      ("<b>3 weapons</b>: Black Knife, Dagger, Parrying Dagger" in o["s_chain_cells"][1],
                       "3 weapons share this link" in o["s_chain_detail"]), (True, True))
                check("node links: animation-set headers count lines, true lines and weapons", o["anim_groups"],
                      {"Dagger a020": {"rows": 7, "true": 6, "weapons": 2},
                       "Dagger a020 + a101 (Misericorde)": {"rows": 1, "true": 1, "weapons": 1},
                       "Dagger a020 + a103 (Black Knife)": {"rows": 1, "true": 1, "weapons": 1}})
                check("node links: modes, from an old hash's group true / false too",
                      o["modes"], [{"view": "link", "group": "weapon"}, {"view": "link", "group": "none"},
                                   {"view": "shared", "group": "none"}, {"view": "link", "group": "weapon"},
                                   {"view": "rows", "group": "anim"}])
                check("node links: sorted by on-weapons, most first", o["shared_desc"], [3, 3, 3, 2, 2, 1, 1, 1, 1, 1, 1])
                check("node links: a row's string and moveset as one label", o["contexts"],
                      ["paired L1 > paired L1' [powerstance]", "R1 > paired L1 [powerstance]", "(none)"])
                # margin = escape - gap (`derive`), absent where escape is 0 (row 5: nothing locked him).
                check("node links: margin worked out per row, absent with no escape, kept out of the rows as written",
                      (o["margins"], o["derived"]), ([4, 4, 4, 5, 4, None, 2.8, 2.8, 2.8, 2.8, 4], ["margin"]))
                check("node links: sorted by margin either way, rows without one last",
                      (o["margin_desc"], o["margin_asc"]),
                      ([5, 4, 4, 4, 4, 4, 2.8, 2.8, 2.8, 2.8, None], [2.8, 2.8, 2.8, 2.8, 4, 4, 4, 4, 4, 5, None]))
                hk = [h[1] for h in o["head"]]
                c = o["chain10"]
                check("node links: a chain row: right hand named, both steps in words, margin +4, own hits explained",
                      (c[hk.index("weapon")], c[hk.index("link")], c[hk.index("margin")],
                       "Counts only the first attack&#39;s own hits" in c[hk.index("cond")],
                       "The next attack of the same string" in c[hk.index("kind")]),
                      ('<span class="hand">right hand:</span> Dagger',
                       'R1&#39; (2nd) <span class="arrow">&rarr;</span> R1&#39;&#39; (3rd)', "+4", True, True))
                c = o["pw6"]
                check("node links: a powerstance row: right hand named, its string's step in words, margin +2.8, the "
                      "off-hand chip says it powerstances",
                      (c[hk.index("weapon")], '<span class="str">paired L1 &gt; paired L1&#39; (2nd)</span>' in c[hk.index("link")],
                       c[hk.index("margin")], "powerstances with" in c[hk.index("cond")]),
                      ('<span class="hand">right hand:</span> Dagger', True, "+2.8", True))
            cpg, cchk = Path(td, "cross.html"), Path(td, "cross.js")
            cpg.write_text(render(encode([relabel(r) for r in cross_rows_pasted()]), "selftest cross", "pasted lines"))
            cchk.write_text(NODE_CROSS)
            p = subprocess.run([node, str(cchk), str(core), str(cpg)], capture_output=True, text=True, timeout=NODE_TIMEOUT_S)
            res = [ln for ln in p.stdout.splitlines() if ln.startswith("TC-CROSS ")]
            if p.returncode or not res:
                print(p.stderr)
                check("node ran the cross page's code", p.returncode, 0)
            else:
                o = json.loads(res[-1][len("TC-CROSS "):])
                hk = o["head"]
                c0, c1, c2 = o["cells"]
                check("node cross: the user's two lines: right-hand weapon, the off-hand's 2nd / 3rd L1 into R1, "
                      "true by 1 and by 2 frames",
                      ([c[hk.index(k)] for c in (c0, c1) for k in ("weapon", "link", "gap", "margin")],
                       "off-hand: Rakshasa&#39;s Great Katana" in c0[hk.index("cond")],
                       "its L1 is its own off-hand swing" in c0[hk.index("cond")]),
                      (['<span class="hand">right hand:</span> Alabaster Lord&#39;s Sword',
                        'off-hand L1&#39; (2nd) <span class="arrow">&rarr;</span> R1', "24", "+1",
                        '<span class="hand">right hand:</span> Alabaster Lord&#39;s Sword',
                        'off-hand L1&#39;&#39; (3rd) <span class="arrow">&rarr;</span> R1', "23", "+2"], True, True))
                check("node cross: lines that differ only in the step and gap mark exactly link, gap and margin; a line "
                      "that differs almost everywhere, the first line of a group and an equal line mark none",
                      ([hk[k] for k in o["diff01"]], o["diff02"], o["diff_first"], o["same"]),
                      (["link", "gap", "margin"], [], [], []))
                check("node cross: the off-hand's own L1 into L1' names the left hand",
                      (c2[hk.index("weapon")], c2[hk.index("link")], c2[hk.index("margin")]),
                      ('<span class="hand">left hand:</span> Rakshasa&#39;s Great Katana',
                       'off-hand L1 <span class="arrow">&rarr;</span> off-hand L1&#39; (2nd)', "-5"))
                check("node cross: a step's press in words", o["steps"],
                      ["R1''''' (6th)", "2H R2' (2nd) charged", "paired L1'' (3rd) hit 2", "R1 > R2' (2nd)", "off-hand L1"])
    print(f"{len(fails)} failed" if fails else "selftest ok")
    return 1 if fails else 0


def node_decode(page_path: Path, node: str | None = None) -> tuple[int, str]:
    """(exit code, output) of the page's own `decode` run under node on a page file's payload, with a
    heap large enough for a full sweep's table."""
    node = node or shutil.which("node")
    if not node:
        return 127, "no node on PATH"
    with tempfile.TemporaryDirectory() as td:
        core, chk = Path(td, "core.js"), Path(td, "decode.js")
        core.write_text(CORE_JS)
        chk.write_text(NODE_DECODE)
        p = subprocess.run([node, "--max-old-space-size=8192", str(chk), str(core), str(page_path)],
                           capture_output=True, text=True, timeout=NODE_TIMEOUT_S)
    res = [ln for ln in p.stdout.splitlines() if ln.startswith("TC-DECODE ")]
    return p.returncode, (res[-1][len("TC-DECODE "):] if res else (p.stdout + p.stderr).strip())


def main() -> int:
    if "--selftest" in sys.argv[1:]:
        return selftest()
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("inputs", nargs="*", type=Path, help="--full directories or JSON-lines table files (.jsonl, .jsonl.gz)")
    ap.add_argument("--out", type=Path, help="the HTML page to write")
    ap.add_argument("--sqlite", type=Path, metavar="OUT.db", help="write the rows to this SQLite database instead of a page")
    ap.add_argument("--node-check", type=Path, metavar="PAGE",
                    help="unpack a written page's rows with the page's own code under node and print what it got")
    ap.add_argument("--sharing", action="store_true",
                    help="print how many weapons share the true links of the inputs (`sharing`) instead of writing")
    ap.add_argument("--title", default="True combos")
    ap.add_argument("--verdicts", help="comma-separated verdicts to keep (default every row)")
    a = ap.parse_args()
    if a.node_check:
        rc, out = node_decode(a.node_check)
        print(out)
        return rc
    if a.sharing:
        if not a.inputs:
            ap.error("give inputs")
        anim_of, _ = anim_sets_of_regulation()
        print(json.dumps(sharing(a.inputs, anim_of), indent=1, default=str))
        return 0
    if not a.inputs or bool(a.out) == bool(a.sqlite):
        ap.error("give inputs and exactly one of --out or --sqlite")
    verdicts = {v.strip() for v in a.verdicts.split(",") if v.strip()} if a.verdicts else None
    anim_of, anim_info = anim_sets_of_regulation()
    if a.sqlite:
        got = to_sqlite(a.inputs, a.sqlite, verdicts, anim_of=anim_of, anim_info=anim_info)
        print(f"{a.sqlite}: {got['rows']} rows ({got['read']} read) of {got['weapons']} weapons, {len(got['columns'])} columns, "
              f"{got['bytes'] / 2 ** 20:.1f} MiB in {got['seconds']} s; indexed: {', '.join(got['indexed'])}")
        return 0
    t0 = time.monotonic()
    enc, sub = build(a.inputs, verdicts, anim_of)
    page = render(enc, a.title, sub)
    a.out.parent.mkdir(parents=True, exist_ok=True)
    tmp = a.out.with_suffix(a.out.suffix + ".tmp")
    tmp.write_text(page, encoding="utf-8")
    tmp.replace(a.out)
    print(f"{a.out}: {enc['n']} rows, {len(page.encode()) / 2 ** 20:.2f} MiB in {time.monotonic() - t0:.0f} s")
    return 0


if __name__ == "__main__":
    sys.exit(main())
