#!/usr/bin/env bash
# Attend que la CI du commit publié soit verte, avant de créer la release (release.yml, job `linux`). La publication et la
# CI partent du même push : sans cette attente, une version sortait avant la fin de ses propres contrôles.
# S'arrête aussitôt si la CI a échoué. Après l'avoir relancée avec succès : Re-run failed jobs, dans Release.
#
# Usage : scripts/release-wait-ci.sh COMMIT   (GH_TOKEN et GITHUB_REPOSITORY viennent du workflow)
set -euo pipefail
SHA=${1:?usage : scripts/release-wait-ci.sh COMMIT}

state=
for _ in $(seq 1 "${CI_TRIES:-240}"); do # 80 minutes : une CI prend une vingtaine de minutes, sa limite est de 60
    # Une panne passagère de l'API compte comme « pas encore ».
    state=$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs?head_sha=$SHA&event=push&per_page=1" \
        --jq '.workflow_runs[0] // empty | "\(.status) \(.conclusion // "") \(.html_url)"' 2>/dev/null || true)
    case $state in
        "completed success "*) echo "CI verte : ${state##* }"; exit 0 ;;
        "completed "*) echo "::error::la CI de $SHA n'est pas verte ($state) : rien n'est publié"; exit 1 ;;
    esac
    sleep "${CI_DELAY:-20}"
done
echo "::error::la CI de $SHA n'est pas terminée (${state:-aucune exécution trouvée}) : rien n'est publié"
exit 1
