#!/usr/bin/env python3
"""Full structural dump of an uncompressed GFX movie (Elden Ring Scaleform).

Purpose: prove display-list z-order (PlaceObject2/3 depth ordering) and extract
text-field / sprite geometry for the now-loading movies.

Parses header RECT, and all tags relevant to display-list z-order analysis:
PlaceObject2/3 (depth/char/name/matrix), DefineSprite (recursing), DefineEditText
(bounds, var name, flags), DefineShape bounds, GFX_DefineExternalImage2,
ImportAssets2, SymbolClass, FrameLabel, ExporterInfo, DefineSceneAndFrameLabelData.

Two narrower reports of the same tag tree:

  --edittext   every DefineEditText (tag 37) with the PlaceObject2/3 instance names that place
               its character id: per-field bounds (twips and px), WordWrap/Multiline/HTML/AutoSize
               flags, FontHeight, and MaxLength (which the runtime honours as a hard SetText clamp)
               -- what a Scaleform text-truncation investigation asks.
  --counts     tag tallies descending into DefineSprite bodies, so nested control tags
               (PlaceObject2/3, ShowFrame, FrameLabel, RemoveObject2) are counted the way ffdec
               swf2xml recursion counts them, beside the top-level tallies. With no files it reads
               every movie of the vanilla corpus ($ER_GFX_CORPUS_ROOT, default as in
               crates/er-gfx/tests/common/mod.rs).

Matrix/RECT decoding mirrors crates/er-gfx/src/codec (SWF bit order, twips); the bit reader and
tag walk are scripts/gfx_swf.py.
Usage: python3 scripts/gfx_display_list.py <file.gfx> [--json out]
       python3 scripts/gfx_display_list.py --edittext <movie.gfx> [<movie2.gfx> ...]
       python3 scripts/gfx_display_list.py --counts [<movie.gfx> ...]
"""
import glob, os, struct, sys, json

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import gfx_swf  # noqa: E402
from gfx_swf import Bits  # noqa: E402

TAGN = gfx_swf.TAG_NAMES
TWIPS = 20.0
DEFAULT_CORPUS_ROOT = "/home/banon/er-extract/nuxe-menu-20260619-170932/menu"

def read_rect(bits):
    nb=bits.ub(5)
    xmin=bits.sb(nb); xmax=bits.sb(nb); ymin=bits.sb(nb); ymax=bits.sb(nb)
    bits.align()
    return (xmin,xmax,ymin,ymax)

def read_matrix(bits):
    m={"scale":None,"rotate":None,"tx":0,"ty":0}
    if bits.ub(1):
        n=bits.ub(5); m["scale"]=(bits.sb(n)/65536.0, bits.sb(n)/65536.0)
    if bits.ub(1):
        n=bits.ub(5); m["rotate"]=(bits.sb(n)/65536.0, bits.sb(n)/65536.0)
    n=bits.ub(5)
    m["tx"]=bits.sb(n); m["ty"]=bits.sb(n)   # twips
    bits.align()
    return m

def read_cxform(bits):
    has_add=bits.ub(1); has_mul=bits.ub(1); n=bits.ub(4)
    mul=[bits.sb(n) for _ in range(4)] if has_mul else None
    add=[bits.sb(n) for _ in range(4)] if has_add else None
    bits.align()
    return {"mul":mul,"add":add}

def cstr(d,p):
    e=d.index(b'\0',p)
    return d[p:e].decode('utf-8','replace'), e+1

def parse_place2(body):
    f=body[0]; depth=struct.unpack_from("<H",body,1)[0]; pos=3
    out={"flags":f,"move":bool(f&1),"depth":depth}
    if f&0x80: out["clipactions"]=True; return out
    if f&0x02: out["char"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f&0x04:
        b=Bits(body,pos); out["matrix"]=read_matrix(b); pos=b.p
    if f&0x08:
        b=Bits(body,pos); out["cxform"]=read_cxform(b); pos=b.p
    if f&0x10: out["ratio"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f&0x20: out["name"],pos=cstr(body,pos)
    if f&0x40: out["clipdepth"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    out["_leftover"]=len(body)-pos
    return out

def parse_place3(body):
    f1=body[0]; f2=body[1]; depth=struct.unpack_from("<H",body,2)[0]; pos=4
    out={"flags1":f1,"flags2":f2,"move":bool(f1&1),"depth":depth}
    if f1&0x80: out["clipactions"]=True; return out
    if f2&0x08: out["classname"],pos=cstr(body,pos)
    if f1&0x02: out["char"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f1&0x04:
        b=Bits(body,pos); out["matrix"]=read_matrix(b); pos=b.p
    if f1&0x08:
        b=Bits(body,pos); out["cxform"]=read_cxform(b); pos=b.p
    if f1&0x10: out["ratio"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f1&0x20: out["name"],pos=cstr(body,pos)
    if f1&0x40: out["clipdepth"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f2&0x01: out["filters"]="present"
    if f2&0x10: out["has_image"]=True
    out["_note"]="po3"
    return out

def parse_edittext(body):
    cid=struct.unpack_from("<H",body,0)[0]
    b=Bits(body,2); bounds=read_rect(b); pos=b.p
    f1=body[pos]; f2=body[pos+1]; pos+=2
    out={"id":cid,"bounds_twips":bounds,"flags1":f1,"flags2":f2,
         "wordwrap":bool(f1&0x40),"multiline":bool(f1&0x20),"readonly":bool(f1&0x08),
         "autosize":bool(f2&0x40),"noselect":bool(f2&0x10),"html":bool(f2&0x02),
         "useoutlines":bool(f2&0x01),"wasstatic":bool(f2&0x04)}
    if f1&0x01: out["font_id"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f2&0x80: out["font_class"],pos=cstr(body,pos)
    if (f1&0x01) or (f2&0x80): out["font_height_twips"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f1&0x04: out["color_rgba"]=list(body[pos:pos+4]); pos+=4
    if f1&0x02: out["maxlen"]=struct.unpack_from("<H",body,pos)[0]; pos+=2
    if f2&0x20:
        out["layout"]={"align":body[pos],
                       "left":struct.unpack_from("<H",body,pos+1)[0],
                       "right":struct.unpack_from("<H",body,pos+3)[0],
                       "indent":struct.unpack_from("<H",body,pos+5)[0],
                       "leading":struct.unpack_from("<h",body,pos+7)[0]}
        pos+=9
    out["var"],pos=cstr(body,pos)
    if f1&0x80: out["text"],pos=cstr(body,pos)
    return out

def parse_shape(body):
    cid=struct.unpack_from("<H",body,0)[0]
    b=Bits(body,2); bounds=read_rect(b)
    return {"id":cid,"bounds_twips":bounds}

def parse_extimg2(body):
    # GFx DefineExternalImage2: u32 characterId, u16 bitmapFormat, u16 targetW,
    # u16 targetH, then u8-length-prefixed exportName + fileName (observed layout;
    # raw hex retained for verification).
    out={"raw_hex":body.hex()}
    try:
        cid,fmt,w,h=struct.unpack_from("<IHHH",body,0)
        pos=10
        l1=body[pos]; nm1=body[pos+1:pos+1+l1].decode('utf-8','replace'); pos+=1+l1
        l2=body[pos]; nm2=body[pos+1:pos+1+l2].decode('utf-8','replace'); pos+=1+l2
        out.update({"img_char":cid,"bitmap_format":fmt,"target_w":w,"target_h":h,
                    "export_name":nm1,"file_name":nm2,"trailing":body[pos:].hex()})
    except Exception as e:
        out["decode_error"]=str(e)
    return out

def parse_importassets2(body):
    url,pos=cstr(body,0)
    r1,r2=body[pos],body[pos+1]; pos+=2
    n=struct.unpack_from("<H",body,pos)[0]; pos+=2
    syms=[]
    for _ in range(n):
        t=struct.unpack_from("<H",body,pos)[0]; pos+=2
        nm,pos=cstr(body,pos)
        syms.append((t,nm))
    return {"url":url,"reserved":[r1,r2],"symbols":syms}

def parse_symbolclass(body):
    n=struct.unpack_from("<H",body,0)[0]; pos=2
    syms=[]
    for _ in range(n):
        t=struct.unpack_from("<H",body,pos)[0]; pos+=2
        nm,pos=cstr(body,pos)
        syms.append((t,nm))
    return {"symbols":syms}

def parse_exporterinfo(body):
    ver=struct.unpack_from("<H",body,0)[0]
    return {"version_hex":hex(ver),"rest_hex":body[2:].hex()}

def walk(data,pos,end,depth,out,frame_ctr):
    while pos+2<=end:
        hpos=pos
        code,ln,bs,_=gfx_swf.tag_header(data,pos)
        body=data[bs:bs+ln]
        rec={"off":hpos,"code":code,"tag":TAGN.get(code,f"UNK{code}"),"len":ln,
             "level":depth,"frame":frame_ctr[0]}
        if code==0:
            out.append(rec); return bs+ln
        elif code==26: rec.update(parse_place2(body))
        elif code==70: rec.update(parse_place3(body))
        elif code==28: rec["remove_depth"]=struct.unpack_from("<H",body,0)[0]
        elif code==37: rec.update(parse_edittext(body))
        elif code in (2,22,32,83): rec.update(parse_shape(body))
        elif code==43:
            lbl,_=cstr(body,0); rec["label"]=lbl
        elif code==71: rec.update(parse_importassets2(body))
        elif code==76: rec.update(parse_symbolclass(body))
        elif code==9: rec["rgb"]=list(body)
        elif code==69: rec["attr"]=hex(struct.unpack_from("<I",body,0)[0])
        elif code==1000: rec.update(parse_exporterinfo(body))
        elif code==1009: rec.update(parse_extimg2(body))
        elif code==86: rec["raw_hex"]=body.hex()
        elif code==82: rec["abc_name_guess"]=body[4:64].split(b'\0')[0].decode('utf-8','replace')
        elif code==39:
            sid,fc=struct.unpack_from("<HH",body,0)
            rec["sprite_id"]=sid; rec["sprite_frames"]=fc
            out.append(rec)
            walk(data,bs+4,bs+ln,depth+1,out,[0])
            pos=bs+ln
            continue
        out.append(rec)
        if code==1: frame_ctr[0]+=1
        pos=bs+ln
    return pos

# --- --edittext ------------------------------------------------------------------------------

def edittext_fields(body):
    """One DefineEditText body as the --edittext report's named fields."""
    b = Bits(body)
    cid = b.u16()
    x0, x1, y0, y1, nb = b.rect()
    f1 = b.u8()
    f2 = b.u8()
    flags = {
        "HasText": bool(f1 & 0x80), "WordWrap": bool(f1 & 0x40), "Multiline": bool(f1 & 0x20),
        "Password": bool(f1 & 0x10), "ReadOnly": bool(f1 & 0x08), "HasTextColor": bool(f1 & 0x04),
        "HasMaxLength": bool(f1 & 0x02), "HasFont": bool(f1 & 0x01),
        "HasFontClass": bool(f2 & 0x80), "AutoSize": bool(f2 & 0x40), "HasLayout": bool(f2 & 0x20),
        "NoSelect": bool(f2 & 0x10), "Border": bool(f2 & 0x08), "WasStatic": bool(f2 & 0x04),
        "HTML": bool(f2 & 0x02), "UseOutlines": bool(f2 & 0x01),
    }
    out = {
        "cid": cid, "bounds_twips": (x0, x1, y0, y1), "rect_nbits": nb,
        "width_twips": x1 - x0, "height_twips": y1 - y0,
        "width_px": (x1 - x0) / TWIPS, "height_px": (y1 - y0) / TWIPS, "flags": flags,
    }
    if flags["HasFont"]:
        out["FontID"] = b.u16()
    if flags["HasFontClass"]:
        out["FontClass"] = b.cstr()
    if flags["HasFont"]:
        out["FontHeight_twips"] = b.u16()
        out["FontHeight_px"] = out["FontHeight_twips"] / TWIPS
    if flags["HasTextColor"]:
        out["Color"] = tuple(b.u8() for _ in range(4))
    out["MaxLength"] = b.u16() if flags["HasMaxLength"] else None
    if flags["HasLayout"]:
        out["Align"] = b.u8()
        out["LeftMargin"] = b.u16()
        out["RightMargin"] = b.u16()
        out["Indent"] = b.u16()
        out["Leading"] = b.s16()
    try:
        out["VariableName"] = b.cstr()
        out["InitialText"] = b.cstr() if flags["HasText"] else None
    except Exception as exc:  # trailing Scaleform extension bytes
        out["tail_error"] = repr(exc)
    out["tail_bytes"] = len(body) - b.p
    return out

def place_name(body, code):
    """(instance name, character id) of a PlaceObject2 (26) / PlaceObject3 (70), either None."""
    b = Bits(body)
    f = b.u8()
    f2 = b.u8() if code == 70 else 0
    b.u16()  # depth
    # PlaceObject3 carries a class name when HasClassName (0x08) is set, or HasImage (0x10) with
    # HasCharacter (SWF 19 spec, PlaceObject3).
    if code == 70 and ((f2 & 0x08) or ((f2 & 0x10) and (f & 0x02))):
        b.cstr()
    cid = b.u16() if (f & 0x02) else None
    if f & 0x04:  # `MATRIX`
        b.align()
        for _ in range(2):
            if b.ub(1):
                n = b.ub(5); b.sb(n); b.sb(n)
        n = b.ub(5); b.sb(n); b.sb(n)
        b.align()
    if f & 0x08:
        # CXFORMWITHALPHA: HasAddTerms UB[1], HasMultTerms UB[1], Nbits UB[4], then four mult
        # terms (RGBA) if HasMultTerms and four add terms if HasAddTerms -- the layout the
        # crate's own codec reads (crates/er-gfx/src/codec/shape/primitives.rs,
        # CxformWithAlpha::read, round-trip tested against the corpus). Two flag bits, not
        # one: a misread desyncs the reader and the instance name that follows is read
        # mid-string ('ime' for PlayTime).
        b.align()
        has_add = b.ub(1); has_mult = b.ub(1); n = b.ub(4)
        for _ in range(4 * (has_mult + has_add)):
            b.sb(n)
        b.align()
    if f & 0x10:
        b.u16()  # ratio
    name = b.cstr() if (f & 0x20) else None
    return name, cid

def edittext_report(path):
    data = open(path, "rb").read()
    sig, ver = data[:3], data[3]
    (flen,) = struct.unpack_from("<I", data, 4)
    print(f"== {path}  sig={sig!r} ver={ver} declared_len={flen} actual={len(data)}")
    if sig in (b"CFX", b"CWS"):
        print("   COMPRESSED movie -- decompress first; not handled here")
        return
    fields, places = [], {}
    for code, body_off, ln, _, _, sprite in gfx_swf.walk(data, gfx_swf.tags_start(data), len(data)):
        body = data[body_off:body_off + ln]
        if code == 37:
            try:
                rec = edittext_fields(body)
            except Exception as exc:
                rec = {"parse_error": repr(exc)}
            rec["sprite"] = sprite
            rec["file_off"] = body_off
            fields.append(rec)
        elif code in (26, 70):
            try:
                name, cid = place_name(body, code)
            except Exception:
                name, cid = None, None
            if name is not None and cid is not None:
                places.setdefault(cid, set()).add((sprite, name))
    for r in fields:
        names = sorted(places.get(r.get("cid"), []), key=lambda p: (p[0] is not None, p[0] or 0, p[1]))
        print(f"  DefineEditText cid={r.get('cid')} sprite={r.get('sprite')} off=0x{r.get('file_off'):x}")
        print(f"    instances: {names}")
        print(f"    bounds_twips={r.get('bounds_twips')} nbits={r.get('rect_nbits')} "
              f"w={r.get('width_twips')}tw ({r.get('width_px')}px) "
              f"h={r.get('height_twips')}tw ({r.get('height_px')}px)")
        fl = r.get("flags", {})
        print("    flags: " + " ".join(k for k, v in fl.items() if v))
        print(f"    FontID={r.get('FontID')} FontHeight={r.get('FontHeight_twips')}tw "
              f"({r.get('FontHeight_px')}px) MaxLength={r.get('MaxLength')} "
              f"Align={r.get('Align')} LeftMargin={r.get('LeftMargin')} "
              f"RightMargin={r.get('RightMargin')} Indent={r.get('Indent')} "
              f"Leading={r.get('Leading')}")
        print(f"    VariableName={r.get('VariableName')!r} InitialText={r.get('InitialText')!r} "
              f"tail_bytes={r.get('tail_bytes')} {r.get('tail_error','')}")

# --- --counts --------------------------------------------------------------------------------

def counts_report(paths):
    if not paths:
        root = os.environ.get("ER_GFX_CORPUS_ROOT", "").strip() or DEFAULT_CORPUS_ROOT
        paths = sorted(glob.glob(os.path.join(root, "*.gfx")))
    deep_total, top_total, deep_files = {}, {}, {}
    for f in paths:
        data = open(f, "rb").read()
        for code, _, _, _, level, _ in gfx_swf.walk(data, gfx_swf.tags_start(data), len(data)):
            deep_total[code] = deep_total.get(code, 0) + 1
            deep_files.setdefault(code, set()).add(f)
            if level == 0:
                top_total[code] = top_total.get(code, 0) + 1
    print("=== DEEP (recurse into sprites) vs TOP-LEVEL tallies, %d files ===" % len(paths))
    print("  code  name                              deep_total  deep_files  top_total")
    for c in sorted(deep_total):
        print("  %5d  %-32s %9d  %9d  %9d" % (
            c, TAGN.get(c, "UNKNOWN-%d" % c), deep_total[c], len(deep_files[c]), top_total.get(c, 0)))

def main():
    if sys.argv[1:2] == ["--edittext"]:
        for path in sys.argv[2:]:
            edittext_report(path)
        return
    if sys.argv[1:2] == ["--counts"]:
        counts_report(sys.argv[2:])
        return
    if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
        print(__doc__)
        return
    path=sys.argv[1]
    data=open(path,'rb').read()
    assert data[:3]==b'GFX', data[:3]
    ver=data[3]; flen=struct.unpack_from("<I",data,4)[0]
    b=Bits(data,8); rect=read_rect(b)
    fr=struct.unpack_from("<H",data,b.p)[0]; fc=struct.unpack_from("<H",data,b.p+2)[0]
    hdr={"version":ver,"file_len":flen,"rect_twips":rect,
         "stage_px":[(rect[1]-rect[0])/20.0,(rect[3]-rect[2])/20.0],
         "frame_rate":fr/256.0,"frame_count":fc}
    out=[]
    walk(data,b.p+4,len(data),0,out,[0])
    doc={"file":path,"header":hdr,"tags":out}
    if len(sys.argv)>3 and sys.argv[2]=="--json":
        json.dump(doc,open(sys.argv[3],"w"),indent=1)
        print("wrote",sys.argv[3])
    else:
        print(json.dumps(doc,indent=1))

if __name__=="__main__":
    main()
