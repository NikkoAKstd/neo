#!/usr/bin/env python3
"""Génère crates/core/src/price_table.rs : les prix indicatifs (dollars par million de tokens) des modèles.

Source : le catalogue public d'OpenRouter (https://openrouter.ai/api/v1/models), lu une fois ICI, jamais par le
serveur (qui ne fait aucune requête de découverte). Seuls les modèles à prix d'entrée ET de sortie non nuls sont
gardés ; les variantes (`:free`, `:nitro`...) sont écartées ; la clé est l'identifiant sans organisation, en
minuscules. Ce sont des prix de revente : ils servent d'estimation quand `config.yaml` ne déclare pas
`price_input` / `price_output` (qui l'emportent toujours).

Usage : gen_prices.py [catalogue.json]   (sans argument, le catalogue est téléchargé)
"""
import datetime
import json
import os
import sys
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "crates/core/src/price_table.rs")


def load():
    if len(sys.argv) > 1:
        return json.load(open(sys.argv[1], encoding="utf-8"))["data"]
    with urllib.request.urlopen("https://openrouter.ai/api/v1/models", timeout=30) as r:
        return json.load(r)["data"]


def main():
    rows = {}
    for m in load():
        mid = m.get("id", "")
        if ":" in mid or "/" not in mid:
            continue
        p = m.get("pricing") or {}
        try:
            pi, po = float(p["prompt"]) * 1e6, float(p["completion"]) * 1e6
        except (KeyError, TypeError, ValueError):
            continue
        if pi <= 0 or po <= 0:
            continue
        key = mid.split("/", 1)[1].lower()
        rows.setdefault(key, (round(pi, 4), round(po, 4)))
    out = [
        "//! GÉNÉRÉ par scripts/model-table/gen_prices.py (%s) : ne pas modifier à la main." % datetime.date.today().isoformat(),
        "//!",
        "//! Prix indicatifs en dollars par million de tokens `(modèle, entrée, sortie)`, triés par clé, tirés du",
        "//! catalogue public d'OpenRouter. Un prix déclaré dans `config.yaml` l'emporte toujours.",
        "",
        "pub const PRICE_TABLE: &[(&str, f64, f64)] = &[",
    ]
    for k in sorted(rows):
        pi, po = rows[k]
        out.append('    ("%s", %r, %r),' % (k.replace("\\", "\\\\").replace('"', '\\"'), pi, po))
    out.append("];")
    open(OUT, "w", encoding="utf-8").write("\n".join(out) + "\n")
    print("%d modèles -> %s" % (len(rows), OUT))


main()
