#!/usr/bin/env bash
# Écrit une version dans Cargo.toml, Cargo.lock et l'extension VS Code. C'est le workflow Release qui l'appelle, avec le
# numéro calculé par scripts/next-version.sh : rien à lancer dans une PR.
#
# Usage : scripts/bump-version.sh X.Y.Z|X.Y.Z-rc.N
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
die() { printf 'bump-version: %s\n' "$*" >&2; exit 1; }
CUR=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' Cargo.toml | head -n1)
[[ $CUR =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version actuelle illisible : $CUR"
NEW=${1:-}
[[ $NEW =~ ^[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] || die "usage : scripts/bump-version.sh X.Y.Z|X.Y.Z-rc.N"
[ "$NEW" != "$CUR" ] || die "déjà en $CUR"
# Seule la version du workspace change (la première ligne `version = ` de [workspace.package]).
sed -i.bak "/^\[workspace.package\]/,/^\[/{s/^version = \"$CUR\"/version = \"$NEW\"/;}" Cargo.toml && rm -f Cargo.toml.bak
# Ce qui se compile à partir d'ici est une release : les binaires affichent ce numéro tel quel (crates/server/build.rs).
sed -i.bak '/^\[workspace.metadata.neo\]/,/^\[workspace.package\]/{s/^release = false/release = true/;}' Cargo.toml && rm -f Cargo.toml.bak
grep -qx 'release = true' Cargo.toml || die "[workspace.metadata.neo] release est introuvable dans Cargo.toml"
# Les dépendances internes (`version = "…", path = "../…"`) suivent : sinon une version mineure ou
# majeure ne satisfait plus leur exigence et rien ne compile.
for f in crates/*/Cargo.toml; do
    sed -i.bak -E "s/(neo-[a-z-]+ = \{ version = \")[0-9]+\.[0-9]+\.[0-9]+(\", path = \"\.\.\/)/\1$NEW\2/" "$f" && rm -f "$f.bak"
done
# L'extension VS Code porte la même version, sans `-rc.N` : VS Code n'accepte que trois nombres.
E=editors/vscode
if [ -f $E/package.json ]; then
    for f in $E/package.json $E/package-lock.json; do
        sed -i.bak "1,12s/^\( *\"version\": \)\"$CUR\"/\1\"${NEW%%-*}\"/" "$f" && rm -f "$f.bak"
    done
fi
# Cargo.lock : les crates du workspace suivent, sans toucher aux dépendances.
cargo update --workspace --offline >/dev/null 2>&1 || cargo update --workspace >/dev/null
echo "$CUR -> $NEW (Cargo.toml, Cargo.lock, extension VS Code)"
