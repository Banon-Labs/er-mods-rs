#!/usr/bin/env python3
"""Terse CLI over the Ghidra MCP daemon (see mcp_query.py).

Usage:
    python3 scripts/ghidra/q.py <camelCaseMethod> key=value [key:=json ...]
    python3 scripts/ghidra/q.py 0x140a69550              # decompile the function at an address
    python3 scripts/ghidra/q.py --name FUN_140a69550     # decompile a function by name
    python3 scripts/ghidra/q.py getXrefsTo address=140a69550   # one line per reference
    python3 scripts/ghidra/q.py --port 8767 getContext
    python3 scripts/ghidra/q.py --selftest

`key=value` sends the value as a string; `key:=value` sends it parsed as JSON, so `limit:=50` is
the number 50 and `address=140000000` stays a string even though it is all digits. `--params`
takes a whole JSON object and is merged under the key=value pairs. The port is `--port`, else
`$GPORT`, else 8765 (the named 1.16.2 dump; 8767 is the 1.17.0 one, see mcp-up.sh).

Prints the first long text field of the result (decompiled code / disassembly) raw, then any
remaining metadata, so decompiles are readable without jq. An xref listing (`getXrefsTo` /
`getXrefsFrom`) prints one line per reference. A daemon error goes to stderr and exits 1.
"""
import argparse
import json
import os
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
    for line in failures:
        print(f"selftest FAIL {line}")
    print(f"selftest: {len(failures)} failure(s)")
    return 1 if failures else 0


def parser():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("method", nargs="?", help="camelCase daemon method, or a 0x address to decompile")
    ap.add_argument("pairs", nargs="*", help="key=value (string) or key:=json")
    ap.add_argument("--name", help="decompile the function with this name")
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
    method, params = request_for(args)
    text, code = render(method, query(method, params, port=args.port, timeout=110), args.max_chars)
    print(text, file=sys.stderr if code else sys.stdout)
    return code


if __name__ == "__main__":
    sys.exit(main())
