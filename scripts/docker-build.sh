#!/usr/bin/env bash
# Construit l'image Docker de neo (Dockerfile à la racine).
#
# Usage : scripts/docker-build.sh [--push] [--tag NOM[:ÉTIQUETTE]] [-- options de docker build]
#   Sans --tag : neo:<version de Cargo.toml>, plus neo:latest.
#   --push     pousse les étiquettes construites (il faut être connecté au registre : `docker login`).
#   Plateforme : celle de la machine ; pour une autre, `-- --platform linux/arm64` (lent hors machine native).
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
die() { printf 'docker-build: %s\n' "$*" >&2; exit 1; }

VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p}' Cargo.toml | head -n1)
[ -n "$VERSION" ] || die "version de Cargo.toml illisible"
# Hors release, ce numéro est ancien : la version de développement (une étiquette Docker n'accepte pas de « + »).
DEV=
if ! grep -qx 'release = true' Cargo.toml; then
    DEV=$(scripts/build-version.sh 2>/dev/null || true)
    VERSION=${DEV:-$VERSION-dev}
    VERSION=${VERSION//+/-}
fi
PUSH=0
TAGS=()
while [ $# -gt 0 ]; do
    case $1 in
        --push) PUSH=1 ;;
        --tag) shift; [ $# -gt 0 ] || die "--tag attend un nom"; TAGS+=("$1") ;;
        --) shift; break ;;
        -h | --help) sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "argument inconnu : $1" ;;
    esac
    shift
done
if [ ${#TAGS[@]} -eq 0 ]; then
    TAGS=("neo:$VERSION" "neo:latest")
fi
args=(--build-arg "NEO_BUILD_VERSION=$DEV")
for t in "${TAGS[@]}"; do args+=(-t "$t"); done
export DOCKER_BUILDKIT=1
docker build "${args[@]}" "$@" .
if [ "$PUSH" = 1 ]; then
    for t in "${TAGS[@]}"; do docker push "$t"; done
fi
printf 'image construite : %s\n' "${TAGS[*]}"
