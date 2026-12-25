#!/usr/bin/env python3
"""Génère crates/core/src/score_table.rs : l'indice d'intelligence d'Artificial Analysis par modèle.

Repli du classement par capacité (le serveur lit l'API lui-même quand `model_ranking.api_key_env` est réglé).
Source : GET https://artificialanalysis.ai/api/v2/language/models/free (palier gratuit, en-tête `x-api-key`,
100 requêtes par 24 h). Attribution obligatoire : « Artificial Analysis » (affichée sous les listes triées).

Usage : ARTIFICIAL_ANALYSIS_API_KEY=... gen_scores.py
"""
import datetime
import json
import os
import sys
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "crates/core/src/score_table.rs")
URL = "https://artificialanalysis.ai/api/v2/language/models/free"


def pages(key):
    page = 1
    while True:
        req = urllib.request.Request("%s?page=%d" % (URL, page), headers={"x-api-key": key})
        with urllib.request.urlopen(req, timeout=30) as r:
            doc = json.load(r)
        yield from doc.get("data", [])
        if not doc.get("pagination", {}).get("has_more"):
            return
        page += 1


def main():
    key = os.environ.get("ARTIFICIAL_ANALYSIS_API_KEY")
    if not key:
        sys.exit("ARTIFICIAL_ANALYSIS_API_KEY manquante")
    rows = {}
    for m in pages(key):
        score = (m.get("evaluations") or {}).get("artificial_analysis_intelligence_index")
        slug = m.get("slug")
        if slug and isinstance(score, (int, float)):
            rows[slug.lower()] = max(rows.get(slug.lower(), 0), round(float(score), 1))
    out = [
        "//! GÉNÉRÉ par scripts/model-table/gen_scores.py (%s) : ne pas modifier à la main." % datetime.date.today().isoformat(),
        "//!",
        "//! Repli du classement par capacité : `(modèle, indice d'intelligence 0..100)` d'Artificial Analysis.",
        "",
        "pub const SCORE_TABLE: &[(&str, f64)] = &[",
    ]
    for k in sorted(rows):
        out.append('    ("%s", %r),' % (k.replace("\\", "\\\\").replace('"', '\\"'), rows[k]))
    out.append("];")
    open(OUT, "w", encoding="utf-8").write("\n".join(out) + "\n")
    print("%d modèles -> %s" % (len(rows), OUT))


main()
