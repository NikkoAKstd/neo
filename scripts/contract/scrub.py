"""Host-identifying scrubs and the post-write leak check of record.py.

Kept free of any third-party import so `python3 -I scripts/contract/test_scrub.py`
can exercise it. The leak patterns mirror the Rust guard
`crates/protocol/tests/leak_guard.rs`.
"""
import getpass
import re
import socket


def _word(value):
    return re.compile(r"(?<![A-Za-z0-9_])" + re.escape(value) + r"(?![A-Za-z0-9_])")


def host_identity():
    """(user, hostname) of this machine; either may be empty."""
    try:
        user = getpass.getuser()
    except Exception:
        user = ""
    try:
        host = socket.gethostname()
    except Exception:
        host = ""
    return user, host


# `Host: macOS (26.1)` / `Host: <os> (<version>)`, in raw text or JSON-escaped (stops at `\n`).
_HOST_LINE = re.compile(r"Host: [^\\\"\n(]*\([^)\\\"\n]*\)")
# `CET, UTC+01:00`
_TZ = re.compile(r"[A-Za-z]{2,5}, UTC[+-]\d{2}:\d{2}")


def scrub_host(text, user=None, host=None):
    if user is None and host is None:
        user, host = host_identity()
    text = _HOST_LINE.sub("Host: <host>", text)
    text = _TZ.sub("<tz>", text)
    for value, placeholder in ((host, "<host>"), (user, "<user>")):
        # Short names ("root", "me") would corrupt unrelated text: only >= 3 chars.
        if value and len(value) >= 3:
            text = _word(value).sub(placeholder, text)
    return text


_TOKEN = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._~+/=-")


def _run(rest, allowed):
    n = 0
    for c in rest:
        if c not in allowed:
            break
        n += 1
    return n


def leaks(text, user=None, host=None):
    """Descriptions of every leak found in `text` (empty list = clean)."""
    if user is None and host is None:
        user, host = host_identity()
    out = []
    for lit in ("/Users/", "/var/folders", "/private/var", "eyJ", "OPEN_ROUTER"):
        if lit in text:
            out.append(f"contains {lit!r}")
    for m in re.finditer(r"uid:[ \"']*(\d+)", text):
        if m.group(1) != "1000":
            out.append(f"uid:{m.group(1)} (only uid:1000 is allowed)")
    for m in re.finditer(r"Bearer ", text):
        if _run(text[m.end():], _TOKEN) >= 20:
            out.append("'Bearer ' followed by a long token")
    for m in re.finditer(r"sk-", text):
        standalone = m.start() == 0 or not text[m.start() - 1].isalnum()
        if standalone and _run(text[m.end():], _TOKEN - set("._~+/=")) >= 20:
            out.append("'sk-' followed by a long token")
    for value, what in ((user, "user name"), (host, "host name")):
        if value and len(value) >= 3 and _word(value).search(text):
            out.append(f"the local {what}")
    return out


def check_files(paths, user=None, host=None):
    """Re-reads written files; returns {path: [leaks]} for the dirty ones."""
    bad = {}
    for p in paths:
        with open(p) as f:
            found = leaks(f.read(), user, host)
        if found:
            bad[p] = found
    return bad
