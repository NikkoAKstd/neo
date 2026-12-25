#!/usr/bin/env bash
# Joint des fichiers à une release, dès que le job `linux` de la même exécution l'a créée (release.yml). S'arrête aussitôt
# si ce job a échoué : relancer les jobs en échec les refait ensemble.
#
# Usage : scripts/release-attach.sh TAG FICHIER...   (GH_TOKEN, GITHUB_REPOSITORY et GITHUB_RUN_ID viennent du workflow)
set -euo pipefail
TAG=${1:?usage : scripts/release-attach.sh TAG FICHIER...}
shift
[ $# -gt 0 ] || { echo "release-attach: aucun fichier" >&2; exit 1; }
for f in "$@"; do [ -f "$f" ] || { echo "release-attach: fichier absent : $f" >&2; exit 1; }; done

for _ in $(seq 1 "${ATTACH_TRIES:-135}"); do # 45 minutes, la limite du job `linux`
    if gh release view "$TAG" >/dev/null 2>&1; then
        exec gh release upload "$TAG" "$@" --clobber
    fi
    linux=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID/jobs?per_page=100" \
        --jq '.jobs[] | select(.name == "linux") | .conclusion // ""' 2>/dev/null || true)
    case $linux in
        failure | cancelled | timed_out) echo "::error::le job linux a échoué : pas de release $TAG où joindre les fichiers"; exit 1 ;;
    esac
    sleep "${ATTACH_DELAY:-20}"
done
echo "::error::la release $TAG n'est toujours pas là"
exit 1
