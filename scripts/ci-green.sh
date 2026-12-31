#!/usr/bin/env bash
# Ce contenu exact a-t-il déjà passé toute la CI (ci.yml, job `plan`) ? Un merge contient presque toujours les mêmes fichiers
# que la pull request qui vient d'être testée : la refaire n'apprendrait rien, et la publication l'attendrait.
#
# La preuve est l'artefact `ci-green-ARBRE`, déposé par le job `green` quand tout a tourné et réussi ; ARBRE est l'empreinte
# git de tous les fichiers, workflows compris. Son nom ne suffit pas. L'exécution qui l'a déposé doit aussi :
#   - venir de ce dépôt, et non d'un fork ;
#   - être une exécution de ci.yml, terminée et réussie ;
#   - être partie d'un commit qui a lui-même ce contenu : elle a donc suivi ces workflows et ces scripts, et pas d'autres.
# Au moindre doute, ou si l'API ne répond pas : `reuse=false`, et tout tourne.
#
# Sorties (GITHUB_OUTPUT) : tree=ARBRE, reuse=true|false, run=ADRESSE de l'exécution réutilisée.
# Usage : scripts/ci-green.sh   (GH_TOKEN, GITHUB_REPOSITORY et GITHUB_EVENT_NAME viennent du workflow)
set -uo pipefail
tree=$(git rev-parse 'HEAD^{tree}') || exit 1
out() { printf '%s\n' "$1" | tee -a "${GITHUB_OUTPUT:-/dev/null}"; }
api() { gh api "repos/$GITHUB_REPOSITORY/$1" --jq "$2" 2>/dev/null; }
out "tree=$tree"

none() { echo "Tout tourne : $1"; out "reuse=false"; exit 0; }
[ "${GITHUB_EVENT_NAME:-}" != workflow_dispatch ] || none "lancement à la main"

runs=$(api "actions/artifacts?name=ci-green-$tree&per_page=30" \
    '.artifacts[] | select(.expired == false) | .workflow_run | select(.head_repository_id == .repository_id) | .id') ||
    none "l'API ne répond pas"
for id in $runs; do
    IFS=$'\t' read -r path status conclusion own sha url < <(api "actions/runs/$id" \
        '[.path, .status, .conclusion // "-", (.head_repository.id == .repository.id), .head_sha, .html_url] | @tsv') || continue
    [ "${path%@*} $status $conclusion $own" = ".github/workflows/ci.yml completed success true" ] || continue
    [ "$(api "git/commits/$sha" .tree.sha)" = "$tree" ] || continue
    echo "::notice title=CI::Contenu déjà testé, rien n'est relancé : $url"
    echo "Ce contenu exact (arbre \`$tree\`) a déjà passé toute la CI : [$url]($url). Pour tout relancer : *Run workflow*." \
        >>"${GITHUB_STEP_SUMMARY:-/dev/null}"
    out "reuse=true"
    out "run=$url"
    exit 0
done
none "aucune CI réussie pour ce contenu"
