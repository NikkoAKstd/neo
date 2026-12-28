#!/usr/bin/env bash
# Relance les publications auxquelles il ne manque que les archives macOS, parce que GitHub n'avait pas de machine Mac libre
# (release-retry.yml, toutes les heures). GitHub abandonne au bout d'un quart d'heure : la tâche est alors annulée sans
# machine ni étape, et l'exécution finit en échec. Rien d'autre n'est relancé : une compilation, un essai ou une signature qui
# échoue demande un regard, et une exécution annulée à la main reste annulée.
#
# Rien non plus tant qu'une publication de la même branche tourne ou attend : GitHub ne garde qu'une exécution en attente
# (`concurrency` de release.yml), la relance ferait perdre celle d'un merge récent. Donc une relance par branche à la fois. Et
# plus rien pour une version quand une suivante, sur la même branche, a ses archives macOS.
#
# Usage : scripts/release-retry-macos.sh [--dry-run]   (GH_TOKEN et GITHUB_REPOSITORY viennent du workflow)
#   RETRY_HOURS  âge au-delà duquel une publication n'est plus relancée (défaut : 24)
set -euo pipefail
DRY=
case ${1:-} in
    "") ;;
    --dry-run) DRY=1 ;;
    *) echo "usage : scripts/release-retry-macos.sh [--dry-run]" >&2; exit 2 ;;
esac
API=repos/$GITHUB_REPOSITORY/actions

runs=$(gh api "$API/workflows/release.yml/runs?event=push&per_page=50")
for branch in main develop; do
    mine=$(jq --arg b "$branch" '[.workflow_runs[] | select(.head_branch == $b)]' <<<"$runs")
    if jq -e 'any(.[]; .status != "completed")' <<<"$mine" >/dev/null; then
        echo "$branch : une publication tourne ou attend, rien à relancer pour l'instant"
        continue
    fi
    # De la plus récente à la plus ancienne. Pas `cancelled` : c'est une personne.
    ids=$(jq -r --argjson h "${RETRY_HOURS:-24}" \
        '.[] | select((.conclusion == "failure" or .conclusion == "success") and (.created_at | fromdate) > now - $h * 3600) | .id' <<<"$mine")
    for id in $ids; do
        # Tout ce qui n'a pas abouti est-il une tâche macOS restée sans machine ? (Rien à publier : ces tâches sont sautées.)
        why=$(gh api "$API/runs/$id/jobs?per_page=100" | jq -r '
            [.jobs[] | select(.conclusion != "success" and .conclusion != "skipped")] as $ko
            | if ($ko | length) == 0 then
                  if any(.jobs[]; (.name | startswith("macos (")) and .conclusion == "success") then "faite" else "rien" end
              elif all($ko[]; (.name | startswith("macos (")) and .conclusion == "cancelled"
                            and (.runner_id // 0) == 0 and (.steps | length) == 0) then "machine"
              else "autre" end')
        case $why in
            machine) ;;
            faite) echo "$branch : la dernière version a ses archives macOS"; break ;;
            rien) continue ;;
            *) echo "$branch : l'exécution $id a échoué pour une autre raison, elle n'est pas relancée"; continue ;;
        esac
        if [ -n "$DRY" ]; then
            echo "$branch : l'exécution $id serait relancée (pas de machine Mac)"
        else
            gh api -X POST "$API/runs/$id/rerun-failed-jobs" >/dev/null
            echo "::notice::$branch : exécution $id relancée (pas de machine Mac la dernière fois)"
        fi
        break
    done
done
