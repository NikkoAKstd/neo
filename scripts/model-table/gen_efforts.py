#!/usr/bin/env python3
"""Génère crates/core/src/effort_table.rs : les niveaux d'effort que chaque modèle accepte.

Source : https://models.dev/api.json (données ouvertes, licence MIT), lue une fois ICI, jamais par le serveur (qui ne
fait aucune requête de découverte chez un tiers). Elle sert quand le provider ne publie pas ses niveaux lui-même.

Deux tables : les niveaux d'un modèle (identifiant sans organisation, en minuscules), et les exceptions d'un
service, par nom d'hôte (`api` de models.dev), quand il n'accepte pas les mêmes ; une exception vide dit
« inconnu chez lui ». Les niveaux d'un modèle sont ceux que donne son éditeur, sinon ceux de la majorité des services.

Usage : gen_efforts.py [api.json]   (sans argument, le catalogue est téléchargé)
"""
import collections
import datetime
import json
import os
import re
import sys
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
OUT = os.path.join(ROOT, "crates/core/src/effort_table.rs")
LADDER = ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
# Les éditeurs qui servent leurs propres modèles : leur parole l'emporte.
MAKERS = [
    "openai", "anthropic", "google", "deepseek", "alibaba", "xai", "mistral", "moonshotai", "zai", "minimax",
    "cohere", "xiaomi", "stepfun", "tencent-tokenhub", "nvidia", "perplexity",
]
# L'adresse des services dont models.dev ne la donne pas (leur bibliothèque la connaît), et le harnais Copilot.
HOSTS = {
    "openai": "api.openai.com",
    "anthropic": "api.anthropic.com",
    "google": "generativelanguage.googleapis.com",
    "xai": "api.x.ai",
    "mistral": "api.mistral.ai",
    "groq": "api.groq.com",
    "cerebras": "api.cerebras.ai",
    "togetherai": "api.together.xyz",
    "deepinfra": "api.deepinfra.com",
    "cohere": "api.cohere.com",
    "perplexity": "api.perplexity.ai",
    "github-copilot": "github-copilot",
}
# OpenRouter publie ses niveaux, lus en direct.
SKIP = {"openrouter"}
ID = re.compile(r"^[a-z0-9][a-z0-9._:@/+-]*$")


def load():
    if len(sys.argv) > 1:
        return json.load(open(sys.argv[1], encoding="utf-8"))
    req = urllib.request.Request("https://models.dev/api.json", headers={"user-agent": "neo-model-table"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)


def levels(model):
    for o in model.get("reasoning_options") or []:
        if o.get("type") == "effort":
            return " ".join(l for l in LADDER if l in (o.get("values") or []))
    return ""


def bare(model_id):
    return model_id.rsplit("/", 1)[-1]


def group(rows):
    """{modèle: niveaux} -> [(niveaux, "modèle modèle…")], trié : un petit diff à chaque mise à jour."""
    by = collections.defaultdict(list)
    for m, l in rows.items():
        by[l].append(m)
    return [(l, " ".join(sorted(ms))) for l, ms in sorted(by.items())]


def main():
    data = load()
    served = {}
    for name, p in data.items():
        if name in SKIP:
            continue
        rows = {k.lower(): levels(m) for k, m in p["models"].items() if ID.match(k.lower())}
        host = HOSTS.get(name) or urllib.parse.urlsplit(p.get("api") or "").hostname or ""
        if host in ("127.0.0.1", "localhost") or "$" in host or "{" in host:
            host = ""
        served[name] = (host, rows)

    votes = collections.defaultdict(collections.Counter)
    for _, rows in served.values():
        for k, l in rows.items():
            if l:
                votes[bare(k)][l] += 1
    general = {m: min(c.items(), key=lambda x: (-x[1], x[0]))[0] for m, c in votes.items()}
    for name in reversed(MAKERS):
        for k, l in served.get(name, ("", {}))[1].items():
            if l:
                general[bare(k)] = l

    hosts = collections.defaultdict(dict)
    clash = collections.defaultdict(set)
    for host, rows in served.values():
        if not host:
            continue
        for k, l in rows.items():
            if k in hosts[host] and hosts[host][k] != l:
                clash[host].add(k)
            hosts[host][k] = l
    except_ = {}
    for host, rows in hosts.items():
        # Deux offres d'un même hôte qui se contredisent : la table générale décide.
        diff = {k: l for k, l in rows.items() if k not in clash[host] and general.get(bare(k), "") != l}
        if diff:
            except_[host] = group(diff)

    out = [
        "//! GÉNÉRÉ par scripts/model-table/gen_efforts.py (%s) : ne pas modifier à la main." % datetime.date.today().isoformat(),
        "//! Niveaux d'effort des modèles, d'après models.dev (licence MIT, https://models.dev) : `(niveaux, modèles)`,",
        "//! chacun séparé par des espaces.",
        "",
        "/// Les niveaux d'un modèle, par identifiant sans organisation.",
        "#[rustfmt::skip]",
        "pub(crate) const EFFORTS: &[(&str, &str)] = &[",
        *('    ("%s", "%s"),' % row for row in group(general)),
        "];",
        "",
        "/// Les exceptions d'un service, par nom d'hôte ; niveaux vides : inconnus chez lui.",
        "#[rustfmt::skip]",
        "#[allow(clippy::type_complexity)]",
        "pub(crate) const HOST_EFFORTS: &[(&str, &[(&str, &str)])] = &[",
    ]
    for host in sorted(except_):
        out.append('    ("%s", &[' % host)
        out += ['        ("%s", "%s"),' % row for row in except_[host]]
        out.append("    ]),")
    out.append("];")
    open(OUT, "w", encoding="utf-8").write("\n".join(out) + "\n")
    print("%d modèles, %d services avec des exceptions" % (len(general), len(except_)))


if __name__ == "__main__":
    main()
