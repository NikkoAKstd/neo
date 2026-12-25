#!/usr/bin/env python3
"""Génère crates/core/src/vision_table.rs : les modèles qui ne lisent pas les images.

Source : https://models.dev/api.json (données ouvertes, licence MIT), lue une fois ICI, jamais par le serveur. Elle
sert à dire tout de suite pourquoi l'agent ne peut pas regarder un écran, au lieu de laisser le provider refuser.
Seuls les modèles qui savent appeler des outils y sont ; la parole de l'éditeur l'emporte, sinon il faut
deux services d'accord et aucun d'avis contraire.

Usage : gen_vision.py [api.json]   (sans argument, le catalogue est téléchargé)
"""
import collections
import datetime
import os

from gen_efforts import ID, MAKERS, ROOT, bare, load

OUT = os.path.join(ROOT, "crates/core/src/vision_table.rs")


def main():
    votes, word = collections.defaultdict(collections.Counter), {}
    for name, p in load().items():
        for mid, m in (p.get("models") or {}).items():
            inputs = (m.get("modalities") or {}).get("input")
            key = bare(mid.lower())
            if not inputs or not m.get("tool_call") or not ID.match(key):
                continue
            sees = "image" in inputs
            votes[key][sees] += 1
            if name in MAKERS:
                word[key] = sees
    # Se tromper dans ce sens prive quelqu'un de l'outil : il faut l'éditeur, ou deux services et aucun avis contraire.
    blind = sorted(k for k, v in votes.items() if not word.get(k, v[True] > 0 or v[False] < 2))
    with open(OUT, "w", encoding="utf-8") as f:
        f.write(
            "//! GÉNÉRÉ par scripts/model-table/gen_vision.py (%s) : ne pas modifier à la main.\n"
            "//! Source : models.dev (licence MIT). Les modèles, sans organisation, qui ne lisent pas les images.\n\n"
            "#[rustfmt::skip]\npub(crate) const BLIND: &str = \"%s\";\n"
            % (datetime.date.today().isoformat(), " ".join(blind))
        )
    print("%d modèles sans vision sur %d" % (len(blind), len(votes)))


if __name__ == "__main__":
    main()
