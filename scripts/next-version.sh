#!/usr/bin/env bash
# Calcule la prochaine version (SemVer) d'après les titres des commits depuis la dernière version stable. Les tags sont la
# seule source : personne n'écrit de numéro de version à la main. Utilisé par .github/workflows/release.yml.
#
# Usage : scripts/next-version.sh rc|stable
#   rc       (branche develop) : vX.Y.Z-rc.N, N = 1, 2, 3… pour un même X.Y.Z ; rien si, depuis la préversion précédente,
#                                aucun commit n'appelle de version
#   stable   (branche main)    : vX.Y.Z
#
# Titres (Conventional Commits) :
#   `feat!:` ou une ligne « BREAKING CHANGE: »                     -> majeure
#   `feat:`                                                        -> mineure
#   `fix:` `perf:` `refactor:` `security:` `revert:` `build:`      -> correctif (comme un titre sans type)
#   `docs:` `test:` `ci:` `chore:` `style:` `release:`             -> pas de nouvelle version
#
# Écrit `release=true|false`, `tag=`, `version=` et `previous=` (la version à laquelle comparer) sur la sortie standard, et
# dans $GITHUB_OUTPUT s'il existe. Il faut tout l'historique et les tags (`fetch-depth: 0`).
set -euo pipefail
die() { printf 'next-version: %s\n' "$*" >&2; exit 1; }
CHANNEL=${1:-}
case $CHANNEL in rc | stable) ;; *) die "usage : scripts/next-version.sh rc|stable" ;; esac

tags() { git tag -l 'v*' | grep -E "$1" | LC_ALL=C sort -V || true; }
out() {
    printf '%s\n' "$@"
    if [ -n "${GITHUB_OUTPUT:-}" ]; then printf '%s\n' "$@" >>"$GITHUB_OUTPUT"; fi
}

LAST=$(tags '^v[0-9]+\.[0-9]+\.[0-9]+$' | tail -n1)
[ -n "$LAST" ] || die "aucun tag vX.Y.Z : l'historique est-il complet (fetch-depth: 0) ?"

# Ce commit est-il déjà publié ? Le tag est posé sur un commit « release: » dont le parent est le commit construit.
HEAD=$(git rev-parse HEAD)
SHAPE='^v[0-9]+\.[0-9]+\.[0-9]+$'
[ "$CHANNEL" = stable ] || SHAPE='^v[0-9]+\.[0-9]+\.[0-9]+-rc\.[0-9]+$'
for t in $(tags "$SHAPE") "$LAST"; do
    c=$(git rev-parse "$t^{commit}")
    if [ "$c" = "$HEAD" ] || [ "$(git rev-parse -q --verify "$c^1" || true)" = "$HEAD" ]; then
        out release=false "tag=$t" "version=${t#v}" "previous=$LAST"
        exit 0
    fi
done

# 0 rien, 1 correctif, 2 mineure, 3 majeure : le plus fort des commits l'emporte. Champs séparés par \x1f, commits par \x1e.
level() { git log --no-merges --format='%s%x1f%b%x1e' "$1..HEAD" | LC_ALL=C awk '
    BEGIN { RS = "\036"; FS = "\037"; max = 0 }
    {
        s = $1; sub(/^\n+/, "", s)
        if (s == "") next
        type = ""; bang = 0
        if (match(s, /^[a-z]+(\([^)]*\))?!?: /)) {
            head = substr(s, 1, RLENGTH - 2)
            bang = head ~ /!$/
            type = head; sub(/[(!].*$/, "", type)
        }
        l = 1
        if (type == "feat") l = 2
        if (type ~ /^(docs|test|ci|chore|style|release)$/) l = 0
        # Le corps d une mise à jour de dépendance recopie le journal d un autre projet : ses ruptures ne sont pas les nôtres.
        if (bang || (type !~ /^(build|chore|ci)$/ && ("\n" $2) ~ /\nBREAKING[ -]CHANGE: /)) l = 3
        if (l > max) max = l
    }
    END { print max }'; }

LEVEL=$(level "$LAST")
if [ "$LEVEL" = 0 ]; then
    out release=false "tag=$LAST" "version=${LAST#v}" "previous=$LAST"
    exit 0
fi
IFS=. read -r MA MI PA <<<"${LAST#v}"
case $LEVEL in
    1) NEXT=$MA.$MI.$((PA + 1)) ;;
    2) NEXT=$MA.$((MI + 1)).0 ;;
    3) NEXT=$((MA + 1)).0.0 ;;
esac
PREVIOUS=$LAST
if [ "$CHANNEL" = rc ]; then
    RC=$(tags "^v${NEXT//./\\.}-rc\.[0-9]+\$" | tail -n1)
    N=0
    if [ -n "$RC" ]; then
        # Les nouveautés d'avant sont déjà dans cette préversion : seul ce qui l'a suivie compte.
        if [ "$(level "$RC")" = 0 ]; then
            out release=false "tag=$RC" "version=${RC#v}" "previous=$LAST"
            exit 0
        fi
        N=${RC##*-rc.}; PREVIOUS=$RC
    fi
    NEXT=$NEXT-rc.$((N + 1))
fi
out release=true "tag=v$NEXT" "version=$NEXT" "previous=$PREVIOUS"
