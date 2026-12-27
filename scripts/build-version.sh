#!/usr/bin/env bash
# Affiche la version d'une compilation faite hors release : `1.18.0-dev+4c56139`, soit la dernière version stable que ce
# commit contient, puis le commit. Lu par crates/server/build.rs, et par les scripts Docker (leur contexte n'a pas de .git).
# Sort en erreur sans git ou sans tag (copie partielle) : l'appelant garde alors le numéro de Cargo.toml.
#
# Usage : scripts/build-version.sh
set -euo pipefail
SHA=$(git rev-parse --short=7 HEAD)
# Un tag porte un commit « release: » absent des branches : une version est contenue si rien d'autre ne manque à HEAD.
for t in $(git tag -l 'v*' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' | LC_ALL=C sort -rV); do
    [ "$(git rev-list --no-merges --count "HEAD..$t")" -le 1 ] || continue
    echo "${t#v}-dev+$SHA"
    exit 0
done
echo "build-version: aucun tag vX.Y.Z dans l'historique de ce commit" >&2
exit 1
