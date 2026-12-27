#!/usr/bin/env bash
# Assemble le kit Docker Sandboxes de Neo dans dist/docker-sandbox/neo (docs/installation/docker-sandboxes.md), puis dit comment le lancer.
#
# Usage : scripts/docker-sandbox.sh [--binaries DOSSIER] [-- options de docker build]
#   Les binaires Linux sont compilés dans Docker, pour l'architecture de la machine (arm64 sur un Mac Apple Silicon) :
#   rien à installer que Docker Desktop. La première fois prend du temps ; les suivantes reprennent le cache.
#   --binaries  prend un dossier déjà construit (bin/, web/, libexec/) au lieu de compiler.
set -euo pipefail
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
die() { printf 'docker-sandbox: %s\n' "$*" >&2; exit 1; }

FROM=""
while [ $# -gt 0 ]; do
    case $1 in
        --binaries) shift; [ $# -gt 0 ] || die "--binaries attend un dossier"; FROM=$1 ;;
        --) shift; break ;;
        -h | --help) sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) die "argument inconnu : $1" ;;
    esac
    shift
done

KIT=$ROOT/dist/docker-sandbox/neo
mkdir -p "$KIT"
rm -rf "${KIT:?}/files" "${KIT:?}/rootfs"
cp -R deploy/docker-sandbox/. "$KIT/"
if [ -n "$FROM" ]; then
    mkdir "$KIT/files"
    cp -R "$FROM"/. "$KIT/files/"
else
    docker buildx build --target binaries --output "type=local,dest=$KIT/files" \
        --build-arg "NEO_BUILD_VERSION=$(scripts/build-version.sh 2>/dev/null || true)" "$@" .
fi
for f in bin/neo bin/neo-server bin/neo-toolrunner web/index.html rtk/rtk libexec/neo-tools-entrypoint; do
    [ -s "$KIT/files/$f" ] || die "il manque $f"
done
cat <<TXT
Kit prêt : $KIT

  sbx secret set openrouter                                   # la clé reste sur ce poste
  sbx run -d --name neo --publish 4180:4180 "$KIT" ~/mon-projet
  sbx exec -u root neo neo-sandbox password             # puis http://localhost:4180
                                                              # ou « password --off » : sans mot de passe
  sbx exec -it neo neo                                  # le terminal
TXT
