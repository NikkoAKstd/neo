"""Tools of the Neo agent, callable from an `execute_code` script.

    import neo_tools
    text = neo_tools.read_file("notes.txt")

Each function runs one tool call and returns the tool's text result. The
call goes to the tool daemon over an inherited descriptor, and from there to
the server, which applies the usual approval policy (a write may need your
approval, shown as a card) and runs it. A refusal or a failure raises
`ToolError`, whose message says why; the script may catch it and go on.

The names and signatures are those of hermes-agent's `neo_tools` (`terminal`, `patch`,
`web_extract`, `read_file(path, offset, limit)`...). Each result is the tool's text AND
answers like upstream's dict: `read_file(p)["content"]`, `terminal(c)["output"]` and
`["exit_code"]`, `search_files(...)["matches"]`, `web_search(q)["data"]["web"]`,
`web_extract(urls)["results"]`, `patch(...)["status"]`. The old names (`patch_file`, `shell_exec`,
`web_fetch`) keep working.

At most 50 tool calls per script; the next one raises `ToolError` without
being sent. `execute_code`, `delegate_task` and `clarify` are not available
from a script.
"""

import json
import re
import shlex
import threading
import time

__all__ = [
    "ToolError",
    "read_file",
    "write_file",
    "patch",
    "patch_file",
    "search_files",
    "terminal",
    "shell_exec",
    "web_search",
    "web_extract",
    "web_fetch",
    "json_parse",
    "shell_quote",
    "retry",
    "calls_made",
    "mcp_call",
]

MAX_CALLS = 50


class ToolError(Exception):
    """A tool call was refused or failed; `str(e)` is the reason."""


_lock = threading.Lock()
_sock = None
_rfile = None
_calls = 0
_next_id = 0


def _attach(sock, rfile=None):
    """Connects the module to its channel (done once, before the script)."""
    global _sock, _rfile
    _sock = sock
    _rfile = rfile if rfile is not None else sock.makefile("rb")


def calls_made():
    """Number of tool calls sent so far by this script."""
    return _calls


def _call(tool, args):
    global _calls, _next_id
    with _lock:
        if _sock is None:
            raise ToolError("no channel to the tool daemon")
        if _calls >= MAX_CALLS:
            raise ToolError(f"tool call limit reached ({MAX_CALLS} per script)")
        rid = _next_id + 1
        # Built first: arguments that are not JSON fail here, before counting.
        line = json.dumps({"id": rid, "tool": tool, "args": args}).encode("ascii") + b"\n"
        _next_id = rid
        _calls += 1
        try:
            _sock.sendall(line)
            reply = _rfile.readline()
        except OSError as e:
            raise ToolError(f"the channel to the tool daemon failed: {e}") from None
        if not reply:
            raise ToolError("the channel to the tool daemon is closed")
        try:
            msg = json.loads(reply)
        except ValueError:
            raise ToolError("malformed answer from the tool daemon") from None
        if not isinstance(msg, dict) or msg.get("id") != rid:
            raise ToolError("unexpected answer from the tool daemon")
        if msg.get("ok") is True:
            content = msg.get("content", "")
            return content if isinstance(content, str) else str(content)
        raise ToolError(str(msg.get("error", "the tool call failed")))


def _finish():
    """Says the script is over, and waits for the answer (only where neo asks for it)."""
    if not _lock.acquire(timeout=1):
        return
    try:
        _sock.sendall(b'{"end": true}\n')
        _rfile.readline()
    except OSError:
        pass
    finally:
        _lock.release()


def _args(**kw):
    return {k: v for k, v in kw.items() if v is not None}


class _Result(str):
    """The text of a tool result that also answers like the dict hermes-agent returns.

    `str` operations are those of the text; indexing with a string key (and `.get`, `.keys`,
    `.items`) reads the fields parsed from it, so scripts written for upstream run unchanged.
    """

    _data = None

    def __new__(cls, text, data=None):
        obj = super().__new__(cls, text)
        obj._data = data if isinstance(data, dict) else {}
        return obj

    def __getitem__(self, key):
        if isinstance(key, str):
            return self._data[key]
        return str.__getitem__(self, key)

    def get(self, key, default=None):
        return self._data.get(key, default)

    def keys(self):
        return self._data.keys()

    def items(self):
        return self._data.items()

    def values(self):
        return self._data.values()


_EXIT_RE = re.compile(r"\n?\[exit code (-?\d+)\]\s*$")
_MATCH_RE = re.compile(r"^(?P<line>\d+)(?P<sep>[:-]) (?P<text>.*)$")


def read_file(path, offset=None, limit=None):
    """Text of a file with `LINE|text` rows (`offset`: first line, 1-indexed, default 1; `limit`:
    lines, default and maximum 2000).

    Result fields: "content" (the rows), "truncated" (whether more follows).
    """
    text = _call("read_file", _args(path=path, offset=offset, limit=limit))
    return _Result(text, {"content": text, "truncated": "[truncated: continue" in text})


def write_file(path, content, cross_profile=False):
    """Writes `content` to a file of the workspace (always overwrites). Field: "status"."""
    text = _call("write_file", _args(path=path, content=content))
    return _Result(text, {"status": "ok", "message": text})


def patch(path=None, old_string=None, new_string=None, replace_all=False, mode="replace",
          patch=None, cross_profile=False):
    """Find-and-replace (mode="replace") or a V4A multi-file patch (mode="patch").

    Fields: "status", "message" (it holds the unified diff).
    """
    if mode == "patch" or (patch is not None and path is None):
        text = _call("patch_file", _args(patch=patch))
    else:
        text = _call("patch_file", _args(
            path=path, old_string=old_string, new_string=new_string,
            replace_all=True if replace_all else None))
    return _Result(text, {"status": "ok", "message": text})


def patch_file(path, old_string, new_string, replace_all=False):
    """Replaces `old_string` with `new_string` (one occurrence; every one with `replace_all`)."""
    return _call("patch_file", _args(
        path=path, old_string=old_string, new_string=new_string,
        replace_all=True if replace_all else None))


def search_files(pattern, path=None, target="content", file_glob=None, limit=50, offset=0,
                 output_mode="content", context=0, order="discovery"):
    """Search file contents (regular expression) or, with target="files", file names (glob).

    Field "matches": for content, a list of {"path", "line", "content"} (and "context": True for
    context lines); for files / files_only, a list of paths.
    """
    text = _call("search_files", _args(
        pattern=pattern, path=path,
        target=None if target == "content" else target,
        file_glob=file_glob,
        limit=None if limit == 50 else limit,
        offset=offset or None,
        order=None if order == "discovery" else order,
        output_mode=None if output_mode == "content" else output_mode,
        context=context or None))
    matches = []
    # Matching lines come under the path of their file, written once on its own line.
    name = None
    for row in text.split("\n"):
        # The notes are between brackets; a path may start with one (`[id].tsx`).
        if not row or (row.startswith("[") and row.endswith("]")) or row == "no matches":
            continue
        if target == "files" or output_mode == "files_only":
            matches.append(row)
            continue
        if output_mode == "count":
            name, _, n = row.rpartition(": ")
            if n.isdigit():
                matches.append({"path": name, "count": int(n)})
            continue
        m = _MATCH_RE.match(row)
        if not m or name is None:
            name = row
        else:
            item = {"path": name, "line": int(m.group("line")), "content": m.group("text")}
            if m.group("sep") == "-":
                item["context"] = True
            matches.append(item)
    return _Result(text, {"matches": matches, "total_count": len(matches)})


def terminal(command, timeout=None, workdir=None):
    """Runs a shell command (foreground). Fields: "output", "exit_code"."""
    text = _call("shell_exec", _args(command=command, timeout=timeout, workdir=workdir))
    m = _EXIT_RE.search(text)
    code = int(m.group(1)) if m else None
    output = text[:m.start()] if m else text
    return _Result(text, {"output": output, "exit_code": code, "error": None})


def shell_exec(command, timeout_s=None):
    """Runs a shell command in the workspace; its output and exit code."""
    return _call("shell_exec", _args(command=command, timeout_s=timeout_s))


def web_search(query, limit=5, max_results=None):
    """Web search results. Field "data": {"web": [{"url", "title", "description"}]}."""
    text = _call("web_search", _args(query=query, max_results=max_results or limit))
    web = []
    try:
        parsed = json.loads(text)
        for r in parsed.get("results", []) if isinstance(parsed, dict) else []:
            web.append({"url": r.get("url"), "title": r.get("title"),
                        "description": r.get("content", r.get("description", ""))})
    except ValueError:
        pass
    return _Result(text, {"success": True, "data": {"web": web}})


def web_extract(urls, char_limit=None):
    """Page text of each URL. Field "results": [{"url", "title", "content", "error"}]."""
    if isinstance(urls, str):
        urls = [urls]
    text = _call("web_extract", _args(urls=list(urls), char_limit=char_limit))
    results = []
    try:
        parsed = json.loads(text)
        results = parsed.get("results", []) if isinstance(parsed, dict) else []
    except ValueError:
        pass
    return _Result(text, {"results": results})


def web_fetch(url):
    """Text of a web page (GET only)."""
    return _call("web_fetch", _args(url=url))


def mcp_call(name, **args):
    """Calls an MCP tool of the session by its full name (`mcp__<server>__<tool>`, see
    `tool_search`); the arguments are the tool's. Returns its text; raises ToolError when Code
    Mode is off, the tool is unknown, refused or failed."""
    if not isinstance(name, str) or not name.startswith("mcp__"):
        raise ToolError("mcp_call: the name must be `mcp__<server>__<tool>`")
    return _call(name, args)


def json_parse(text):
    """Parses JSON tolerant of control characters and a UTF-8 BOM."""
    if isinstance(text, str) and text.startswith("\ufeff"):
        text = text[1:]
    return json.loads(text, strict=False)


def shell_quote(s):
    """Shell-escapes a string for safe use inside a command."""
    return shlex.quote(s)


def retry(fn, max_attempts=3, delay=2):
    """Calls `fn` up to `max_attempts` times with exponential backoff; raises the last error."""
    last = None
    for attempt in range(max_attempts):
        try:
            return fn()
        except Exception as e:  # noqa: BLE001
            last = e
            if attempt < max_attempts - 1:
                time.sleep(delay * (2 ** attempt))
    raise last
