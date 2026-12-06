#!/usr/bin/env python3
"""Read PARAM rows (ids and named fields) out of the installed regulation.bin, offline.

Extends scripts/regulation-params.py (decrypt -> DCX/zstd -> BND4 -> PARAM row ids)
with a paramdef-driven field decoder. Paramdefs come from a local Smithbox/Paramdex
checkout; override with ER_PARAMDEF_DIR.

  python3 scripts/er-param-read.py NpcParam --fields behaviorVariationId --row 33200000
  python3 scripts/er-param-read.py BehaviorParam --where variationId=332 --fields behaviorJudgeId,refType,refId
  python3 scripts/er-param-read.py EquipParamWeapon --layout --fields disableMultiDropShare
  python3 scripts/er-param-read.py SpEffectParam --offset 0x259
  python3 scripts/er-param-read.py --selftest

`--layout` and `--offset` turn a decompiler's `field_0x109` back into a name: the byte offset,
and the bit index and width of a bitfield, from the field set whose row size matches the
regulation's own row stride.
"""
import argparse, importlib.util, os, re, struct, sys, xml.etree.ElementTree as ET

_HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, _HERE)
import er_sibling  # noqa: E402

RP = er_sibling.load('regulation-params.py')

PARAMDEF_DIR = os.environ.get(
    'ER_PARAMDEF_DIR',
    os.path.expanduser('~/.local/share/smithbox/app/Assets/PARAM/ER/Defs'))
ROWNAME_DIR = os.environ.get(
    'ER_PARAM_ROWNAME_DIR',
    os.path.expanduser('~/.local/share/smithbox/app/Assets/PARAM/ER/Param Row Names/English'))

SIZES = {'s8': 1, 'u8': 1, 's16': 2, 'u16': 2, 's32': 4, 'u32': 4,
         'f32': 4, 'f64': 8, 'b32': 4, 'dummy8': 1, 'fixstr': 1, 'fixstrW': 2}
FMT = {'s8': '<b', 'u8': '<B', 's16': '<h', 'u16': '<H', 's32': '<i',
       'u32': '<I', 'f32': '<f', 'f64': '<d', 'b32': '<i'}
DEFRE = re.compile(r'^\s*(\w+)\s+([A-Za-z_]\w*)\s*(?:\[(\d+)\])?\s*(?::\s*(\d+))?')


_DEF_INDEX = None


def _index_defs():
    global _DEF_INDEX
    if _DEF_INDEX is None:
        _DEF_INDEX = {}
        import glob as _g
        for f in _g.glob(os.path.join(PARAMDEF_DIR, '*.xml')):
            try:
                pt = ET.parse(f).getroot().findtext('ParamType')
            except Exception:
                continue
            _DEF_INDEX.setdefault(pt, f)
            _DEF_INDEX.setdefault(os.path.splitext(os.path.basename(f))[0], f)
    return _DEF_INDEX


def paramdef(param_type, modern=True):
    """Field list for a param type.

    Smithbox defs carry FirstVersion/RemovedVersion attributes: a field marked
    RemovedVersion=V is absent once the regulation reaches V, and FirstVersion=V
    is absent before it. `modern=True` takes the post-V field set. Which one is
    right is decided by matching the computed row size against the PARAM's own
    row stride (see rows()), so no version number has to be hard-coded.
    """
    path = _index_defs().get(param_type)
    if path is None:
        raise SystemExit(f'no paramdef for {param_type} in {PARAMDEF_DIR}')
    root = ET.parse(path).getroot()
    fields = []
    for f in root.find('Fields'):
        if modern and f.get('RemovedVersion'):
            continue
        if not modern and f.get('FirstVersion'):
            continue
        mm = DEFRE.match(f.get('Def'))
        ty, name, cnt, bits = mm.group(1), mm.group(2), mm.group(3), mm.group(4)
        fields.append({'type': ty, 'name': name,
                       'count': int(cnt) if cnt else 1,
                       'bits': int(bits) if bits else 0})
    return fields


def layout(fields):
    """Assign byte offsets, honouring C-style bitfield packing."""
    off = 0
    bit_ty, bit_used, bit_off = None, 0, 0
    for f in fields:
        if f['bits']:
            # `dummy8 padN:1` packs into the same storage unit as its u8 neighbours.
            ty = 'u8' if f['type'] == 'dummy8' else f['type']
            w = SIZES[ty] * 8
            if bit_ty != ty or bit_used + f['bits'] > w:
                bit_ty, bit_used, bit_off = ty, 0, off
                off += SIZES[ty]
            f['off'], f['shift'], f['bty'] = bit_off, bit_used, ty
            bit_used += f['bits']
        else:
            bit_ty, bit_used = None, 0
            # FromSoft PARAM rows are packed: no implicit alignment padding
            # (explicit `dummy8 pad[N]` fields carry every gap).
            f['off'] = off
            off += SIZES[f['type']] * f['count']
    return fields, off


def load(regulation=None):
    return RP.bnd4_entries(RP.dcx_unpack(RP.decrypt(regulation or RP.DEFAULT_REGULATION)))


def param_bytes(files, stem):
    key = next((n for n in files if n.rsplit('\\', 1)[-1].removesuffix('.param') == stem), None)
    if key is None:
        raise SystemExit(f'{stem}: not found among {len(files)} params')
    return files[key]


def param_type_of(p):
    off = struct.unpack_from('<q', p, 0x10)[0]
    end = p.index(b'\x00', off)
    return p[off:end].decode('ascii')


def row_stride(p):
    n = struct.unpack_from('<H', p, 0x0A)[0]
    if n < 2:
        return None
    offs = [struct.unpack_from('<q', p, 0x40 + i * 24 + 8)[0] for i in range(n)]
    from collections import Counter
    return Counter(b - a for a, b in zip(offs, offs[1:])).most_common(1)[0][0]


def choose_layout(p, strict=True):
    """The paramdef field set whose row size equals this PARAM's measured row stride.

    Returns (fields, row_size, verified). The post-version field set is tried first, then the
    pre-version one; `verified` is False only when neither matches (strict=False) or the PARAM
    has too few rows to measure a stride.
    """
    pt = param_type_of(p)
    stride = row_stride(p)
    fl, size = layout(paramdef(pt, modern=True))
    if stride is None:
        return fl, size, False
    if size == stride:
        return fl, size, True
    fl2, size2 = layout(paramdef(pt, modern=False))
    if size2 == stride:
        return fl2, size2, True
    if strict:
        raise SystemExit(
            f'{pt}: paramdef row size {size} (or {size2}) != data stride {stride}; '
            'refusing to read fields at unverified offsets')
    return fl, size, False


def rows(p, fields=None, strict=True):
    n = struct.unpack_from('<H', p, 0x0A)[0]
    pt = param_type_of(p)
    fl, size, _verified = choose_layout(p, strict)
    out = []
    for i in range(n):
        rid = struct.unpack_from('<i', p, 0x40 + i * 24)[0]
        doff = struct.unpack_from('<q', p, 0x40 + i * 24 + 8)[0]
        r = {'id': rid, '_off': doff}
        for f in fl:
            if fields and f['name'] not in fields:
                continue
            b = doff + f['off']
            if f['type'] in ('fixstr', 'fixstrW', 'dummy8'):
                continue
            v = struct.unpack_from(FMT[f.get('bty', f['type'])], p, b)[0]
            if f['bits']:
                v = (v >> f['shift']) & ((1 << f['bits']) - 1)
            r[f['name']] = v
        out.append(r)
    return out, pt, size


def field_layout(name, files=None):
    """Field offsets for a param, named by its regulation name or its paramdef name.

    Returns (fields, row_size, how). `Magic` and `MagicParam` both work: a name the regulation
    does not carry is looked up as a paramdef, and the regulation param of that ParamType is
    used to pick the field set by row stride. `how` says which: 'stride-verified', or why not.

    It replaces a separate field-offset script that laid out every field of the sibling
    fromsoftware-rs paramdef, removed ones included, with no stride check. On the 1.17
    regulation that put EquipParamGoods.disableMultiDropShare at 0x4b where the game reads
    0x4a (`FUN_14055fc80`, `row->field_0x4a >> 3`); the stride-picked field set agrees.
    """
    files = load() if files is None else files
    key = next((n for n in files if n.rsplit('\\', 1)[-1].removesuffix('.param') == name), None)
    if key is None:
        path = _index_defs().get(name)
        if path is None:
            raise SystemExit(f'{name}: neither a regulation param nor a paramdef in {PARAMDEF_DIR}')
        pt = ET.parse(path).getroot().findtext('ParamType')
        key = next((n for n in files if param_type_of(files[n]) == pt), None)
        if key is None:
            fl, size = layout(paramdef(pt, modern=True))
            return fl, size, f'unverified: no {pt} param in the regulation'
    fl, size, verified = choose_layout(files[key], strict=False)
    return fl, size, 'stride-verified' if verified else 'unverified: no field set matches the row stride'


def format_field(f):
    extra = f" bit={f['shift']} width={f['bits']}" if f['bits'] else ''
    return f"{hex(f['off'])}  {f['type']:8} {f['name']}{extra}"


def selftest():
    """Re-derive offsets read out of 1.16.2 decompilation by hand; needs the regulation and defs.

    `FUN_14055fc80` at `0x14055fc80` reads one bit per equip category to decide whether a
    dropped item is shared with the session. Ghidra renders each read against whichever struct
    its lookup-result variable was typed as, so these are what the decompiler printed:

        weapon      `row->field_0x109 & 1`                  -> 0x109 bit 0
        protector   `*(byte *)(&row->bowDistRate + 1) >> 2`  -> 0xe2 + 1, bit 2
        accessory   `row->spEffectCategory >> 2`             -> 0x40, bit 2
        gem         `row->shopLv >> 3`                       -> 0x34, bit 3
        goods       `row->field_0x4a >> 3`                   -> 0x4a, bit 3

    All five land on `disableMultiDropShare`, at five different offsets. The goods case is the
    one the old fromsoftware-rs layout got wrong by a byte (0x4b); `CanUseGoods` (1.16.2
    `0x1404f9de4`, `movzbl 0x73(%rdx)`) shows the same one-byte skew for isUseNoAttackRegion.
    """
    if not os.path.exists(RP.DEFAULT_REGULATION) or not _index_defs():
        print(f'er-param-read selftest: could not look (regulation {RP.DEFAULT_REGULATION}, '
              f'paramdefs {PARAMDEF_DIR})')
        return 2
    expected = [
        ('EquipParamWeapon', 'disableMultiDropShare', 0x109, 0),
        ('EquipParamProtector', 'disableMultiDropShare', 0xE3, 2),
        ('EquipParamAccessory', 'disableMultiDropShare', 0x40, 2),
        ('EquipParamGem', 'disableMultiDropShare', 0x34, 3),
        ('EquipParamGoods', 'disableMultiDropShare', 0x4A, 3),
    ]
    files = load()
    failures = 0
    for param, field, want_off, want_bit in expected:
        fl, _size, how = field_layout(param, files)
        hit = [f for f in fl if f['name'] == field]
        ok = bool(hit) and how == 'stride-verified' and hit[0]['off'] == want_off \
            and hit[0].get('shift') == want_bit
        got = format_field(hit[0]) if hit else 'absent'
        print(f"{'ok  ' if ok else 'FAIL'} {param}.{field}: {got} [{how}] "
              f"(want off={hex(want_off)} bit={want_bit})")
        failures += 0 if ok else 1
    # A paramdef name the regulation does not carry resolves through its ParamType.
    fl, _size, how = field_layout('MagicParam', files)
    ok = how == 'stride-verified' and any(f['name'] == 'isUseNoAttackRegion' for f in fl)
    print(f"{'ok  ' if ok else 'FAIL'} MagicParam resolves to the regulation's Magic [{how}]")
    failures += 0 if ok else 1
    print(f"er-param-read selftest: {'FAILED' if failures else 'ok'}")
    return 1 if failures else 0


# Params whose row ids are the ids of a game message file. Smithbox's list trails the game: on
# 1.17.1 it had no name for 390 weapon rows the game names (Reverse-Bladed Sword 64530000, Royal
# Soldier Straight Sword, every Inseparable Sword affinity). GemName agrees with Smithbox on all
# 116 ids both name (`scripts/er-name-sources.py`). `Magic` is left out: MagicName is empty, a
# spell's text is the GoodsName of the spell good at the same id, and id 8000 there is the
# Stonesword Key, so a plain id lookup would mislabel it.
GAME_FMG = {'EquipParamWeapon': 'WeaponName', 'EquipParamProtector': 'ProtectorName',
            'EquipParamAccessory': 'AccessoryName', 'EquipParamGoods': 'GoodsName',
            'EquipParamGem': 'GemName', 'SwordArtsParam': 'ArtsName'}
# Params whose text id is a field of the row rather than the row id. A skill's name is
# ArtsName[SwordArtsParam.textId]: `CSFeManImp::UpdatePlayerComponents` (1.16.2 0x140772a80)
# looks the row up through 0x140d50d00, reads +0xc and hands it to the ArtsName getter
# 0x140d0ff70 (bundles 42, 331, 431). Ten rows differ from their id, e.g. 4990 Kick -> 503 and
# 5510 -> 4030 Scattershot Throw, where ArtsName[5510] is an unused `Scattershot (Claws)`.
GAME_TEXT_FIELD = {'SwordArtsParam': 'textId'}
_ITEM_NAME = None
_WARNED = set()


def _item_name():
    global _ITEM_NAME
    if _ITEM_NAME is None:
        _ITEM_NAME = er_sibling.load('er-item-name.py')
    return _ITEM_NAME


def row_names(stem):
    """Smithbox's row names, with every id it leaves unnamed filled from the game's own text.

    Where both name an id, Smithbox's spelling is kept: the two differ only in accents and case
    (`Misericorde` / `Miséricorde`), and callers look weapons up by the plain spelling. The game
    text comes from `er-item-name.py --refresh`; when that cache is missing or older than the
    installed archives this says so once on stderr and returns Smithbox's names alone.
    """
    out = _smithbox_names(stem)
    fmg = GAME_FMG.get(stem)
    if fmg is None:
        return out
    names = _item_name()
    state = names.cache_state()
    if state != 'ok':
        if state not in _WARNED:
            _WARNED.add(state)
            print(f'er-param-read: game item text is {state}; names come from Smithbox alone, which '
                  f'lacks rows added since its last update. Run: python3 {_HERE}/er-item-name.py --refresh',
                  file=sys.stderr)
        if state == 'missing':
            return out
    game = names.game_names(fmg)
    field = GAME_TEXT_FIELD.get(stem)
    if field:
        text_ids = {r['id']: r[field] for r in rows(param_bytes(load(), stem), [field], strict=False)[0]}
        game = {i: game[t] for i, t in text_ids.items() if t in game}
    for i, nm in game.items():
        if not out.get(i):
            out[i] = nm
    return out


def _smithbox_names(stem):
    import json
    path = os.path.join(ROWNAME_DIR, stem + '.json')
    if not os.path.exists(path):
        return {}
    d = json.load(open(path, encoding='utf-8-sig'))
    if isinstance(d, dict):
        for k in ('Entries', 'entries', 'list'):
            if k in d:
                d = d[k]
                break
    if isinstance(d, dict):
        return {int(k): v for k, v in d.items()}
    out = {}
    for e in d:
        if isinstance(e, dict):
            i = e.get('ID', e.get('id'))
            # The Smithbox row-name schema nests a second 'Entries' inside each row:
            #   {"Name": "NpcParam", "Entries": [{"ID": 40700000, "Entries": ["Wolf"]}]}
            # so a row has no 'Name' of its own.
            nm = e.get('Name', e.get('name'))
            if nm is None:
                inner = e.get('Entries', e.get('entries'))
                if isinstance(inner, list) and inner:
                    nm = inner[0]
                elif isinstance(inner, str):
                    nm = inner
            if i is not None:
                out[int(i)] = nm
    return out


if __name__ == '__main__':
    ap = argparse.ArgumentParser()
    ap.add_argument('param', nargs='?')
    ap.add_argument('--regulation')
    ap.add_argument('--fields')
    ap.add_argument('--row', type=int, action='append', default=[])
    ap.add_argument('--where', action='append', default=[])
    ap.add_argument('--names', action='store_true')
    ap.add_argument('--limit', type=int, default=60)
    ap.add_argument('--layout', action='store_true',
                    help='print each field\'s byte offset (bit index and width for bitfields); '
                         '--fields narrows it. The param may be a paramdef name (MagicParam)')
    ap.add_argument('--offset', help='print the field(s) starting at this byte offset (accepts 0x)')
    ap.add_argument('--selftest', action='store_true',
                    help='check five decompile-derived offsets against the stride-picked layout')
    a = ap.parse_args()
    if a.selftest:
        sys.exit(selftest())
    if not a.param:
        ap.error('param is required unless --selftest')
    files = load(a.regulation)
    if a.layout or a.offset is not None:
        fl, size, how = field_layout(a.param, files)
        print(f'# {a.param} row size {size} ({how})', file=sys.stderr)
        want = set(a.fields.split(',')) if a.fields else None
        at = int(a.offset, 0) if a.offset is not None else None
        for f in fl:
            if (at is not None and f['off'] != at) or (want and f['name'] not in want):
                continue
            print(format_field(f))
        sys.exit(0)
    p = param_bytes(files, a.param)
    want = a.fields.split(',') if a.fields else None
    rs, pt, size = rows(p, want)
    print(f'# {a.param} ({pt}) rows={len(rs)} defsize={size}', file=sys.stderr)
    nm = row_names(a.param) if a.names else {}
    conds = [w.split('=') for w in a.where]
    n = 0
    for r in rs:
        if a.row and r['id'] not in a.row:
            continue
        if conds and not all(str(r.get(k)) == v for k, v in conds):
            continue
        r.pop('_off', None)
        print(r if not nm else {**r, 'name': nm.get(r['id'])})
        n += 1
        if n >= a.limit:
            break
