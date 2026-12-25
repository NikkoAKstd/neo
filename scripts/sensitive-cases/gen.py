#!/usr/bin/env python3
"""Génère crates/tools/tests/host_roots_cases.rs depuis les tests d'upstream.

Usage : python3 scripts/sensitive-cases/gen.py  (depuis la racine du dépôt ; upstream/ cloné par
scripts/sync-upstream.sh). Lit avec `ast` (sans exécuter) :
  - test_web_server_files.py   : test_home_credential_stores_hidden_and_unreadable (`stores`),
                                 test_other_credential_store_basenames_blocked (noms),
                                 test_sensitive_env_files_hidden_from_listing (.env*),
                                 test_credential_dir_trees_blocked_on_subdir_descent (dossiers)
  - test_web_server_fs.py      : test_fs_readers_reject_sensitive_paths (`relative`)
  - test_web_server_fs_write_guard.py : test_write_text_refuses_the_files_read_text_refuses (`relative`)
Les noms propres au dossier d'état d'hermes-agent (HERMES_ONLY) ne sont pas repris : ils sortent
en `GAPS`.
"""
import ast
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TESTS = os.path.join(ROOT, "upstream", "hermes-agent", "tests", "hermes_cli")

# Fichiers et dossiers du dossier d'état d'hermes-agent (HERMES_HOME) : pas un layout d'ici.
HERMES_ONLY = {
    "auth.json", "auth.lock", "credentials", "config.yaml", ".anthropic_oauth.json",
    "google_token.json", "google_client_secret.json", "google_oauth_pending.json",
    "google_oauth.json", "webhook_subscriptions.json", "bws_cache.json", "bws_cache.enc.json",
    "op_cache.json", "photon-sidecar.json", "mcp-tokens/github.json", "pairing/device-abc",
}


def func(tree, name):
    for n in ast.walk(tree):
        if isinstance(n, ast.FunctionDef) and n.name == name:
            return n
    sys.exit(f"fonction introuvable : {name}")


def strings(node):
    return [c.value for c in ast.walk(node) if isinstance(c, ast.Constant) and isinstance(c.value, str)]


def load(fname):
    with open(os.path.join(TESTS, fname), encoding="utf-8") as f:
        return ast.parse(f.read())


def assigned_list(fn, var):
    for n in ast.walk(fn):
        if isinstance(n, ast.Assign) and any(isinstance(t, ast.Name) and t.id == var for t in n.targets):
            return strings(n.value)
    sys.exit(f"variable introuvable : {var}")


def for_tuple(fn):
    for n in ast.walk(fn):
        if isinstance(n, ast.For) and isinstance(n.iter, ast.Tuple):
            return strings(n.iter)
    sys.exit("boucle introuvable")


def parametrize(fn, argname):
    for d in fn.decorator_list:
        if isinstance(d, ast.Call) and d.args and isinstance(d.args[0], ast.Constant) and d.args[0].value == argname:
            return strings(d.args[1])
    sys.exit(f"parametrize introuvable : {argname}")


def env_names(fn):
    # `root / ".env"`, `root / ".env.local"`, `root / ".env.prod"` : chaînes qui commencent par .env
    return [s for s in strings(fn) if s.startswith(".env")]


files = load("test_web_server_files.py")
fs_ = load("test_web_server_fs.py")
guard = load("test_web_server_fs_write_guard.py")

cases = []  # (origine, chemin)
for p in assigned_list(func(files, "test_home_credential_stores_hidden_and_unreadable"), "stores"):
    cases.append(("files::test_home_credential_stores_hidden_and_unreadable", p))
for p in for_tuple(func(files, "test_other_credential_store_basenames_blocked")):
    cases.append(("files::test_other_credential_store_basenames_blocked", p))
for p in sorted(set(env_names(func(files, "test_sensitive_env_files_hidden_from_listing")))):
    cases.append(("files::test_sensitive_env_files_hidden_from_listing", p))
for p in parametrize(func(fs_, "test_fs_readers_reject_sensitive_paths"), "relative"):
    cases.append(("fs::test_fs_readers_reject_sensitive_paths", p))
for p in parametrize(func(guard, "test_write_text_refuses_the_files_read_text_refuses"), "relative"):
    cases.append(("fs_write_guard::test_write_text_refuses_the_files_read_text_refuses", p))
# Le test des arbres de dossiers (mcp-tokens/, pairing/) : propres à HERMES_HOME.
for p in ("mcp-tokens/github.json", "pairing/device-abc"):
    cases.append(("files::test_credential_dir_trees_blocked_on_subdir_descent", p))

seen = set()
ported, gaps = [], []
for origin, path in cases:
    if path in seen:
        continue
    seen.add(path)
    (gaps if path in HERMES_ONLY else ported).append((origin, path))


def rs(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


out = [
    "// GÉNÉRÉ par scripts/sensitive-cases/gen.py depuis upstream/hermes-agent/tests/hermes_cli/ : ne pas éditer.",
    "// (origine, chemin relatif)",
    "",
    "/// Chemins que la liste de refus doit refuser (cas upstream repris).",
    "pub const PORTED: &[(&str, &str)] = &[",
]
out += [f"    ({rs(o)}, {rs(p)})," for o, p in ported]
out += ["];", "", "/// Cas upstream propres au dossier d'état d'hermes-agent : écarts assumés, non repris.",
        "pub const GAPS: &[(&str, &str)] = &["]
out += [f"    ({rs(o)}, {rs(p)})," for o, p in gaps]
out += ["];", ""]
dest = os.path.join(ROOT, "crates", "tools", "tests", "host_roots_cases.rs")
with open(dest, "w", encoding="utf-8") as f:
    f.write("\n".join(out))
print(f"{len(ported)} cas repris, {len(gaps)} écarts -> {os.path.relpath(dest, ROOT)}")
