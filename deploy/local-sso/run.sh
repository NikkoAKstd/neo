#!/usr/bin/env bash
# Lance neo-server (loopback) + oauth2-proxy devant, pour tester la connexion SSO avec un IdP gratuit.
set -euo pipefail
cd "$(dirname "$0")"
[ -f sso.env ] || { echo "Copiez sso.env.example en sso.env et remplissez-le (voir README.md)." >&2; exit 1; }
SERVER="${NEO_SERVER:-../../target/debug/neo-server}"
[ -x "$SERVER" ] || { echo "Construisez d'abord : cargo build -p neo-server" >&2; exit 1; }
export NEO_HOME="${NEO_HOME:-$PWD/.home}"
mkdir -p "$NEO_HOME"
[ -f "$NEO_HOME/config.yaml" ] || cp config.yaml "$NEO_HOME/config.yaml"
"$SERVER" & SRV=$!
trap 'kill $SRV 2>/dev/null || true' EXIT
sleep 2
set -a; . ./sso.env; set +a
if command -v oauth2-proxy >/dev/null; then
  oauth2-proxy
else
  # --network host : le serveur ne croit l'en-tête d'identité que sur une connexion loopback (Linux uniquement).
  docker run --rm --network host --env-file sso.env quay.io/oauth2-proxy/oauth2-proxy:latest
fi
