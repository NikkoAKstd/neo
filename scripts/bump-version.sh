#!/usr/bin/env bash
# Change la version du workspace (Cargo.toml + Cargo.lock) : à committer DANS la PR qui doit produire une release.
# Au merge sur main, le workflow Release publie vX.Y.Z si ce tag n'existe pas encore.
#
# Usage : scripts/bump-version.sh patch|minor|major|X.Y.Z
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
die() { printf 'bump-version: %s\n' "$*" >&2; exit 1; }
CUR=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p;}' Cargo.toml | head -n1)
printf '%s' "$CUR" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "version actuelle illisible : $CUR"
IFS=. read -r MA MI PA <<<"$CUR"
case ${1:-} in
    patch) NEW=$MA.$MI.$((PA + 1)) ;;
    minor) NEW=$MA.$((MI + 1)).0 ;;
    major) NEW=$((MA + 1)).0.0 ;;
    [0-9]*.[0-9]*.[0-9]*) NEW=$1 ;;
    *) die "usage : scripts/bump-version.sh patch|minor|major|X.Y.Z" ;;
esac
printf '%s' "$NEW" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "version invalide : $NEW"
[ "$NEW" != "$CUR" ] || die "déjà en $CUR"
# Seule la version du workspace change (la première ligne `version = ` de [workspace.package]).
sed -i.bak "/^\[workspace.package\]/,/^\[/{s/^version = \"$CUR\"/version = \"$NEW\"/;}" Cargo.toml && rm -f Cargo.toml.bak
# Les dépendances internes (`version = "…", path = "../…"`) suivent : sinon une version mineure ou
# majeure ne satisfait plus leur exigence et rien ne compile.
for f in crates/*/Cargo.toml; do
    sed -i.bak -E "s/(neo-[a-z-]+ = \{ version = \")[0-9]+\.[0-9]+\.[0-9]+(\", path = \"\.\.\/)/\1$NEW\2/" "$f" && rm -f "$f.bak"
done
# L'extension VS Code porte la même version.
E=editors/vscode
if [ -f $E/package.json ]; then
    for f in $E/package.json $E/package-lock.json; do
        sed -i.bak "1,12s/^\( *\"version\": \)\"$CUR\"/\1\"$NEW\"/" "$f" && rm -f "$f.bak"
    done
fi
# Cargo.lock : les crates du workspace suivent, sans toucher aux dépendances.
cargo update --workspace --offline >/dev/null 2>&1 || cargo update --workspace >/dev/null
echo "$CUR -> $NEW (Cargo.toml, Cargo.lock, extension VS Code) : committez, puis la PR produira la release v$NEW au merge."
