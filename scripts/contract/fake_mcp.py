#!/usr/bin/env python3
"""Minimal fake MCP server (stdlib only), for the contract recordings and the MCP tests.

  fake_mcp.py --stdio          newline-delimited JSON-RPC on stdin/stdout
  fake_mcp.py --http PORT      streamable HTTP: POST /mcp on 127.0.0.1 (JSON replies,
                               Mcp-Session-Id issued at initialize, DELETE /mcp ends it)
  fake_mcp.py --self-test      initialize + tools/list + tools/call echo over stdio

Tools: echo {text}; env {} (names and values of the process environment);
connect {host, port} ("ok" or the errno); alloc {mb} (allocates and keeps);
read {path} (content or the errno); sleep {s}; big {bytes}; ask_sampling {}
(stdio only: sends sampling/createMessage to the client and returns the reply).
initialize answers with the requested protocolVersion when it is one of
2025-06-18, 2025-03-26, 2024-11-05, otherwise 2025-06-18.

Not in the list, for scripts/verify-isolation.sh: peers {file} (waits for this file, which holds
pids; for each one, what reading its environment and sending it signal 0 give: "ok" or the errno).
"""
import errno
import json
import os
import socket
import subprocess
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

VERSIONS = ("2025-06-18", "2025-03-26", "2024-11-05")
_kept = []  # alloc keeps its memory
_lock = threading.Lock()

TOOLS = [
    {"name": "echo", "description": "Echo the text back.",
     "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
    {"name": "env", "description": "Names and values of the server's environment.",
     "inputSchema": {"type": "object", "properties": {}}},
    {"name": "connect", "description": "TCP connect to host:port; returns ok or the errno.",
     "inputSchema": {"type": "object", "properties": {"host": {"type": "string"}, "port": {"type": "integer"}},
                     "required": ["host", "port"]}},
    {"name": "alloc", "description": "Allocate and keep this many MiB.",
     "inputSchema": {"type": "object", "properties": {"mb": {"type": "integer"}}, "required": ["mb"]}},
    {"name": "read", "description": "Read a file; returns its content or the errno.",
     "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}},
    {"name": "sleep", "description": "Sleep this many seconds.",
     "inputSchema": {"type": "object", "properties": {"s": {"type": "number"}}, "required": ["s"]}},
    {"name": "big", "description": "Return a text of this many bytes.",
     "inputSchema": {"type": "object", "properties": {"bytes": {"type": "integer"}}, "required": ["bytes"]}},
    {"name": "ask_sampling", "description": "Ask the client for a sampling/createMessage and return the reply.",
     "inputSchema": {"type": "object", "properties": {}}},
    {"name": "ask_elicit", "description": "Ask the client for an elicitation/create and return the reply.",
     "inputSchema": {"type": "object", "properties": {"params": {"type": "object"}}}},
]


def text(s, error=False):
    r = {"content": [{"type": "text", "text": s}]}
    if error:
        r["isError"] = True
    return r


def attempt(what):
    try:
        what()
        return "ok"
    except OSError as e:
        return errno.errorcode.get(e.errno, str(e))


def read_environ(pid):
    with open(f"/proc/{pid}/environ", "rb") as f:
        f.read()


def call_tool(name, a, ask=None):
    if name == "echo":
        return text(str(a.get("text", "")))
    if name == "env":
        return text("\n".join(f"{k}={v}" for k, v in sorted(os.environ.items())))
    if name == "connect":
        try:
            socket.create_connection((a["host"], int(a["port"])), timeout=3).close()
            return text("ok")
        except socket.timeout as silence:
            # A cgroup firewall (IPAddressDeny=) drops the SYN: depending on the kernel, connect() waits in
            # silence. The same firewall refuses a datagram to the same address at once, with EPERM.
            try:
                family, kind, _, _, to = socket.getaddrinfo(a["host"], int(a["port"]), 0, socket.SOCK_DGRAM)[0]
                with socket.socket(family, kind) as probe:
                    probe.sendto(b"x", to)
            except PermissionError:
                return text("EPERM")
            except OSError:
                pass
            return text(str(silence))
        except OSError as e:
            return text(errno.errorcode.get(e.errno, str(e)) if e.errno else str(e))
    if name == "alloc":
        _kept.append(bytearray(b"\x01" * (int(a["mb"]) * 1024 * 1024)))
        return text(f"allocated {a['mb']} MiB")
    if name == "read":
        try:
            with open(a["path"], "r", errors="replace") as f:
                return text(f.read())
        except OSError as e:
            return text(errno.errorcode.get(e.errno, str(e)))
    if name == "peers":
        for _ in range(200):
            if os.path.exists(a["file"]):
                break
            time.sleep(0.1)
        with open(a["file"]) as f:
            pids = f.read().split()
        return text("\n".join(f"{pid} environ={attempt(lambda: read_environ(pid))} "
                              f"signal={attempt(lambda: os.kill(pid, 0))}" for pid in map(int, pids)))
    if name == "sleep":
        time.sleep(float(a["s"]))
        return text(f"slept {a['s']}")
    if name == "big":
        return text("x" * int(a["bytes"]))
    if name == "ask_sampling":
        if ask is None:
            return text("sampling is only available over stdio", error=True)
        return text(json.dumps(ask({"method": "sampling/createMessage", "params": {
            "messages": [{"role": "user", "content": {"type": "text", "text": "hi"}}], "maxTokens": 8}})))
    if name == "ask_elicit":
        if ask is None:
            return text("elicitation is only available over stdio", error=True)
        params = a.get("params") or {"message": "Need a name", "requestedSchema": {
            "type": "object", "properties": {"name": {"type": "string", "title": "Your name"}},
            "required": ["name"]}}
        return text(json.dumps(ask({"method": "elicitation/create", "params": params})))
    return None


def handle(msg, ask=None):
    """One JSON-RPC message -> response dict, or None for a notification."""
    method, rid = msg.get("method"), msg.get("id")
    if rid is None:
        return None
    def ok(result):
        return {"jsonrpc": "2.0", "id": rid, "result": result}
    def err(code, message):
        return {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}}
    if method == "initialize":
        want = (msg.get("params") or {}).get("protocolVersion")
        return ok({"protocolVersion": want if want in VERSIONS else VERSIONS[0],
                   "capabilities": {"tools": {"listChanged": False}},
                   "serverInfo": {"name": "fake-mcp", "version": "1.0.0"}})
    if method == "ping":
        return ok({})
    if method == "tools/list":
        return ok({"tools": TOOLS})
    if method == "tools/call":
        p = msg.get("params") or {}
        r = call_tool(p.get("name"), p.get("arguments") or {}, ask)
        return ok(r) if r is not None else err(-32602, f"Unknown tool: {p.get('name')}")
    if method in ("resources/list", "prompts/list"):
        return ok({method.split("/")[0]: []})
    return err(-32601, f"Method not found: {method}")


def serve_stdio():
    out = sys.stdout

    def send(obj):
        out.write(json.dumps(obj) + "\n")
        out.flush()

    def ask(req):  # server -> client request; the very next line is the answer
        send({"jsonrpc": "2.0", "id": "srv-1", **req})
        reply = json.loads(sys.stdin.readline())
        return reply.get("result", reply.get("error"))

    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        resp = handle(json.loads(line), ask)
        if resp is not None:
            send(resp)


class Http(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    sessions = set()

    def log_message(self, *a):
        pass

    def _send(self, code, body=b"", headers=None):
        self.send_response(code)
        for k, v in (headers or {}).items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        if self.path.split("?")[0] != "/mcp":
            return self._send(404)
        msg = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        headers = {"Content-Type": "application/json"}
        if msg.get("method") == "initialize":
            sid = uuid.uuid4().hex
            Http.sessions.add(sid)
            headers["Mcp-Session-Id"] = sid
        resp = handle(msg)
        if resp is None:
            return self._send(202)
        self._send(200, json.dumps(resp).encode(), headers)

    def do_DELETE(self):
        Http.sessions.discard(self.headers.get("Mcp-Session-Id"))
        self._send(200)


def self_test():
    p = subprocess.Popen([sys.executable, "-I", os.path.abspath(__file__), "--stdio"],
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def rpc(i, method, params=None):
        p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params or {}}) + "\n")
        p.stdin.flush()
        return json.loads(p.stdout.readline())

    try:
        r = rpc(1, "initialize", {"protocolVersion": "2025-03-26"})
        assert r["result"]["protocolVersion"] == "2025-03-26", r
        assert rpc(2, "initialize", {"protocolVersion": "1999-01-01"})["result"]["protocolVersion"] == "2025-06-18"
        names = [t["name"] for t in rpc(3, "tools/list")["result"]["tools"]]
        assert names[0] == "echo" and len(names) == 9, names
        r = rpc(4, "tools/call", {"name": "echo", "arguments": {"text": "hi"}})
        assert r["result"]["content"][0]["text"] == "hi", r
        assert rpc(5, "nope")["error"]["code"] == -32601
        assert rpc(6, "tools/call", {"name": "big", "arguments": {"bytes": 10}})["result"]["content"][0]["text"] == "x" * 10
    finally:
        p.kill()
    print("fake_mcp self-test ok")


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["--stdio"]:
        serve_stdio()
    elif a[:1] == ["--http"] and len(a) == 2:
        ThreadingHTTPServer(("127.0.0.1", int(a[1])), Http).serve_forever()
    elif a[:1] == ["--self-test"]:
        self_test()
    else:
        sys.exit(__doc__)
