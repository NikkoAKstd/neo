#!/usr/bin/env python3
"""Génère crates/core/src/model_table.rs depuis upstream/hermes-agent/agent/model_metadata.py.

Seule la table DEFAULT_CONTEXT_LENGTHS (fenêtres de contexte par famille de modèles) est reprise : elle
est lue par `ast` (rien n'est importé ni exécuté). Les clés sont passées en minuscules et triées par
longueur décroissante (ordre de l'upstream pour les égalités), ce qui fait de la recherche « la clé la
plus longue qui apparaît dans l'identifiant » un simple parcours.

Usage : gen.py            écrit le fichier
        gen.py --check    échoue si le fichier committé n'est pas à jour
"""
import ast
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SRC = os.path.join(ROOT, "upstream/hermes-agent/agent/model_metadata.py")
OUT = os.path.join(ROOT, "crates/core/src/model_table.rs")


def load():
    tree = ast.parse(open(SRC, encoding="utf-8").read())
    found = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            name = node.targets[0].id
            if name in ("DEFAULT_CONTEXT_LENGTHS", "MINIMUM_CONTEXT_LENGTH"):
                found[name] = ast.literal_eval(node.value)
    return found["DEFAULT_CONTEXT_LENGTHS"], found["MINIMUM_CONTEXT_LENGTH"]


def render():
    table, minimum = load()
    rows = []
    for i, (k, v) in enumerate(table.items()):
        rows.append((k.lower(), int(v), i))
    seen = {}
    for k, v, _ in rows:
        if k in seen and seen[k] != v:
            raise SystemExit(f"clé en double avec deux valeurs : {k}")
        seen[k] = v
    rows = sorted({k: (k, v, i) for k, v, i in rows}.values(), key=lambda r: (-len(r[0]), r[2]))
    out = [
        "// @generated par scripts/model-table/gen.py depuis upstream/hermes-agent/agent/model_metadata.py",
        "// (DEFAULT_CONTEXT_LENGTHS). Ne pas modifier à la main : relancer le script.",
        "",
        "/// Plancher de contexte de l'upstream (`MINIMUM_CONTEXT_LENGTH`) : les seuils de compression ne descendent",
        "/// pas dessous (sauf fenêtres plus petites, voir `context::threshold_tokens`).",
        f"pub const MINIMUM_CONTEXT_LENGTH: u64 = {minimum};",
        "",
        "/// `(clé en minuscules, fenêtre de contexte)`, la clé la plus longue d'abord.",
        "pub const CONTEXT_TABLE: &[(&str, u64)] = &[",
    ]
    for k, v, _ in rows:
        out.append(f'    ("{k}", {v}),')
    out.append("];")
    out.append("")
    return "\n".join(out)


if __name__ == "__main__":
    text = render()
    if "--check" in sys.argv:
        cur = open(OUT, encoding="utf-8").read() if os.path.exists(OUT) else ""
        if cur != text:
            sys.exit("model_table.rs n'est pas à jour : lancer scripts/model-table/gen.py")
        print("model_table.rs à jour")
    else:
        open(OUT, "w", encoding="utf-8").write(text)
        print(f"{OUT} écrit")
