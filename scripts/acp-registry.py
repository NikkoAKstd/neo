#!/usr/bin/env python3
"""Fiche de neo pour le registre ACP (https://github.com/agentclientprotocol/registry).

    scripts/acp-registry.py DOSSIER [--tag vX.Y.Z] [--repo proprietaire/nom] [--out dist/acp-registry]

DOSSIER contient les archives d'une release et leurs `.sha256` (`dist/` après scripts/package-release*.sh, ou
`gh release download`). Écrit `neo/agent.json` et `neo/icon.svg`, prêts à copier dans un fork du registre.
Rien n'est envoyé : le registre se met à jour par une pull request que VOUS ouvrez, et il demande que le dépôt et
les archives soient publics. Bibliothèque standard seulement.
"""

import argparse
import json
import re
import sys
from pathlib import Path

PLATFORMS = {
    "aarch64-macos": "darwin-aarch64",
    "x86_64-macos": "darwin-x86_64",
    "x86_64-linux": "linux-x86_64",
    "aarch64-linux": "linux-aarch64",
}
ROOT = Path(__file__).resolve().parent.parent


def icon() -> str:
    """Le signe de neo, d'une seule couleur : celle du thème de l'éditeur."""
    svg = (ROOT / "docs/brand/signe-light.svg").read_text(encoding="utf-8")
    svg = re.sub(r'fill="#[0-9a-fA-F]+"', 'fill="currentColor"', svg)
    return svg.replace("<svg ", '<svg width="16" height="16" ', 1).rstrip() + "\n"


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("archives", type=Path)
    p.add_argument("--tag")
    p.add_argument("--repo", default="NikkoAKstd/neo")
    p.add_argument("--out", type=Path, default=ROOT / "dist/acp-registry")
    a = p.parse_args()
    version = re.search(r'^version = "([0-9.]+)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.M)
    tag = a.tag or f"v{version[1]}"
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        print(f"étiquette inattendue : {tag} (vX.Y.Z)", file=sys.stderr)
        return 1
    site = f"https://github.com/{a.repo}"
    binary = {}
    for f in sorted(a.archives.glob("neo-*.tar.gz")):
        m = re.fullmatch(r"neo-(.+)-((?:aarch64|x86_64)-(?:macos|linux))\.tar\.gz", f.name)
        if not m or m[1] != tag:
            continue
        digest = f.with_name(f.name + ".sha256").read_text(encoding="utf-8").split()[0].lower()
        if not re.fullmatch(r"[0-9a-f]{64}", digest):
            print(f"somme de contrôle illisible : {f.name}.sha256", file=sys.stderr)
            return 1
        binary[PLATFORMS[m[2]]] = {
            "archive": f"{site}/releases/download/{tag}/{f.name}",
            "sha256": digest,
            "cmd": "./bin/neo",
            "args": ["acp"],
        }
    if not binary:
        print(f"aucune archive neo-{tag}-*.tar.gz dans {a.archives}", file=sys.stderr)
        return 1
    entry = {
        "id": "neo",
        "name": "Neo",
        "version": tag[1:],
        "description": "Self-hosted agent for any model: edits, commands and plans under your approval",
        "repository": site,
        "website": site,
        "authors": ["NikkoAKstd"],
        "license": "MIT",
        "license_url": f"{site}/blob/main/LICENSE",
        "distribution": {"binary": binary},
    }
    out = a.out / "neo"
    out.mkdir(parents=True, exist_ok=True)
    (out / "agent.json").write_text(json.dumps(entry, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    (out / "icon.svg").write_text(icon(), encoding="utf-8")
    print(f"{out} : {tag}, {', '.join(sorted(binary))}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
