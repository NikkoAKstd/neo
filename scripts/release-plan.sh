#!/usr/bin/env bash
# Décide si un push sur main doit produire une release : OUI si la version de [workspace.package] (Cargo.toml) n'a pas
# encore de tag `vX.Y.Z`. Utilisé par .github/workflows/release.yml (job `plan`, quelques secondes) et testable ici.
#
# Usage : scripts/release-plan.sh [--tags-from FICHIER|-]   (défaut : `git ls-remote --tags origin`)
#   Écrit `release=true|false`, `tag=vX.Y.Z`, `version=X.Y.Z` sur la sortie standard (et dans $GITHUB_OUTPUT s'il existe).
#   Code 1 si la version est illisible ou n'est pas X.Y.Z[-suffixe] (jamais de release à partir d'une valeur étrange).
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
TAGS_FROM=
while [ $# -gt 0 ]; do
    case $1 in
        --tags-from) TAGS_FROM=${2:?--tags-from demande un fichier}; shift 2 ;;
        -h | --help) sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "release-plan: argument inconnu : $1" >&2; exit 2 ;;
    esac
done
VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p}' "$ROOT/Cargo.toml" | head -n1)
if ! printf '%s' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'; then
    echo "release-plan: version illisible dans Cargo.toml : '$VERSION'" >&2
    exit 1
fi
TAG=v$VERSION
if [ -z "$TAGS_FROM" ]; then TAGS=$(git -C "$ROOT" ls-remote --tags origin 2>/dev/null || true)
elif [ "$TAGS_FROM" = - ]; then TAGS=$(cat)
else TAGS=$(cat "$TAGS_FROM"); fi
if printf '%s\n' "$TAGS" | grep -Eq "refs/tags/$TAG(\^\{\})?\$"; then RELEASE=false; else RELEASE=true; fi
{
    echo "release=$RELEASE"
    echo "tag=$TAG"
    echo "version=$VERSION"
} | tee -a "${GITHUB_OUTPUT:-/dev/null}"
