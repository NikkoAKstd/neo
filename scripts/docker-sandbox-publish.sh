#!/usr/bin/env bash
# Publie le kit Docker Sandboxes (linux/amd64 et linux/arm64) sur un registre, à partir des archives Linux d'une release :
# rien n'est recompilé. Utilisé par release.yml.
#
# Usage : scripts/docker-sandbox-publish.sh vX.Y.Z DOSSIER IMAGE
#   DOSSIER  les archives neo-vX.Y.Z-{x86_64,aarch64}-linux.tar.gz et leurs .sha256
#   IMAGE    sans étiquette, ex. ghcr.io/nikkoakstd/neo-sandbox
# Versions stables seulement : elles portent aussi `latest`. Il faut Docker avec Buildx, connecté au registre.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
die() { printf 'docker-sandbox-publish: %s\n' "$*" >&2; exit 1; }
[ $# -eq 3 ] || die "usage : scripts/docker-sandbox-publish.sh vX.Y.Z DOSSIER IMAGE"
TAG=$1 DIR=$(cd "$2" && pwd) IMAGE=$3
[[ $TAG =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "version stable attendue (vX.Y.Z), pas « $TAG »"

KIT=$ROOT/dist/docker-sandbox/publish
rm -rf "$KIT"
mkdir -p "$KIT"
cp -R "$ROOT/deploy/docker-sandbox/." "$KIT/"
for pair in amd64:x86_64 arm64:aarch64; do
    arch=${pair%:*} name=neo-$TAG-${pair#*:}-linux.tar.gz
    [ -f "$DIR/$name" ] && [ -f "$DIR/$name.sha256" ] || die "absent : $name (ou son .sha256)"
    (cd "$DIR" && sha256sum -c --quiet "$name.sha256") || die "somme de contrôle invalide : $name"
    out=$KIT/files/$arch
    mkdir -p "$out/libexec"
    tar xzf "$DIR/$name" -C "$out" bin/neo bin/neo-server bin/neo-toolrunner rtk web
    cp "$ROOT/deploy/docker/tools-entrypoint.sh" "$out/libexec/neo-tools-entrypoint"
done

docker buildx build "$KIT" -f "$KIT/neo.yaml" --platform linux/amd64,linux/arm64 --build-arg MULTIARCH=1 \
    --sbom=true --provenance=mode=max --metadata-file "$ROOT/dist/docker-sandbox/metadata.json" \
    -t "$IMAGE:${TAG#v}" -t "$IMAGE:latest" --push
# L'empreinte de ce qui vient d'être poussé, que release.yml fait signer.
sed -n 's/.*"containerimage.digest": *"\(sha256:[0-9a-f]*\)".*/\1/p' "$ROOT/dist/docker-sandbox/metadata.json" >"$ROOT/dist/docker-sandbox/digest"
[ -s "$ROOT/dist/docker-sandbox/digest" ] || die "empreinte de l'image introuvable"
