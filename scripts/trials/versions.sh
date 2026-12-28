#!/usr/bin/env bash
# Quelle version essayer, et depuis laquelle mettre à jour : écrit `tag=` et `previous=` (dans $GITHUB_OUTPUT s'il existe).
#
# Usage : scripts/trials/versions.sh [vX.Y.Z[-rc.N]]   sans argument : la dernière publiée, préversion comprise
#   TRIAL_RELEASES : la liste des versions, une par ligne, de la plus récente à la plus ancienne (tests) ; sinon `gh`
set -euo pipefail
all=${TRIAL_RELEASES:-$(gh api "repos/${GITHUB_REPOSITORY:-NikkoAKstd/neo}/releases?per_page=100" --jq '.[] | select(.draft | not) | .tag_name')}
tag=${1:-$(head -1 <<<"$all")}
grep -qxF -- "$tag" <<<"$all" || { echo "::error::$tag n'est pas une version publiée" >&2; exit 1; }
base=${tag%%-*}
# La plus haute version stable strictement sous celle-ci.
previous=$({ grep -xE 'v[0-9]+\.[0-9]+\.[0-9]+' <<<"$all" || true; echo "$base"; } | sort -uV | grep -B1 -xF -- "$base" | head -1)
[ "$previous" != "$base" ] || { echo "::error::aucune version stable avant $tag" >&2; exit 1; }
printf 'tag=%s\nprevious=%s\n' "$tag" "$previous" | tee -a "${GITHUB_OUTPUT:-/dev/null}"
