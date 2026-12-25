#!/usr/bin/env python3
"""Fake OpenAI-compatible LLM for recording upstream traffic (stdlib only).

POST /v1/chat/completions streams SSE: content deltas, a finish_reason "stop"
chunk, a usage chunk, then `data: [DONE]`. A user message containing "SLOW"
streams one word per second (so a prompt can be interrupted mid-stream);
"CLARIFY" / "APPROVE" make the model call the clarify / terminal tool (first
turn only, i.e. while no tool result is in the history). "TOOLCALL {json}" with
{"name":..., "arguments":{...}} makes the model call exactly that tool, the
arguments streamed in several deltas (the real OpenAI wire shape); once the
tool result is in the history the model answers with plain text.
GET /v1/models returns a one-model list. GET /_journal returns what the model saw
in the last streamed requests (did the system prompt carry the skills index or
the memory block?): [{system, tools, last_user}], newest last. TOOLCALL also covers
`mcp__fake__echo`, `memory` and `skill_view` (any tool name). Usage: fake_llm.py PORT
"""
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

JOURNAL = []  # one entry per streamed chat request

WORDS = ["Hello", "from", "the", "fake", "model."]


def last_user_text(msgs):
    for m in reversed(msgs):
        if m.get("role") == "user":
            c = m.get("content")
            return c if isinstance(c, str) else json.dumps(c)
    return ""


class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        if self.path.startswith("/_journal"):
            b = json.dumps(JOURNAL).encode()
        else:
            b = self._models()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def _models(self):
        return json.dumps({"object": "list", "data": [{"id": "fake-model", "object": "model", "owned_by": "fake"}]}).encode()

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        msgs = req.get("messages", [])
        text = json.dumps(msgs)
        slow = "SLOW" in text
        tool = None
        frag = False
        if msgs and msgs[-1].get("role") == "user":
            last = json.dumps(msgs[-1].get("content"))
            if "TOOLCALL " in last:
                raw_text = msgs[-1]["content"] if isinstance(msgs[-1].get("content"), str) else last
                spec, _ = json.JSONDecoder().raw_decode(raw_text[raw_text.index("TOOLCALL ") + 9:])  # tolerate text appended after the JSON
                tool, frag = (spec["name"], spec["arguments"]), True
            elif "CLARIFY" in last:
                tool = ("clarify", {"questions": [{"question": "Which colour?", "choices": ["blue", "red"]}]})
            elif "APPROVE" in last:
                tool = ("terminal", {"command": "chmod 777 /nonexistent-recording-target"})
        words = ["slow"] * 30 if slow else WORDS
        if not req.get("stream"):  # aux calls (title generation) are not streamed
            b = json.dumps({"id": "chatcmpl-fake", "object": "chat.completion", "created": 0, "model": "fake-model",
                            "choices": [{"index": 0, "finish_reason": "stop",
                                         "message": {"role": "assistant", "content": "Fake Title"}}],
                            "usage": {"prompt_tokens": 10, "completion_tokens": 2, "total_tokens": 12}}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(b)))
            self.end_headers()
            self.wfile.write(b)
            return
        system = next((m.get("content") for m in msgs if m.get("role") == "system"), "")
        JOURNAL.append({"system": system if isinstance(system, str) else json.dumps(system),
                        "tools": [t.get("function", {}).get("name") for t in req.get("tools") or []],
                        "last_user": last_user_text(msgs)})
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def chunk(delta, finish=None, usage=None):
            c = {"id": "chatcmpl-fake", "object": "chat.completion.chunk", "created": 0, "model": "fake-model",
                 "choices": [] if usage else [{"index": 0, "delta": delta, "finish_reason": finish}]}
            if usage:
                c["usage"] = usage
            self.wfile.write(b"data: " + json.dumps(c).encode() + b"\n\n")
            self.wfile.flush()

        try:
            chunk({"role": "assistant", "content": ""})
            if tool:
                if frag:  # id + name first, then the arguments JSON cut in 8-char pieces
                    chunk({"tool_calls": [{"index": 0, "id": "call_fake1", "type": "function",
                                           "function": {"name": tool[0], "arguments": ""}}]})
                    raw = json.dumps(tool[1])
                    for i in range(0, len(raw), 8):
                        chunk({"tool_calls": [{"index": 0, "function": {"arguments": raw[i:i + 8]}}]})
                else:
                    call = {"index": 0, "id": "call_fake1", "type": "function",
                            "function": {"name": tool[0], "arguments": json.dumps(tool[1])}}
                    chunk({"tool_calls": [call]})
                chunk({}, finish="tool_calls")
                words = []
            for w in words:
                chunk({"content": w + " "})
                time.sleep(1 if slow else 0.05)
            if not tool:
                chunk({}, finish="stop")
            chunk({}, usage={"prompt_tokens": 10, "completion_tokens": len(words), "total_tokens": 10 + len(words)})
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
