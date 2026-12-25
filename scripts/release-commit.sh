#!/usr/bin/env bash
# Écrit la version calculée et pose le tag, en local : chaque job de release.yml le fait de son côté, pour compiler sans
# attendre les autres. Auteur et dates viennent du commit de départ : tous obtiennent le MÊME commit « release: », que
# seul le job `linux` pousse, avec la release.
#
# Usage : scripts/release-commit.sh vX.Y.Z[-rc.N]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
TAG=${1:-}
[[ $TAG == v* ]] || { echo "usage : scripts/release-commit.sh vX.Y.Z[-rc.N]" >&2; exit 1; }

scripts/bump-version.sh "${TAG#v}"
export GIT_AUTHOR_NAME="github-actions[bot]" GIT_AUTHOR_EMAIL="41898282+github-actions[bot]@users.noreply.github.com"
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
GIT_AUTHOR_DATE=$(git show -s --format=%cI HEAD)
export GIT_AUTHOR_DATE GIT_COMMITTER_DATE=$GIT_AUTHOR_DATE
git commit -aqm "release: ${TAG#v}"
git tag -f "$TAG" >/dev/null
echo "$TAG : $(git rev-parse HEAD)"
