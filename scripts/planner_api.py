#!/usr/bin/env python3
"""The build planner's inventory API, shared by every script that reads or stores a planner build.

    import planner_api
    doc = planner_api.get_build("bbbf0b83524d9f")              # anonymous `GET` /inventories/<id>
    session = planner_api.load_session(planner_api.LOGIN_CODE)  # an account, from its login code
    stored = planner_api.upload(doc, session)                   # `POST` /inventories, a new build

    python3 scripts/planner_api.py --selftest   # offline: no request leaves the machine

Two credentials are read here and never printed: the mod's own anonymous planner session
(`SESSION`, the file er-build-import-runtime's upload path keeps in the game directory) and an
account's login code (`LOGIN_CODE`, the code the planner's Settings page generates).
"""

from __future__ import annotations

import base64
import json
import os
import pathlib
import sys
import urllib.error
import urllib.parse
import urllib.request

_SCRIPTS_DIR = os.path.dirname(os.path.abspath(__file__))
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)
import er_run_lib  # noqa: E402 - repo-local, found through the sys.path line above

API = "https://er-inventory-api.nyasu.business/inventories"
PLANNER = "https://er-build-planner.nyasu.business/?b="
USER_AGENT = "er-mods-rs build-import (+github.com/Banon-Labs)"
SESSION = er_run_lib.installed_game_dir() / "er-build-planner-session.json"
LOGIN_CODE = pathlib.Path.home() / ".config/er-mods-rs/planner-login-code"
#: Fields the API adds to a stored build; a new build is posted without them.
SERVER_FIELDS = ("id", "author", "views", "revision", "computed")
#: Field positions in a decoded login code; see `session_from_login_code`.
CODE_EXPIRY, CODE_USER, CODE_SESSION = 1, 2, 4
TIMEOUT_S = 20


def request(url, body=None, headers=None, *, method: str | None = None, exit_on_http_error: bool = True,
            timeout: float = TIMEOUT_S):
    """One JSON request: a `GET`, or a `POST` of `body`, or `method` (a `PATCH`) when given. An HTTP
    error status ends the process with the method, URL, code and the first 500 bytes of the reply,
    unless `exit_on_http_error` is false, when the `HTTPError` propagates."""
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method, headers={"User-Agent": USER_AGENT,
        "Content-Type": "application/json", **(headers or {})})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.load(resp)
    except urllib.error.HTTPError as e:
        if not exit_on_http_error:
            raise
        sys.exit(f"{req.get_method()} {url}: HTTP {e.code}: {e.read()[:500]!r}")


def get_build(build_id: str, *, timeout: float = TIMEOUT_S, user_agent: str = USER_AGENT) -> dict:
    """One build as anyone reads it: an unauthenticated `GET /inventories/<id>`. Errors propagate."""
    req = urllib.request.Request(f"{API}/{build_id}", headers={"User-Agent": user_agent})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.load(resp)


def auth_headers(session: dict) -> dict:
    return {"Authorization": f"Basic {session['session']}", "User": session["user"]}


def stored_session() -> dict:
    """The mod's own anonymous planner session (`SESSION`)."""
    return json.loads(SESSION.read_text(encoding="utf-8"))


def session_from_login_code(text: str) -> dict:
    """The planner's login code as `{"session", "user", "expires"}`.

    The code is base64 of `random;expiry;b64(userId);b7d44a1b;b64(sessionId);QQ`, read from the
    `LoginCodeTool` component of its Settings chunk (PreferencesView-BcQxlwje.js), whose importer
    takes fields 1, 2 and 4. It carries the account's own session id; the 24-hour expiry is the
    planner's own check on importing the code, not something the API enforces.
    """
    fields = base64.b64decode(text.strip()).decode().split(";")
    if len(fields) <= CODE_SESSION:
        raise ValueError(f"a login code has six fields, this one {len(fields)}")
    return {"user": base64.b64decode(fields[CODE_USER]).decode(),
            "session": base64.b64decode(fields[CODE_SESSION]).decode(),
            "expires": int(fields[CODE_EXPIRY])}


def load_session(login_code_file: pathlib.Path | None) -> dict:
    """The account of `login_code_file`, checked with the planner (`is-valid-uid`), or the mod's
    own anonymous session when it is None. Prints the account's name, never the code."""
    if login_code_file is None:
        return stored_session()
    text = login_code_file.expanduser().read_text(encoding="utf-8").strip()
    if not text:
        sys.exit(f"{login_code_file} is empty; paste the planner's login code into it")
    try:
        session = session_from_login_code(text)
    except ValueError as e:
        sys.exit(f"{login_code_file} does not hold a planner login code: {e}")
    query = urllib.parse.urlencode({"q": session["user"], "s": session["session"]})
    check = request(f"{API.rsplit('/', 1)[0]}/is-valid-uid?{query}")
    if not check.get("valid"):
        sys.exit("the planner says that login code's session is not valid")
    name = base64.b64decode(check["result"]).decode() if check.get("result") else "?"
    print(f"account: {name}")
    return session


def upload(doc: dict, session: dict, update: str = "", **kw) -> dict:
    """Store `doc` as a new build (`update` empty) or over the account's build `update`; the API's
    reply, whose `id` is missing when it refused. `kw` goes to `request`."""
    return request(API, {"id": update, "data": doc, "gameId": 1, "version": doc.get("version")},
                   auth_headers(session), **kw)


def selftest() -> int:
    failed = []

    def check(name: str, ok: bool) -> None:
        print(f"  {'ok  ' if ok else 'FAIL'} {name}")
        if not ok:
            failed.append(name)

    def b64(text: str) -> str:
        return base64.b64encode(text.encode()).decode()

    # The planner's own generator: btoa([rand8, expiry, btoa(user), "b7d44a1b", btoa(session), "QQ"].join(";")).
    code = b64(";".join(["12345678", "1760400000", b64("user-1"), "b7d44a1b", b64("sess-2"), "QQ"]))
    check("a login code decodes to its user, session and expiry",
          session_from_login_code(f"  {code}\n") == {"user": "user-1", "session": "sess-2", "expires": 1760400000})
    try:
        session_from_login_code(b64("only;three;fields"))
        check("a short code is refused", False)
    except ValueError:
        check("a short code is refused", True)
    check("auth headers carry the session and user",
          auth_headers({"session": "s", "user": "u"}) == {"Authorization": "Basic s", "User": "u"})
    check("the login code lives under ~/.config/er-mods-rs",
          LOGIN_CODE == pathlib.Path.home() / ".config/er-mods-rs/planner-login-code")
    check("the session file is in the game directory",
          SESSION.name == "er-build-planner-session.json"
          and SESSION.parent == er_run_lib.installed_game_dir())

    # No request leaves the machine: urlopen is replaced by a recorder.
    seen = []

    class Reply:
        def __init__(self, payload):
            self.payload = payload

        def __enter__(self):
            return self

        def __exit__(self, *exc):
            return False

        def read(self, *a):
            return json.dumps(self.payload).encode()

    real = urllib.request.urlopen

    def fake(req, timeout=None):
        seen.append((req.get_method(), req.full_url, dict(req.header_items()), req.data, timeout))
        if req.full_url.endswith("/refuse"):
            raise urllib.error.HTTPError(req.full_url, 403, "no", {}, None)
        return Reply({"id": "new1"})

    urllib.request.urlopen = fake
    try:
        get_build("abc")
        m, url, hdr, data, timeout = seen[-1]
        check("get_build is an anonymous GET of the build",
              (m, url, data, timeout) == ("GET", f"{API}/abc", None, TIMEOUT_S)
              and hdr.get("User-agent") == USER_AGENT and "Authorization" not in hdr)
        get_build("abc", timeout=8, user_agent="other")
        check("get_build takes a timeout and a user agent",
              seen[-1][4] == 8 and seen[-1][2].get("User-agent") == "other")
        reply = upload({"version": "3.12.2", "name": "x"}, {"session": "s", "user": "u"}, "old")
        m, url, hdr, data, _ = seen[-1]
        check("upload posts the document with the session's headers",
              reply == {"id": "new1"} and m == "POST" and url == API
              and json.loads(data) == {"id": "old", "data": {"version": "3.12.2", "name": "x"}, "gameId": 1,
                                       "version": "3.12.2"}
              and hdr.get("Authorization") == "Basic s" and hdr.get("User") == "u")
        request(f"{API}/abc/visibility", {"isPublic": True}, {"User": "u"}, method="PATCH")
        m, url, hdr, data, timeout = seen[-1]
        check("a method argument sends that method with the body",
              (m, url, json.loads(data), timeout) == ("PATCH", f"{API}/abc/visibility", {"isPublic": True}, TIMEOUT_S)
              and hdr.get("User") == "u" and hdr.get("Content-type") == "application/json")
        try:
            request(f"{API}/refuse")
            check("an HTTP error ends the process", False)
        except SystemExit as e:
            check("an HTTP error ends the process", "HTTP 403" in str(e))
        try:
            request(f"{API}/refuse", exit_on_http_error=False)
            check("an HTTP error can propagate instead", False)
        except urllib.error.HTTPError as e:
            check("an HTTP error can propagate instead", e.code == 403)
    finally:
        urllib.request.urlopen = real
    print(f"planner_api selftest: {'FAIL ' + ', '.join(failed) if failed else 'ok'}")
    return 1 if failed else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--selftest"]:
        sys.exit(selftest())
    print(__doc__)
    sys.exit(0 if sys.argv[1:] in ([], ["--help"], ["-h"]) else 2)
