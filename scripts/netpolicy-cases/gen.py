#!/usr/bin/env python3
"""Génère crates/tools/tests/netpolicy_cases/upstream.json depuis les tests d'upstream.

Usage : python3 scripts/netpolicy-cases/gen.py  (depuis la racine du dépôt ; upstream/ cloné par
scripts/sync-upstream.sh). Lit avec `ast` (sans exécuter) :
  - tests/tools/test_url_safety.py :
      TestIsBlockedIp.test_blocked_ips / test_allowed_ips          -> blocked_ips / allowed_ips
      test_private_and_loopback_targets_blocked, test_ipv4_mapped_metadata_blocked
                                                                   -> resolved_pairs (ip, url)
      test_literal_imds_ips_always_blocked                         -> always_blocked_urls
      test_unusable_urls_blocked                                   -> unusable_urls
  - tests/tools/test_url_safety_authority.py :
      AMBIGUOUS, USERINFO, LEGITIMATE, et les deux listes de TestAlwaysBlockedFloor...
                                                                   -> ambiguous, userinfo,
                                                                      legitimate, floor_refused,
                                                                      floor_unaffected
Le test Rust (crates/tools/tests/netpolicy_upstream.rs) applique chaque cas au filtre d'adresses
et au contrôle d'hôte du proxy ; les écarts sont listés dans le test.
"""
import ast
import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TESTS = os.path.join(ROOT, "upstream", "hermes-agent", "tests", "tools")
OUT = os.path.join(ROOT, "crates", "tools", "tests", "netpolicy_cases", "upstream.json")


def load(name):
    with open(os.path.join(TESTS, name), encoding="utf-8") as f:
        return ast.parse(f.read())


def func(tree, name):
    for n in ast.walk(tree):
        if isinstance(n, ast.FunctionDef) and n.name == name:
            return n
    sys.exit(f"fonction introuvable : {name}")


def parametrize(fn):
    """Valeur littérale du premier argument de @pytest.mark.parametrize(names, values)."""
    for d in fn.decorator_list:
        if isinstance(d, ast.Call) and getattr(d.func, "attr", "") == "parametrize":
            return ast.literal_eval(d.args[1])
    sys.exit(f"pas de parametrize : {fn.name}")


def module_list(tree, var):
    for n in tree.body:
        if isinstance(n, ast.Assign) and any(isinstance(t, ast.Name) and t.id == var for t in n.targets):
            return ast.literal_eval(n.value)
    sys.exit(f"liste introuvable : {var}")


def main():
    safety = load("test_url_safety.py")
    auth = load("test_url_safety_authority.py")
    pairs = [list(p) for p in parametrize(func(safety, "test_private_and_loopback_targets_blocked"))]
    pairs += [list(p) for p in parametrize(func(safety, "test_ipv4_mapped_metadata_blocked"))]
    floor = [
        n for n in ast.walk(auth)
        if isinstance(n, ast.ClassDef) and n.name == "TestAlwaysBlockedFloorRefusesAmbiguousAuthority"
    ][0]
    floor_fns = {f.name: f for f in floor.body if isinstance(f, ast.FunctionDef)}
    cases = {
        "blocked_ips": parametrize(func(safety, "test_blocked_ips")),
        "allowed_ips": parametrize(func(safety, "test_allowed_ips")),
        "resolved_pairs": pairs,
        "always_blocked_urls": parametrize(func(safety, "test_literal_imds_ips_always_blocked")),
        "unusable_urls": parametrize(func(safety, "test_unusable_urls_blocked")),
        "ambiguous": module_list(auth, "AMBIGUOUS"),
        "userinfo": module_list(auth, "USERINFO"),
        "legitimate": module_list(auth, "LEGITIMATE"),
        "floor_refused": parametrize(floor_fns["test_refused"]),
        "floor_unaffected": parametrize(floor_fns["test_unaffected"]),
    }
    # `always_blocked_urls` : la liste d'upstream est de la forme [url, url] (une valeur par cas).
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(cases, f, indent=1, ensure_ascii=False, sort_keys=True)
        f.write("\n")
    for k, v in sorted(cases.items()):
        print(f"{k}: {len(v)}")


if __name__ == "__main__":
    main()
