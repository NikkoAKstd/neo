#!/usr/bin/env bash
# Publie une release : vérifie EN LOCAL (scripts/ci-local.sh), tague, pousse le tag. Le workflow Release (seul à
# tourner dans GitHub Actions) construit alors les archives Linux et macOS et publie la release.
#
# Usage : scripts/release.sh vX.Y.Z [--yes] [--skip-checks] [--full]
#   vX.Y.Z         doit correspondre à la version de [workspace.package] dans Cargo.toml
#   --yes          ne demande pas de confirmation
#   --skip-checks  ne lance pas scripts/ci-local.sh (à éviter : c'est tout l'intérêt de ne pas payer le CI)
#   --full         ajoute à ci-local deny, audit et le banc d'isolation
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
die() { printf 'release: %s\n' "$*" >&2; exit 1; }

TAG= YES=0 SKIP=0 FULL=
for a in "$@"; do
    case $a in
        v[0-9]*) TAG=$a ;;
        --yes) YES=1 ;;
        --skip-checks) SKIP=1 ;;
        --full) FULL=--full ;;
        -h | --help) sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "argument inconnu : $a" ;;
    esac
done
[ -n "$TAG" ] || die "usage : scripts/release.sh vX.Y.Z"

VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p}' Cargo.toml | head -n1)
[ "$TAG" = "v$VERSION" ] || die "le tag $TAG ne correspond pas à la version de Cargo.toml (v$VERSION) : changez la version d'abord"
git rev-parse -q --verify "refs/tags/$TAG" >/dev/null && die "le tag $TAG existe déjà"
[ -z "$(git status --porcelain)" ] || die "l'arbre de travail n'est pas propre (committez ou rangez les changements)"
git fetch -q origin || die "git fetch origin a échoué"
BRANCH=$(git rev-parse --abbrev-ref HEAD)
git rev-parse -q --verify "origin/$BRANCH" >/dev/null || die "la branche $BRANCH n'est pas poussée : git push -u origin $BRANCH"
[ "$(git rev-parse HEAD)" = "$(git rev-parse "origin/$BRANCH")" ] || die "HEAD n'est pas celui de origin/$BRANCH : poussez (ou tirez) d'abord"

if [ "$SKIP" = 1 ]; then
    echo "release : vérifications locales SAUTÉES (--skip-checks)" >&2
else
    # shellcheck disable=SC2086
    scripts/ci-local.sh $FULL || die "les vérifications locales échouent : rien n'est tagué"
fi

echo
echo "Tag $TAG sur $(git rev-parse --short HEAD) ($BRANCH)"
if [ "$YES" != 1 ]; then
    read -r -p "Tagger et pousser ? Le workflow Release construit et publie la version (Linux et macOS). [o/N] " ok
    case $ok in o | O | oui | y | Y) ;; *) die "abandon" ;; esac
fi
git tag -a "$TAG" -m "neo $TAG"
git push origin "$TAG"
echo "Poussé. Suivi : gh run list --workflow Release  (ou l'onglet Actions)"
