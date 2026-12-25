#!/bin/bash
# Compile (cargo-zigbuild, glibc 2.31), empaquette (binaires + deploy/ + scripts/
# + SHA256SUMS via scripts/package-release.sh), envoie l'archive sur le VPS, la
# décompresse dans ~/neo et vérifie SHA256SUMS. L'installation reste à
# lancer en root sur le VPS (sudo ./install.sh update).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

# Pour un serveur sur Google Compute Engine. Le `.env` à la racine du dépôt (jamais commité) donne :
#   USER_VPS=<compte sur le serveur>  VPS_INSTANCE=<nom de l'instance>  VPS_ZONE=<zone>
set -a
# shellcheck disable=SC1091
source "$ROOT/.env"
set +a

: "${USER_VPS:?USER_VPS manquant dans .env}"
: "${VPS_INSTANCE:?VPS_INSTANCE manquant dans .env (nom de l'instance)}"
: "${VPS_ZONE:?VPS_ZONE manquant dans .env (zone de l'instance)}"
# Se connecter explicitement en USER_VPS : sinon gcloud utilise le compte local (autre /home)
INSTANCE="$USER_VPS@$VPS_INSTANCE"
ZONE="$VPS_ZONE"
REMOTE_DIR="neo" # relatif au home de USER_VPS

echo "Compilation et empaquetage"
rm -f dist/neo-*-x86_64-linux.tar.gz # une seule archive : celle de ce build
scripts/package-release.sh

ARCHIVE=$(ls -t dist/neo-*-x86_64-linux.tar.gz | head -n 1)
[ -f "$ARCHIVE" ] || { echo "archive introuvable dans dist/" >&2; exit 1; }
NAME=$(basename "$ARCHIVE")

echo "Transfert vers le VPS ($NAME)"
gcloud compute scp "$ARCHIVE" "$INSTANCE:" --zone="$ZONE"

echo "Décompression et vérification SHA256SUMS sur le VPS"
gcloud compute ssh "$INSTANCE" --zone="$ZONE" --command="set -e
rm -rf '$REMOTE_DIR' && mkdir '$REMOTE_DIR'
tar xzf '$NAME' -C '$REMOTE_DIR'
cd '$REMOTE_DIR' && sha256sum -c SHA256SUMS
rm -f ~/'$NAME'"

echo
echo "OK. Sur le VPS :"
echo "  cd ~/$REMOTE_DIR && sudo ./install.sh update   # (première installation : sudo ./install.sh)"
