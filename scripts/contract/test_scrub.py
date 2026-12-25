"""Unit test of scrub.py on synthetic input. Run: python3 -I scripts/contract/test_scrub.py"""
import importlib.util
import os
import tempfile

here = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("scrub", os.path.join(here, "scrub.py"))
scrub = importlib.util.module_from_spec(spec)
spec.loader.exec_module(scrub)

U, H = "jdoe42", "bobs-mbp"

s = scrub.scrub_host(
    '{"t":"Host: macOS (26.1)\\nConversation started: Monday (CET, UTC+01:00)\\nuser jdoe42 on bobs-mbp.local"}', U, H
)
assert "macOS" not in s and "Host: <host>\\n" in s, s
assert "CET" not in s and "(<tz>)" in s, s
assert U not in s and "<user>" in s and "<host>.local" in s, s
assert scrub.scrub_host("jdoe421 stays", U, H) == "jdoe421 stays"  # word boundaries
assert scrub.scrub_host("Host: Linux (6.1.0-debian)", "", "") == "Host: <host>"
assert scrub.scrub_host("me and me", "me", "me") == "me and me"  # too short to scrub safely

for dirty in (
    "/Users/bob/x", "/var/folders/a", "/private/var/x", "uid:501", "eyJhbGciOiJ",
    "Bearer " + "a" * 20, "sk-" + "b" * 24, "OPEN_ROUTER_API_KEY", "hello jdoe42", "on bobs-mbp",
):
    assert scrub.leaks(dirty, U, H), dirty
for clean in ("uid:1000", "Bearer <access_token>", "Bearer short", "task-" + "c" * 30, "Host: <host>", "(<tz>)"):
    assert not scrub.leaks(clean, U, H), clean

with tempfile.TemporaryDirectory() as d:
    ok, bad = os.path.join(d, "ok.jsonl"), os.path.join(d, "bad.jsonl")
    open(ok, "w").write('{"a":"uid:1000"}\n')
    open(bad, "w").write('{"a":"/Users/x"}\n')
    r = scrub.check_files([ok, bad], U, H)
    assert list(r) == [bad], r

print("test_scrub: ok")
