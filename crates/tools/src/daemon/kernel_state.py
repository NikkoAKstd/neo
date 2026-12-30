"""State of `execute_code` between calls (a snapshot, not a resident process).

Every call is a fresh, confined interpreter that is gone when the call ends: nothing keeps
running between calls, no memory stays allocated, no thread or socket survives. What survives
is what can be SAVED at the end of a call and restored at the start of the next:

  * the variables that pickle (numbers, text, lists, dicts, sets, dataclass-like plain objects);
  * the modules that were imported (re-imported by name);
  * the functions and classes DEFINED at the top level (their source is re-run, no pickling);

Not kept (and said at the end of the call): open files, sockets, threads, generators, and
anything that does not pickle. `reset=true` forgets everything first.

The snapshot is a file in the session's own workspace, sealed with an HMAC whose key only the
tool daemon has (it is sent with the call and kept in the daemon's memory): a file written by any
other means (for example by `write_file`) is NOT trusted, so planting a pickle there cannot make
a later call run code the person never saw. A seal that does not match means "no state".
"""

import ast
import hashlib
import hmac
import os
import pickle

MAX_STATE_BYTES = 8 * 1024 * 1024
MAX_DEFS_BYTES = 256 * 1024
_SKIP = ("__", "_neo")


def _path(home):
    return os.path.join(home, ".neo-kernel", "state.bin")


def _mac(key, data):
    return hmac.new(key, data, hashlib.sha256).digest()


def load(g, home, key, say):
    """Restores the saved state into the namespace `g`. `say` prints a note."""
    try:
        with open(_path(home), "rb") as f:
            raw = f.read(MAX_STATE_BYTES + 64)
    except OSError:
        return
    if len(raw) < 33 or not hmac.compare_digest(raw[:32], _mac(key, raw[32:])):
        say("[the saved state was not valid and was ignored]")
        return
    try:
        state = pickle.loads(raw[32:])
    except Exception:
        say("[the saved state could not be read and was ignored]")
        return
    import importlib

    for name, mod in state.get("modules", {}).items():
        try:
            g[name] = importlib.import_module(mod)
        except Exception:
            pass
    for src in state.get("defs", {}).values():
        try:
            exec(compile(src, "<state>", "exec"), g)
        except Exception:
            pass
    g.update(state.get("vars", {}))


def _defs_of(source, g):
    """Top-level defs, classes and imports of the script: name (or text) -> source."""
    out = {}
    try:
        tree = ast.parse(source)
    except SyntaxError:
        return out
    lines = source.splitlines()
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            first = min([node.lineno] + [d.lineno for d in node.decorator_list])
            out[node.name] = "\n".join(lines[first - 1 : node.end_lineno])
        elif isinstance(node, (ast.Import, ast.ImportFrom)):
            # The statement alone: what follows it on its line (`import a; go()`) is not to run again.
            text = ast.get_source_segment(source, node)
            out["import:" + text] = text
    return out


def save(g, home, key, source, previous_defs, say):
    """Saves the state of `g` after a call. `previous_defs`: the defs already saved."""
    import types

    variables, modules, dropped = {}, {}, []
    for name, value in list(g.items()):
        if name.startswith(_SKIP) or name in ("neo_tools",):
            continue
        if isinstance(value, types.ModuleType):
            modules[name] = value.__name__
        elif isinstance(value, (types.FunctionType, type)):
            continue  # kept through their source
        else:
            try:
                pickle.dumps(value)
                variables[name] = value
            except Exception:
                dropped.append(name)
    defs = dict(previous_defs)
    defs.update(_defs_of(source, g))
    # Only defs that still exist (a deleted function is forgotten).
    defs = {k: v for k, v in defs.items() if k.startswith("import:") or k in g}
    if sum(len(v) for v in defs.values()) > MAX_DEFS_BYTES:
        say("[state not saved: the functions and classes are too large]")
        return defs
    data = pickle.dumps({"vars": variables, "modules": modules, "defs": defs}, protocol=4)
    if len(data) > MAX_STATE_BYTES:
        say("[state not saved: the variables are larger than %d MiB]" % (MAX_STATE_BYTES >> 20))
        return defs
    path = _path(home)
    try:
        os.makedirs(os.path.dirname(path), mode=0o700, exist_ok=True)
        tmp = path + ".tmp"
        with open(tmp, "wb") as f:
            f.write(_mac(key, data) + data)
        os.replace(tmp, path)
    except OSError:
        say("[state not saved: the workspace is not writable or full]")
        return defs
    note = "[state kept: %d variable(s), %d module(s), %d function(s) or class(es)" % (
        len(variables),
        len(modules),
        sum(1 for k in defs if not k.startswith("import:")),
    )
    if dropped:
        note += "; not kept (cannot be saved): " + ", ".join(sorted(dropped)[:10])
    say(note + "]")
    return defs


def forget(home):
    try:
        os.remove(_path(home))
    except OSError:
        pass


def previous_defs(home, key):
    """The defs of the saved state (for the next save), or {} when there is none or it is not ours."""
    try:
        with open(_path(home), "rb") as f:
            raw = f.read(MAX_STATE_BYTES + 64)
        if len(raw) >= 33 and hmac.compare_digest(raw[:32], _mac(key, raw[32:])):
            return pickle.loads(raw[32:]).get("defs", {})
    except Exception:
        pass
    return {}
