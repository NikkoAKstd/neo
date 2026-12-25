#!/usr/bin/env bash
# Vérifie le titre et la branche visée d'une pull request (.github/workflows/pull-request.yml). Le titre devient le commit sur
# develop : c'est lui qui décide du prochain numéro de version et qui s'affiche dans les notes.
# Usage : scripts/check-pr.sh TITRE BASE BRANCHE
set -euo pipefail
TITLE=${1:?titre} BASE=${2:?base} HEAD=${3:?branche}
die() { printf '%s\n' "$@" >&2; exit 1; }

if [ "$BASE" = main ]; then
    case $HEAD in
        develop) echo "ok: release of develop"; exit 0 ;;
        hotfix/*) ;;
        *) die "Pull requests target \`develop\`. Only \`develop\` and \`hotfix/*\` go to \`main\`." ;;
    esac
elif [ "$BASE" = develop ] && [ "$HEAD" = main ]; then
    echo "ok: main back into develop"; exit 0
fi
TYPES='feat|fix|perf|refactor|security|revert|build|docs|test|ci|chore|style'
SHAPE="^($TYPES)(\([a-z0-9_./-]+\))?!?: [^ ]"
[[ $TITLE =~ $SHAPE ]] ||
    die "Title not understood: $TITLE" "Expected: type(scope): description, for example \`feat(web): search everywhere\`" "Types: ${TYPES//|/, }. Add ! before the colon for a breaking change."
echo "ok: $TITLE"
