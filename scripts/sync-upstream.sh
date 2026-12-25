#!/usr/bin/env bash
# Synchronise le clone local upstream/hermes-agent sur la dernière release GitHub (pas main).
# Le dossier upstream/ est ignoré par git : il n'est jamais commité.
set -euo pipefail
cd "$(dirname "$0")/.."
REPO="nousresearch/hermes-agent"
DIR="upstream/hermes-agent"

[ -d "$DIR/.git" ] || git clone "https://github.com/$REPO.git" "$DIR"

TAG=$(gh release view -R "$REPO" --json tagName -q .tagName)
CURRENT=$(git -C "$DIR" describe --tags --exact-match 2>/dev/null || echo "(aucune release)")
echo "Release actuelle : $CURRENT -> dernière release : $TAG"

if [ "$CURRENT" = "$TAG" ]; then echo "hermes-agent déjà à jour."; else
  git -C "$DIR" fetch --tags --force origin
  git -C "$DIR" checkout -q "tags/$TAG"
  echo "upstream/hermes-agent est maintenant sur $TAG"
fi

# Client iOS hermes-conduit : suivi de la branche par défaut (pas de releases GitHub exploitables).
CONDUIT_DIR="upstream/hermes-conduit"
[ -d "$CONDUIT_DIR/.git" ] || git clone "https://github.com/kaishi00/hermes-conduit.git" "$CONDUIT_DIR"
git -C "$CONDUIT_DIR" pull -q --ff-only
echo "upstream/hermes-conduit est sur $(git -C "$CONDUIT_DIR" rev-parse --short HEAD)"
