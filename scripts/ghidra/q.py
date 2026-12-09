#!/usr/bin/env python3
"""Terse CLI over the Ghidra MCP daemon (see mcp_query.py).

Usage:
    python3 scripts/ghidra/q.py <camelCaseMethod> key=value [key:=json ...]
    python3 scripts/ghidra/q.py 0x140a69550              # decompile the function at an address
    python3 scripts/ghidra/q.py --name FUN_140a69550     # decompile a function by name
    python3 scripts/ghidra/q.py getXrefsTo address=140a69550   # one line per reference
    python3 scripts/ghidra/q.py --port 8767 getContext
    python3 scripts/ghidra/q.py --resolve 0x1402bf9b5 0x1402bfb23   # VA -> containing function
    python3 scripts/find-deobf-bytes.py '89??24c40000' | python3 scripts/ghidra/q.py --resolve -
    python3 scripts/ghidra/q.py --fields CSChrIns ChrIns   # a structure's named fields only
    python3 scripts/ghidra/q.py --selftest

`key=value` sends the value as a string; `key:=value` sends it parsed as JSON, so `limit:=50` is
the number 50 and `address=140000000` stays a string even though it is all digits. `--params`
takes a whole JSON object and is merged under the key=value pairs. The port is `--port`, else
`$GPORT`, else 8765 (the named 1.16.2 dump; 8767 is the 1.17.0 one, see mcp-up.sh).

Prints the first long text field of the result (decompiled code / disassembly) raw, then any
remaining metadata, so decompiles are readable without jq. An xref listing (`getXrefsTo` /
`getXrefsFrom`) prints one line per reference. A daemon error goes to stderr and exits 1.

`--resolve` answers the usual follow-up to a byte scan, "which functions are those?": one
`getFunctionByAddress` per address, printed as `<va>\t<name>\t@<entry>`. `--resolve -` reads
whitespace-separated addresses from stdin. The addresses must belong to the daemon's build:
`find-deobf-bytes.py` scans the installed 2.7.2.0 image unless `ER_DEOBF_BIN` names another, and
a 2.7.2.0 VA handed to the 1.16.2 dump lands on whatever 1.16.2 has there. A VA inside no known
function prints `-`, which is a real answer: it usually means the scan landed in data, not code.

`--fields` prints a structure's named fields (offset, name, type) and drops the `undefined`
padding that makes up most of a full `getStructure` payload.
"""
import argparse
import json
import os
import re
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from mcp_query import query  # noqa: E402

TEXT_KEYS = (
    "decompiled_code",
    "decompilation",
    "decompiled",
    "code",
    "disassembly",
    "text",
    "listing",
)
DEFAULT_PORT = 8765
DEFAULT_MAX_CHARS = 40000


def parse_params(pairs, params_json="{}"):
    """`key=value` (string) and `key:=value` (JSON) pairs over a `--params` JSON object."""
    params = json.loads(params_json)
    for kv in pairs:
        key, sep, value = kv.partition("=")
        if not sep:
            raise SystemExit(f"expected key=value or key:=json, got {kv!r}")
        if key.endswith(":"):
            params[key[:-1]] = json.loads(value)
        else:
            params[key] = value
    return params


def request_for(args):
    """`(method, params)` for the parsed command line."""
    if args.name:
        return "decompileFunctionByName", parse_params(args.pairs, args.params) | {"name": args.name}
    if not args.method:
        raise SystemExit(__doc__)
    if args.method.lower().startswith("0x"):
        # A bare address is the common case: decompile the function there.
        params = parse_params(args.pairs, args.params)
        params["address"] = args.method[2:]
        return "getDecompiledCode", params
    return args.method, parse_params(args.pairs, args.params)


def render(method, resp, max_chars=DEFAULT_MAX_CHARS):
    """`(text, exit_code)` for one daemon response."""
    clip = (lambda s: s) if max_chars == 0 else (lambda s: s[:max_chars])
    if resp.get("error"):
        return json.dumps(resp["error"], indent=2), 1
    result = resp.get("result")
    if result is None:
        return clip(json.dumps(resp, indent=2)), 0
    if isinstance(result, str):
        return result, 0
    if isinstance(result, dict):
        if method.startswith("getXrefs") and "items" in result:
            lines = [f"total {result.get('totalCount')}"]
            for it in result["items"]:
                lines.append(
                    f"{it.get('fromFunction')} {it.get('fromAddress')} -> {it.get('toAddress')} "
                    f"{it.get('toFunction', '')} {it.get('refType')}"
                )
            return "\n".join(lines), 0
        for key in TEXT_KEYS:
            val = result.get(key)
            if isinstance(val, str):
                rest = {k: v for k, v in result.items() if k != key}
                if rest:
                    return val + "\n--- meta ---\n" + json.dumps(rest, indent=2)[:4000], 0
                return val, 0
    return clip(json.dumps(result, indent=2)), 0


VA_RE = re.compile(r"(?:0x)?[0-9a-fA-F]{6,16}")


def resolve_addresses(tokens, stdin_text=""):
    """The `0x`-prefixed addresses `--resolve` names, read from stdin when the only one is `-`."""
    raw = " ".join(stdin_text.split()) if tokens == ["-"] else " ".join(tokens)
    return [va if va.startswith("0x") else f"0x{va}" for va in VA_RE.findall(raw)]


def render_resolved(at, resp):
    """One `--resolve` line for a `getFunctionByAddress` response (an exception: the daemon failed)."""
    if isinstance(resp, Exception):
        return f"{at}\tERROR\t{resp}"
    result = resp.get("result", {})
    if not isinstance(result, dict) or result.get("error"):
        return f"{at}\t-\t{result.get('error') if isinstance(result, dict) else result}"
    return f"{at}\t{result.get('name', '-')}\t@{result.get('address', '-')}"


def render_fields(name, resp):
    """The `--fields` block for one `getStructure` response: named, typed fields only."""
    r = resp.get("result")
    if not r or "fields" not in r:
        return f"===== {name} MISS {str(r)[:200]}"
    lines = ["===== %s size=0x%x" % (name, r["size"])]
    for f in r["fields"]:
        fn, dt = f["fieldName"], f["dataType"]
        if not fn or dt == "undefined":
            continue
        lines.append("  +0x%03x %-34s %s" % (f["offset"], fn, dt))
    return "\n".join(lines)


def selftest():
    """Pure: argument parsing and rendering on canned responses. No daemon needed."""
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    ap = parser()
    check("method + string pair", request_for(ap.parse_args(["getContext", "a=1"])),
          ("getContext", {"a": "1"}))
    check("all-digit address stays a string",
          request_for(ap.parse_args(["getFunctionByAddress", "address=140000000"]))[1],
          {"address": "140000000"})
    check("key:= is JSON", request_for(ap.parse_args(["disassembleFunction", "limit:=50"]))[1],
          {"limit": 50})
    check("bare address decompiles", request_for(ap.parse_args(["0x140a69550"])),
          ("getDecompiledCode", {"address": "140a69550"}))
    check("--name decompiles by name", request_for(ap.parse_args(["--name", "FUN_1"])),
          ("decompileFunctionByName", {"name": "FUN_1"}))
    check("--params merges", request_for(ap.parse_args(["m", "--params", '{"x": 2}', "y=3"]))[1],
          {"x": 2, "y": "3"})
    check("string result", render("m", {"result": "int f()"}), ("int f()", 0))
    check("text key unwrapped with meta",
          render("m", {"result": {"decompiled_code": "C", "name": "f"}}),
          ("C\n--- meta ---\n" + json.dumps({"name": "f"}, indent=2), 0))
    xrefs = {"result": {"totalCount": 1, "items": [{
        "fromFunction": "A", "fromAddress": "1", "toAddress": "2", "toFunction": "B",
        "refType": "CALL"}]}}
    check("xrefs one line each", render("getXrefsTo", xrefs), ("total 1\nA 1 -> 2 B CALL", 0))
    check("error exits 1", render("m", {"error": {"m": "x"}})[1], 1)
    check("max-chars clips", render("m", {"result": {"k": 1}}, max_chars=3)[0], "{\n ")
    check("--resolve takes many addresses",
          ap.parse_args(["--resolve", "0x1402bf9b5", "1402bfb23"]).resolve,
          ["0x1402bf9b5", "1402bfb23"])
    check("--resolve addresses get 0x",
          resolve_addresses(["0x1402bf9b5", "1402bfb23", "zz"]),
          ["0x1402bf9b5", "0x1402bfb23"])
    check("--resolve - reads stdin", resolve_addresses(["-"], "0x1402bf9b5\n  1402bfb23 x\n"),
          ["0x1402bf9b5", "0x1402bfb23"])
    check("resolved function",
          render_resolved("0x1", {"result": {"name": "FUN_1", "address": "140000000"}}),
          "0x1\tFUN_1\t@140000000")
    check("resolved outside a function",
          render_resolved("0x1", {"result": {"error": "no function"}}), "0x1\t-\tno function")
    check("resolve daemon failure", render_resolved("0x1", OSError("refused")),
          "0x1\tERROR\trefused")
    check("--fields takes many names", ap.parse_args(["--fields", "A", "B"]).fields, ["A", "B"])
    struct = {"result": {"size": 0x10, "fields": [
        {"offset": 0, "fieldName": "vtable", "dataType": "void *"},
        {"offset": 8, "fieldName": "", "dataType": "undefined"},
        {"offset": 9, "fieldName": "pad", "dataType": "undefined"},
        {"offset": 0xC, "fieldName": "hp", "dataType": "int"}]}}
    check("fields drop padding", render_fields("S", struct),
          "===== S size=0x10\n  +0x000 %-34s void *\n  +0x00c %-34s int" % ("vtable", "hp"))
    check("fields miss", render_fields("S", {"result": None}), "===== S MISS None")
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def parser():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("method", nargs="?", help="camelCase daemon method, or a 0x address to decompile")
    ap.add_argument("pairs", nargs="*", help="key=value (string) or key:=json")
    ap.add_argument("--name", help="decompile the function with this name")
    ap.add_argument("--resolve", nargs="+", metavar="VA",
                    help="print the function containing each address (`-`: read them from stdin)")
    ap.add_argument("--fields", nargs="+", metavar="STRUCT",
                    help="print each structure's named fields, without the undefined padding")
    ap.add_argument("--params", default="{}", help="JSON object of extra params")
    ap.add_argument("--port", type=int, default=int(os.environ.get("GPORT", DEFAULT_PORT)))
    ap.add_argument("--max-chars", type=int, default=DEFAULT_MAX_CHARS,
                    help="clip a JSON dump to this many characters (0 = all)")
    ap.add_argument("--selftest", action="store_true")
    return ap


def main() -> int:
    args = parser().parse_args()
    if args.selftest:
        return selftest()
    if args.resolve:
        stdin_text = sys.stdin.read() if args.resolve == ["-"] else ""
        for at in resolve_addresses(args.resolve, stdin_text):
            try:
                resp = query("getFunctionByAddress", {"address": at}, port=args.port)
            except Exception as exc:  # noqa: BLE001 -- the daemon's failure is the answer here
                resp = exc
            print(render_resolved(at, resp))
        return 0
    if args.fields:
        for name in args.fields:
            print(render_fields(name, query("getStructure", {"name": name}, port=args.port)))
        return 0
    method, params = request_for(args)
    text, code = render(method, query(method, params, port=args.port, timeout=110), args.max_chars)
    print(text, file=sys.stderr if code else sys.stdout)
    return code


if __name__ == "__main__":
    sys.exit(main())
