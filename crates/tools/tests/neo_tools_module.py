"""Tests of the `neo_tools` module of execute_code, without the daemon.

Run by `tests/neo_tools_module.rs`:
    python3 -I neo_tools_module.py <path of neo_tools.py>

The module talks to a fake daemon over one end of a socketpair, exactly as
it talks to the real one over its inherited descriptor: one JSON object per
line, `{"id", "tool", "args"}` out, `{"id", "ok", "content" | "error"}` in.
"""

import json
import socket
import sys
import threading
import types


def load(path):
    """A fresh copy of the module (its own call counter)."""
    with open(path, encoding="utf-8") as f:
        src = f.read()
    m = types.ModuleType("neo_tools")
    exec(compile(src, "neo_tools.py", "exec"), m.__dict__)
    return m


class FakeDaemon:
    """Answers each request with `answer(req)`; records the raw lines."""

    def __init__(self, sock, answer):
        self.sock = sock
        self.answer = answer
        self.lines = []
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def run(self):
        r = self.sock.makefile("rb")
        while True:
            line = r.readline()
            if not line:
                return
            self.lines.append(line)
            reply = self.answer(json.loads(line))
            if reply is None:
                self.sock.close()
                return
            self.sock.sendall(json.dumps(reply).encode() + b"\n")


def attached(path, answer):
    m = load(path)
    a, b = socket.socketpair()
    m._attach(a)
    return m, FakeDaemon(b, answer)


def ok_echo(req):
    return {"id": req["id"], "ok": True, "content": f"{req['tool']}:{json.dumps(req['args'], sort_keys=True)}"}


def test_framing(path):
    m, d = attached(path, ok_echo)
    assert m.read_file("a.txt") == 'read_file:{"path": "a.txt"}'
    assert m.read_file("b", offset=2, limit=3) == 'read_file:{"limit": 3, "offset": 2, "path": "b"}'
    assert m.write_file("w", "é\n") == 'write_file:{"content": "\\u00e9\\n", "path": "w"}'
    assert m.patch_file("p", "x", "y").startswith("patch_file:")
    assert m.search_files("pat").startswith("search_files:")
    assert m.shell_exec("ls", timeout_s=5) == 'shell_exec:{"command": "ls", "timeout_s": 5}'
    assert m.web_search("q").startswith("web_search:")
    assert m.web_fetch("https://example.com").startswith("web_fetch:")
    # One request per line, newline terminated, ids increasing, nothing else.
    assert len(d.lines) == 8, d.lines
    ids = []
    for line in d.lines:
        assert line.endswith(b"\n") and line.count(b"\n") == 1, line
        msg = json.loads(line)
        assert set(msg) == {"id", "tool", "args"}, msg
        assert isinstance(msg["args"], dict)
        ids.append(msg["id"])
    assert ids == sorted(ids) and len(set(ids)) == 8, ids
    # Optional arguments left out are not sent.
    assert json.loads(d.lines[0])["args"] == {"path": "a.txt"}
    assert m.calls_made() == 8


def test_server_error_is_tool_error(path):
    def deny(req):
        return {"id": req["id"], "ok": False, "error": "denied by the user"}

    m, _ = attached(path, deny)
    try:
        m.write_file("x", "y")
    except m.ToolError as e:
        assert str(e) == "denied by the user", str(e)
    else:
        raise AssertionError("no ToolError")
    assert issubclass(m.ToolError, Exception)
    # The script can go on after a refusal.
    try:
        m.read_file("x")
    except m.ToolError:
        pass


def test_51st_call_is_refused_without_contacting_the_daemon(path):
    m, d = attached(path, ok_echo)
    for i in range(50):
        m.read_file(f"f{i}")
    try:
        m.read_file("one too many")
    except m.ToolError as e:
        assert "50" in str(e), str(e)
    else:
        raise AssertionError("the 51st call went through")
    assert len(d.lines) == 50, len(d.lines)
    assert m.calls_made() == 50


def test_forbidden_tools_are_absent(path):
    m = load(path)
    for name in ("execute_code", "delegate_task", "clarify"):
        assert not hasattr(m, name), name
    assert sorted(m.__all__) == sorted([
        "ToolError", "read_file", "write_file", "patch", "patch_file", "search_files",
        "terminal", "shell_exec", "web_search", "web_extract", "web_fetch", "json_parse",
        "shell_quote", "retry", "calls_made", "mcp_call",
    ]), m.__all__


def test_mcp_call_relays_the_full_name_and_rejects_other_names(path):
    seen = []
    m, _ = attached(path, lambda req: (seen.append(req), {"id": req["id"], "ok": True, "content": "r"})[1])
    assert m.mcp_call("mcp__a__b", x=1) == "r"
    assert seen[0]["tool"] == "mcp__a__b" and seen[0]["args"] == {"x": 1}
    try:
        m.mcp_call("read_file")
    except m.ToolError:
        pass
    else:
        raise AssertionError("a non-MCP name must be refused")
    assert len(seen) == 1


def test_closed_or_garbled_channel_is_tool_error(path):
    m, _ = attached(path, lambda req: None)  # closes without answering
    try:
        m.read_file("x")
    except m.ToolError as e:
        assert "closed" in str(e), str(e)
    else:
        raise AssertionError("no ToolError")

    m, _ = attached(path, lambda req: {"id": req["id"] + 1, "ok": True, "content": ""})
    try:
        m.read_file("x")
    except m.ToolError as e:
        assert "unexpected" in str(e), str(e)
    else:
        raise AssertionError("no ToolError")

    m = load(path)  # never attached
    try:
        m.read_file("x")
    except m.ToolError:
        pass
    else:
        raise AssertionError("no ToolError")


def test_unserializable_arguments_do_not_count(path):
    m, d = attached(path, ok_echo)
    try:
        m.write_file("x", b"bytes")
    except TypeError:
        pass
    else:
        raise AssertionError("bytes were sent")
    assert m.calls_made() == 0 and d.lines == []


def test_results_read_like_text_and_like_upstream_dicts(path):
    def answer(req):
        t, a = req["tool"], req["args"]
        if t == "shell_exec":
            content = "hello\n[exit code 3]"
        elif t == "search_files" and a.get("output_mode") == "count":
            content = "a.py: 2\nb.py: 1"
        elif t == "search_files":
            content = "src/a.py\n3: needle here\n4- context\n[id].tsx\n7: 1: x\n[1 more results; continue with offset=2]"
        elif t == "web_search":
            content = json.dumps({"results": [{"title": "T", "url": "https://x", "content": "C"}]})
        elif t == "web_extract":
            content = json.dumps({"results": [{"url": "https://x", "content": "page"}]})
        else:
            content = f"{t}:{json.dumps(a, sort_keys=True)}"
        return {"id": req["id"], "ok": True, "content": content}

    m, d = attached(path, answer)
    r = m.terminal("ls", timeout=9, workdir="sub")
    assert r["exit_code"] == 3 and r["output"] == "hello" and "[exit code 3]" in r
    assert json.loads(d.lines[0])["args"] == {"command": "ls", "timeout": 9, "workdir": "sub"}
    assert isinstance(r, str) and r.startswith("hello")  # still the text
    s_ = m.search_files("needle", file_glob="*.py", context=1)
    assert s_["matches"] == [
        {"path": "src/a.py", "line": 3, "content": "needle here"},
        {"path": "src/a.py", "line": 4, "content": "context", "context": True},
        {"path": "[id].tsx", "line": 7, "content": "1: x"},
    ], s_["matches"]
    sent = json.loads(d.lines[1])["args"]
    assert sent == {"pattern": "needle", "file_glob": "*.py", "context": 1}, sent
    assert m.search_files("x", output_mode="count")["matches"] == [
        {"path": "a.py", "count": 2}, {"path": "b.py", "count": 1}]
    w = m.web_search("q", limit=3)
    assert w["data"]["web"] == [{"url": "https://x", "title": "T", "description": "C"}]
    assert json.loads(d.lines[3])["args"] == {"query": "q", "max_results": 3}
    assert m.web_extract("https://x")["results"][0]["content"] == "page"
    assert json.loads(d.lines[4])["args"] == {"urls": ["https://x"]}
    # patch(): replace mode, replace_all, and the V4A mode.
    m.patch("p", "a", "b", replace_all=True)
    assert json.loads(d.lines[5])["args"] == {
        "path": "p", "old_string": "a", "new_string": "b", "replace_all": True}
    m.patch(mode="patch", patch="*** Begin Patch\n*** End Patch")
    assert json.loads(d.lines[6])["tool"] == "patch_file"
    assert m.read_file("a")["content"].startswith("read_file:")
    assert m.write_file("a", "b")["status"] == "ok"


def test_helpers(path):
    m = load(path)
    assert m.json_parse("\ufeff{\"a\": \"x\ty\"}") == {"a": "x\ty"}
    assert m.shell_quote("a b'c") == "'a b'\"'\"'c'"
    calls = []

    def flaky():
        calls.append(1)
        if len(calls) < 3:
            raise ValueError("no")
        return "ok"

    import time as _t
    real, _t.sleep = _t.sleep, lambda s: None
    try:
        assert m.retry(flaky, max_attempts=3, delay=0) == "ok"
    finally:
        _t.sleep = real
    try:
        m.retry(lambda: 1 / 0, max_attempts=1)
    except ZeroDivisionError:
        pass
    else:
        raise AssertionError("retry swallowed the error")


def main():
    path = sys.argv[1]
    tests = [v for k, v in sorted(globals().items()) if k.startswith("test_")]
    for t in tests:
        t(path)
        print("ok", t.__name__)
    print(f"{len(tests)} passed")


if __name__ == "__main__":
    main()
