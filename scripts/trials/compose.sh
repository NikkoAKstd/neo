#!/usr/bin/env bash
# Essai de l'installation docker compose (docs/installation/docker-compose.md) avec une image publiée, ou celle de NEO_IMAGE :
# premier compte par le code des journaux, conversation, commande isolée, invitation, recréation, sauvegarde. Le domaine est
# `localhost`, où Caddy fait lui-même le certificat : Let's Encrypt et un vrai domaine ne sont pas essayés ici.
#
# Usage : NEO_THROWAWAY=1 WHERE="Docker compose" scripts/trials/compose.sh vX.Y.Z[-rc.N]
#         NEO_COMPOSE_NO_SHELL=1 : machine sans cgroup v2, où les commandes de l'agent sont refusées
set -euo pipefail
# shellcheck source=scripts/trials/lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
export NEO_ORIGIN=https://localhost NEO_TOOLS_UID=65534 # une commande sans réseau tourne dans un espace de noms où son uid (10002) n'a pas de nom
export NEO_IMAGE=${NEO_IMAGE:-ghcr.io/nikkoakstd/neo:$VERSION}
HOME_DIR=$WORK/neo
dc() { docker compose --project-directory "$HOME_DIR" -f "$HOME_DIR/compose.yaml" -f "$HOME_DIR/trial.yaml" "$@"; }
passkey() { node "$HERE/passkey.mjs" "$@"; }

if ! docker run --rm --entrypoint neo-gate "$NEO_IMAGE" --version; then
    row skipped "Install with docker compose" "not in $TAG"
    exit 0
fi

install_it() {
    mkdir -p "$HOME_DIR"
    cp "$ROOT/deploy/compose/compose.yaml" "$HOME_DIR/"
    printf 'NEO_DOMAIN=localhost\nNEO_IMAGE=%s\nOPENROUTER_API_KEY=trial\n' "$NEO_IMAGE" >"$HOME_DIR/.env"
    # Le faux modèle, à côté : le seul ajout à l'installation documentée.
    cat >"$HOME_DIR/trial.yaml" <<YAML
services:
  model:
    image: node:22-alpine
    command: [node, /model.mjs, "$MODEL_PORT", 0.0.0.0]
    networks: [front]
    volumes: ["$HERE/fake-model.mjs:/model.mjs:ro"]
YAML
    dc up -d --wait
    dc cp https:/data/caddy/pki/authorities/local/root.crt "$WORK/ca.crt"
    dc ps
}
use_model() {
    dc exec -T server neo config set providers.openrouter.base_url "http://model:$MODEL_PORT/v1"
    dc restart server # seul : la connexion doit retrouver le serveur
    dc up -d --wait
}
code() { dc logs gate --no-log-prefix | grep -o 'https://localhost/_gate/#code=[A-Z0-9-]*' | tail -1; }
status() { curl -sS --cacert "$WORK/ca.crt" -o /dev/null -w '%{http_code}' --max-time 10 "$@"; }
closed() { # rien sans clé d'accès, quoi que dise la requête, ni par un autre nom
    local c
    c=$(status -H 'X-Forwarded-User: trial@neo.local' -H 'Tailscale-User-Login: trial@neo.local' "$NEO_ORIGIN/api/sessions")
    [ "$c" = 401 ] || { echo "/api/sessions sans connexion : HTTP $c"; return 1; }
    c=$(status "http://127.0.0.1/")
    [ "$c" = 421 ] || { echo "par l'adresse IP : HTTP $c"; return 1; }
    ! NODE_EXTRA_CA_CERTS=$WORK/ca.crt passkey create "$WORK/thief.json" "$NEO_ORIGIN/_gate/#code=AAAAA" thief || return 1
    ! curl -sS --max-time 5 http://127.0.0.1:9119/ && ! curl -sS --max-time 5 http://127.0.0.1:8080/ || { echo "un port interne est ouvert"; return 1; }
    echo "refusé sans connexion, sans code, et par l'adresse IP"
}
first_account() {
    local link
    link=$(code)
    passkey create "$WORK/alice.json" "$link" alice >"$WORK/cookie"
    ! passkey create "$WORK/bob.json" "$link" bob || { echo "le code a servi deux fois"; return 1; }
    dc exec -T gate neo-gate people
}
as() { NEO_COOKIE=$(cat "$WORK/$1") talk "${@:2}"; }
first_talk() { as cookie page && as cookie say first-talk && { [ -n "${NEO_COMPOSE_NO_SHELL:-}" ] || as cookie tool approved-command; }; }
# Le serveur croit qui parle sur son loopback, et `gate` tient les comptes : les outils n'atteignent ni l'un ni l'autre.
apart() {
    local ip
    ip=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$(dc ps -q shared)")
    [ -n "$ip" ] || { echo "adresse du serveur introuvable : rien ne serait vérifié"; return 1; }
    dc exec -T tools curl -sS --version >/dev/null
    for to in 127.0.0.1:9119 "$ip:8080" "$ip:9119" gate:8080 server:8080; do
        ! dc exec -T tools curl -sS -o /dev/null --max-time 5 "http://$to/" 2>&1 || { echo "les outils atteignent $to"; return 1; }
    done
    dc exec -T tools sh -c 'test ! -e /keys && test ! -e /gate && test -z "$(ls -A /data)"'
    ! dc exec -T gate ls /data /keys || { echo "gate lit les données de neo"; return 1; }
    dc exec -T server sh -c 'test ! -e /var/lib/neo-gate/gate.db'
    [ "$(docker inspect -f '{{.HostConfig.Privileged}}' $(dc ps -q) | sort -u)" = false ]
    echo "les outils n'atteignent ni le serveur ni la connexion ; aucun conteneur privilégié"
}
invited() { # la personne invitée a ses propres conversations
    local link
    link=$(passkey invite "$WORK/alice.json" bob)
    passkey create "$WORK/bob.json" "$link" >"$WORK/bob"
    as bob say bobs-talk
    ! as bob kept first-talk || { echo "bob voit la conversation d'alice"; return 1; }
    ! NEO_COOKIE=$(cat "$WORK/bob") node -e '
      const h={cookie:process.env.NEO_COOKIE,origin:process.env.NEO_ORIGIN,"content-type":"application/json"};
      fetch(process.env.NEO_ORIGIN+"/_gate/api/people/invite",{method:"POST",headers:h,body:JSON.stringify({name:"eve"})}).then(r=>process.exit(r.ok?0:1))' || { echo "bob invite"; return 1; }
    echo "invité, avec ses propres conversations"
}
recreated() { # ce que fait une mise à jour : tout est recréé, rien n'est perdu, et personne ne se reconnecte
    dc up -d --wait --force-recreate
    as cookie kept first-talk
    passkey sign-in "$WORK/alice.json" >"$WORK/cookie"
    as cookie say after-update
    ! dc logs gate --no-log-prefix | grep -q '#code=' || { echo "un code de premier compte alors qu'il existe"; return 1; }
}
saved() {
    dc exec -T server neo backup -o /tmp/neo.tar.gz --with-secrets
    dc cp server:/tmp/neo.tar.gz "$WORK/neo.tar.gz" || dc exec -T server cat /tmp/neo.tar.gz >"$WORK/neo.tar.gz"
    tar tzf "$WORK/neo.tar.gz" | head -3
}

trap 'dc logs --tail 40 >"$WORK/compose.log" 2>&1; [ -z "${TRIAL_KEEP:-}" ] && dc down -v >/dev/null 2>&1 || true' EXIT
try "Install with docker compose" install_it
export NODE_EXTRA_CA_CERTS=$WORK/ca.crt
try "Nothing without a passkey" closed
try "The model" use_model
try "First account, with the code shown in the logs" first_account
try "Conversation, and approved command in the tools container" first_talk
try "The tools reach neither the server nor the sign-in" apart
try "Someone invited, with their own conversations" invited
try "Containers recreated: conversations and sessions kept" recreated
try "Backup" saved
row skipped "A public domain and its certificate" "needs a domain name"
printf '\nTout est passé : %s\n' "$TRIAL_REPORT"
