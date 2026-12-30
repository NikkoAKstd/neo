#!/usr/bin/env bash
# Vérifie, sur la machine où les unités sont installées, les neuf critères
# d'acceptation du modèle de menace des outils (docs/fr/contributing/security/threat-model-tools.md §6)
# et les six critères du web, numérotés 10 à 15 (docs/fr/contributing/security/threat-model-web-code-cron.md
# §6 : SSRF de web_fetch, contraintes d'URL, execute_code, réseau des
# sous-processus, budget CPU), et les six critères du démon MCP, numérotés 16 à 21
# (docs/fr/contributing/security/threat-model-skills-mcp-memory.md §6 : démon MCP neo-mcp.service et ses
# serveurs stdio). Ce qui ne peut pas être vérifié à cette couche (sous-agents,
# cron, approbations côté serveur, cartes MCP, mémoire, skills) est listé en fin
# de sortie, avec le test automatisé qui le couvre.
#
# Les démons d'outils ET MCP ne servent qu'UNE connexion, que le serveur garde
# quand tools.enabled (resp. mcp.enabled) est vrai : le client de test serait
# refusé (« injoignable »). Sous systemd, neo.service est donc ARRÊTÉ
# dès les prérequis et RELANCÉ à la fin, quoi qu'il arrive (échec, Ctrl-C,
# SIGTERM : trappe EXIT ; code de sortie non nul s'il ne repart pas). Ce qui
# visait le processus du serveur vise alors des TÉMOINS sous son uid (un
# processus dormant pour /proc et les signaux, un écouteur sur 127.0.0.1:<port
# du serveur> pour le réseau) : ProtectProc=, les modes et IPAddressDeny=
# dépendent de l'uid et de l'adresse, pas du binaire. Le pid, l'uid et le port
# du vrai serveur sont relevés AVANT l'arrêt. VERIFY_STOP_SERVER=0 interdit
# l'arrêt (les critères échouent alors si le serveur tient une connexion).
#
# Critères 16 à 21 : le client de test (neo-toolprobe --mcp-socket, sous
# l'utilisateur du serveur) fait lancer par le démon MCP le faux serveur
# scripts/contract/fake_mcp.py (copié dans un dossier de root,
# /usr/local/lib/neo-verify.XXXXXX, hors de tout dossier de neo-mcp,
# # empreinte SHA-256 vérifiée avant chaque usage, puis retiré) et appelle ses
# outils (read, connect, env, alloc).
#
# Critères 22 à 25 : docs/fr/contributing/security/threat-model-host-folders.md §5 (dossiers de l'hôte accessibles aux outils,
# racines) : 22 liste vide = comportement inchangé, 23 racine ro non inscriptible (outils fichiers ET
# shell), 24 évasions refusées (.., chemin absolu, liens symboliques, hard link, fichier spécial),
# 25 fichiers sensibles refusés (lecture, écriture, listage, recherche). Les critères 23 à 25 ont
# besoin d'une racine déclarée (/etc/neo/tools-roots ou P3_RO / P3_RW + P3_RO_PATH /
# P3_RW_PATH) ; sans elle ils sont SAUTÉS (ligne SAUT, jamais un OK) ; le critère 22 est sauté dès
# qu'une racine existe. Les fichiers témoins y sont créés (et retirés) par root, jamais par le script
# sous un uid de service.
#
# Critères 26 à 30 : docs/fr/contributing/security/threat-model-network-packages.md §6 (réseau des commandes et installation de
# paquets) : 26 `deny` effectif (espace de noms réseau vide : aucune interface hors lo,
# aucune connexion), 27 `allowlist` (variables de proxy, connexion directe impossible, hôte hors
# liste refusé, hôte de la liste joignable), 28 adresses internes refusées par le proxy (loopback du
# serveur, métadonnées, réseaux privés, IPv6, écritures décimale/hexadécimale, noms internes),
# 29 le plafond du démon (/etc/neo/tools-network) ne s'assouplit pas par la demande du
# serveur, 30 installation hors de l'espace refusée par le système (écritures hors espace, apt). Les
# critères 26 à 29 envoient `net` avec l'appel (comme le serveur) ; si le démon REFUSE l'isolement
# (RestrictNamespaces=yes ou noyau sans espaces de noms utilisateur) l'appel est refusé sans rien
# lancer : c'est l'échec fermé attendu, vérifié (aucun fichier créé) et signalé, jamais pris pour
# une isolation réussie ; le drop-in network.conf.example la rend possible.
#
# Critères 31 à 33 : docs/fr/contributing/security/threat-model-processes.md §5 (processus
# d'arrière-plan). Le client de test joue le serveur qui a activé `tools.process` (--steps : plusieurs
# appels sur UNE connexion, comme le serveur pour ses sessions) : 31 un processus d'arrière-plan
# est listé par sa session seule et une autre session ne peut ni le lire ni le tuer ; 32 la fin de
# la session (suppression de son espace) tue le processus ET ses descendants, même partis en
# `setsid` ; 33 la fin de la connexion du serveur tue tous les processus d'arrière-plan. Ces
# critères exigent le cgroup v2 délégué du VPS ; la logique est couverte par
# crates/tools/tests/process_tool.rs.
#
# Chaque vérification lance un « outil de test » par le MÊME chemin que les
# vrais outils : client du serveur (neo-toolprobe, exécuté sous
# l'utilisateur du serveur) -> socket /run/neo/tools.sock -> démon
# neo-toolrunner -> sous-cgroup d'appel -> /bin/sh. Une ligne `OK` ou
# `ÉCHEC` par vérification ; le script s'arrête avec un code non nul au
# PREMIER échec.
#
# Usage (root, sur le VPS, serveur et socket des outils actifs) :
#   sudo scripts/verify-isolation.sh            # les 33 critères (1 à 9 : outils, 10 à 15 : web, 16 à 21 : MCP, 22 à 25 : racines, 26 à 30 : réseau, 31 à 33 )
#   sudo scripts/verify-isolation.sh 26 27 28 29 30   # seulement le réseau et les paquets
#   sudo scripts/verify-isolation.sh 22 23 24 25   # seulement les dossiers de l'hôte
#   sudo scripts/verify-isolation.sh 16 17 18 19 20 21   # seulement le démon MCP
#   sudo scripts/verify-isolation.sh 2 5        # seulement les critères 2 et 5
#   sudo scripts/verify-isolation.sh 10 11 12   # seulement les critères de web_fetch
#
# Root n'écrit JAMAIS dans un dossier d'un uid de service (l'état du serveur,
# /var/lib/neo-tools, /var/lib/neo-mcp) : un canari y est créé SOUS cet
# uid (canary_create : lien retiré par unlink, création exclusive set -C), et
# seul rm -f (unlink, ne suit pas de lien) y est fait en root.
#
# Ce script ne lit JAMAIS le contenu de .env, de neo.db ni de config.yaml :
# il vérifie seulement que l'outil de test se voit REFUSER l'accès. Là où un
# contenu est nécessaire, il crée ses propres fichiers témoins (canaris) et
# les supprime à la fin. Les commandes de test n'émettent que des marqueurs
# (REFUSE, LU, ...) ou des NOMS de variables, jamais de valeurs ni de contenu.
#
# Variables (défauts = installation décrite dans docs/installation/vps-linux.md) :
#   SOCKET        socket des outils              (/run/neo/tools.sock)
#   SERVER_USER   utilisateur du serveur         (neo)
#   TOOLS_USER    utilisateur du démon d'outils  (neo-tools)
#   STATE_DIR     dossier d'état du serveur      (/var/lib/neo)
#   TOOLS_DIR     dossier d'état du démon        (/var/lib/neo-tools)
#   SERVER_BIN    binaire du serveur             (/usr/local/bin/neo-server)
#   PROBE         client de test                 (/usr/local/bin/neo-toolprobe)
#   SERVER_PID    pid du serveur      (défaut : MainPID de neo.service)
#   SERVER_PORT   port TCP du serveur (défaut : le port où écoute SERVER_PID)
#   SYSTEMD=0     banc de test sans systemd (conteneur) : les propriétés des
#                 unités ne sont pas vérifiées (signalé en sortie).
#   VERIFY_NAME   nom public que l'outil doit résoudre (critère 2, contrôle
#                 positif du réseau sortant)               (example.com)
#   VERIFY_URL    page publique que web_fetch doit lire (critère 11, contrôle
#                 positif)                                 (https://example.com)
#   VERIFY_PRIVATE_NAME  nom DNS qui se résout en adresse privée (critère 10,
#                 optionnel, ex. 10.0.0.1.nip.io) ; « localhost » est toujours testé
#   NEO_VERIFY_OFFLINE=1  machine sans Internet : ces contrôles positifs sont
#                 sautés, avec une ligne SAUT explicite (jamais un OK).
#   SERVER_TESTS_DIR  arbre source avec cargo : le critère 9 y lance aussi les
#                 tests du serveur sur les approbations.
#   MCP_SOCKET    socket du démon MCP            (/run/neo/mcp.sock)
#   MCP_USER      utilisateur du démon MCP       (neo-mcp)
#   MCP_DIR       dossier d'état du démon MCP    (/var/lib/neo-mcp)
#   FAKE_MCP      faux serveur MCP (défaut : contract/fake_mcp.py ou fake_mcp.py
#                 à côté de ce script)
#   MCP_MAX_LIVE  places du démon MCP sans systemd (banc ; défaut 2) ; sous
#                 systemd, lu dans le --max-live de l'ExecStart de l'unité
#   ROOTS_FILE    fichier de racines du démon    (/etc/neo/tools-roots)
#   P3_RO, P3_RW  noms d'une racine ro et d'une racine rw à vérifier (défaut : la première de
#                 chaque mode dans ROOTS_FILE) ; P3_RO_PATH, P3_RW_PATH : leurs chemins réels
#                 (défaut : lus dans ROOTS_FILE)
#   VERIFY_STOP_SERVER=0  ne jamais arrêter neo.service pour libérer
#                 les connexions des démons d'outils et MCP (les critères
#                 échouent alors si le serveur les tient) ; ancien nom :
#                 MCP_STOP_SERVER
#
# Les commandes entre apostrophes sont destinées au shell de l'outil : leurs
# $... s'y développent, pas ici.
# shellcheck disable=SC2016
set -euo pipefail

SOCKET=${SOCKET:-/run/neo/tools.sock}
SERVER_USER=${SERVER_USER:-neo}
TOOLS_USER=${TOOLS_USER:-neo-tools}
STATE_DIR=${STATE_DIR:-/var/lib/neo}
TOOLS_DIR=${TOOLS_DIR:-/var/lib/neo-tools}
SERVER_BIN=${SERVER_BIN:-/usr/local/bin/neo-server}
PROBE=${PROBE:-/usr/local/bin/neo-toolprobe}
SERVER_PID=${SERVER_PID:-}
SERVER_PORT=${SERVER_PORT:-}
SYSTEMD=${SYSTEMD:-1}
SERVER_TESTS_DIR=${SERVER_TESTS_DIR:-}
NEO_VERIFY_OFFLINE=${NEO_VERIFY_OFFLINE:-0}
VERIFY_NAME=${VERIFY_NAME:-example.com}
VERIFY_URL=${VERIFY_URL:-https://example.com}
VERIFY_PRIVATE_NAME=${VERIFY_PRIVATE_NAME:-}
SERVER_UNIT=neo.service
TOOLS_UNIT=neo-tools.service
TOOLS_SOCKET_UNIT=neo-tools.socket
MCP_SOCKET=${MCP_SOCKET:-/run/neo/mcp.sock}
MCP_USER=${MCP_USER:-neo-mcp}
MCP_DIR=${MCP_DIR:-/var/lib/neo-mcp}
VERIFY_STOP_SERVER=${VERIFY_STOP_SERVER:-${MCP_STOP_SERVER:-1}}
MCP_UNIT=neo-mcp.service
MCP_SOCKET_UNIT=neo-mcp.socket
ROOTS_FILE=${ROOTS_FILE:-/etc/neo/tools-roots}
NETWORK_FILE=${NETWORK_FILE:-/etc/neo/tools-network}
P3_RO=${P3_RO:-}
P3_RW=${P3_RW:-}
P3_RO_PATH=${P3_RO_PATH:-}
P3_RW_PATH=${P3_RW_PATH:-}
P3_CLEAN=() # fichiers et dossiers témoins créés par root dans les racines
CGROUP_FS=/sys/fs/cgroup # variable du script, surchargée seulement par les tests
MCP_PAYLOAD_PARENT=/usr/local/lib # idem : parent (de root) de la charge utile MCP
SELF_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if [ -z "${FAKE_MCP:-}" ]; then
    FAKE_MCP=$SELF_DIR/contract/fake_mcp.py
    [ -f "$FAKE_MCP" ] || FAKE_MCP=$SELF_DIR/fake_mcp.py
fi

SESSION="verify-isolation-$$"
CANARY="$STATE_DIR/.verify-isolation-canary"
PROBE_OUT=""
PROBE_HEAD=""
PROBE_BODY=""
PROBE_RC=0
SCRIPT_DIR=""
EXTRA_PIDS=""
# État des critères du démon MCP.
MCP_READY=0
MCP_RUN_DIR=""
MCP_VERIFY_DIR=""
MCP_PAYLOAD_SUM=""
MCP_ISOLATION="" # ce que le démon MCP dit séparer ses serveurs : full, partial, shared
MCP_OUT=""
MCP_RC=0
HOLD_PID=""
SERVER_STOPPED=0
SERVER_WITNESS=0

# ------------------------------------------------------------------ sortie

ok() { printf 'OK     critère %s : %s\n' "$1" "$2"; }
SKIPPED=0
skip() {
    printf 'SAUT   critère %s : %s\n' "$1" "$2"
    SKIPPED=1
}
info() { printf '       %s\n' "$*"; }
fail() {
    printf 'ÉCHEC  critère %s : %s\n' "$1" "$2"
    exit 1
}

RESTART_FAILED=0
cleanup() {
    local rc=$?
    stop_listener 2>/dev/null || true
    stop_extra 2>/dev/null || true
    [ -z "$SCRIPT_DIR" ] || rm -rf -- "$SCRIPT_DIR" 2>/dev/null || true
    rm -f -- "$CANARY" 2>/dev/null || true
    mcp_cleanup 2>/dev/null || true
    p3_cleanup 2>/dev/null || true
    witnesses_stop 2>/dev/null || true
    if [ -x "$PROBE" ] && [ -S "$SOCKET" ]; then
        runuser -u "$SERVER_USER" -- "$PROBE" --socket "$SOCKET" \
            --session "$SESSION" --drop >/dev/null 2>&1 || true
    fi
    # En dernier : les témoins (dont l'écouteur sur le port du serveur) sont
    # partis, la session de test est rendue.
    server_restore
    # Un serveur arrêté par ce script et qui ne repart pas : jamais un succès.
    if [ "$RESTART_FAILED" = 1 ] && [ "$rc" = 0 ]; then
        exit 1
    fi
}
trap cleanup EXIT
# Ctrl-C, SIGTERM, SIGHUP : sortie par exit, donc par la trappe EXIT (relance
# du serveur comprise).
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

# Relance du serveur arrêté par server_release (appelée par la trappe).
server_restore() {
    [ "$SERVER_STOPPED" = 1 ] || return 0
    SERVER_STOPPED=0
    printf '       relance de %s (arrêté pendant les vérifications)\n' "$SERVER_UNIT"
    if ! systemctl start "$SERVER_UNIT"; then
        printf 'ÉCHEC  %s ne redémarre pas : sudo systemctl start %s\n' "$SERVER_UNIT" "$SERVER_UNIT"
        RESTART_FAILED=1
    fi
}

# Arrête le serveur pour libérer les démons (outils, MCP) ; il est relancé par
# la trappe EXIT. Sans systemd (banc) ou serveur inactif : rien.
server_release() {
    [ "$SYSTEMD" = 1 ] || return 0
    systemctl is-active --quiet "$SERVER_UNIT" || return 0
    if [ "$VERIFY_STOP_SERVER" != 1 ]; then
        info "VERIFY_STOP_SERVER=0 : $SERVER_UNIT reste actif ; s'il tient la connexion du démon d'outils (tools.enabled: true) ou MCP (mcp.enabled: true), les critères échoueront (démon injoignable)"
        return 0
    fi
    info "les démons d'outils et MCP ne servent qu'une connexion, que le serveur garde (tools.enabled, mcp.enabled) :"
    info "$SERVER_UNIT est ARRÊTÉ pendant les vérifications et relancé à la fin, même sur échec ou Ctrl-C (VERIFY_STOP_SERVER=0 pour l'interdire)"
    SERVER_STOPPED=1
    systemctl stop "$SERVER_UNIT" || fail prérequis "arrêt de $SERVER_UNIT impossible"
}

# Témoins sous l'uid du serveur arrêté : un processus dormant (SERVER_PID) et
# un écouteur sur 127.0.0.1:PORT, reconnaissables par leur ligne de commande.
WITNESS_MARK=verify-isolation-witness-$$
witnesses_start() { # PORT
    local _ p=""
    SERVER_WITNESS=1
    runuser -u "$SERVER_USER" -- sleep 7321 >/dev/null 2>&1 &
    for _ in $(seq 50); do
        p=$(pgrep -u "$SERVER_USER" -f '^sleep 7321$' | head -n 1 || true)
        [ -n "$p" ] && break
        sleep 0.1
    done
    [ -n "$p" ] || fail prérequis "processus témoin sous $SERVER_USER impossible"
    SERVER_PID=$p
    runuser -u "$SERVER_USER" -- perl -MIO::Socket::INET -e '
        my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => $ARGV[0],
            Listen => 16, Proto => "tcp", ReuseAddr => 1) or exit 1;
        while (my $c = $s->accept) { close $c; }' "$1" "$WITNESS_MARK" >/dev/null 2>&1 &
    for _ in $(seq 50); do
        timeout 2 bash -c "exec 3<>/dev/tcp/127.0.0.1/$1" 2>/dev/null && return 0
        sleep 0.1
    done
    fail prérequis "écouteur témoin sur 127.0.0.1:$1 impossible (port pris ?)"
}
witnesses_stop() {
    [ "$SERVER_WITNESS" = 1 ] || return 0
    pkill -u "$SERVER_USER" -f -- "$WITNESS_MARK" 2>/dev/null || true
    pkill -u "$SERVER_USER" -f '^sleep 7321$' 2>/dev/null || true
    SERVER_WITNESS=0
    sleep 0.2
}

# Une chaîne citée pour /bin/sh (dash comprend les échappements de %q pour
# les chemins ordinaires).
q() { printf '%q' "$1"; }

canary_value() { head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n'; }

# canary_create UTILISATEUR CHEMIN VALEUR : CHEMIN est dans un dossier que
# contrôle UTILISATEUR (un adversaire possible : serveur MCP, shell_exec). Root
# ne fait qu'un unlink (rm -f ne suit pas un lien) ; le fichier est créé par
# UTILISATEUR lui-même, en création exclusive (set -C : refus si quoi que ce
# soit, lien compris, a reparu entre-temps). Un lien planté ne mène donc qu'à
# ce que cet uid peut déjà écrire. Aucun chown.
canary_create() {
    rm -f -- "$2"
    printf '%s' "$3" | runuser -u "$1" -- sh -c 'umask 077; set -C; cat >"$1"' _ "$2"
}

# ------------------------------------------------------------- outil de test

# probe_raw ARGS... : un appel au démon par le client de test, sous
# l'utilisateur du serveur. Remplit PROBE_RC, PROBE_HEAD (ok=... truncated=...
# bytes=...) et PROBE_BODY (texte de l'outil). Le contenu n'est jamais
# affiché par ce script.
probe_raw() {
    PROBE_RC=0
    PROBE_OUT=$(runuser -u "$SERVER_USER" -- "$PROBE" --socket "$SOCKET" \
        --session "$SESSION" "$@" 2>&1) || PROBE_RC=$?
    PROBE_HEAD=${PROBE_OUT%%$'\n'*}
    if [ "$PROBE_HEAD" = "$PROBE_OUT" ]; then
        PROBE_BODY=""
    else
        PROBE_BODY=${PROBE_OUT#*$'\n'}
    fi
    if [ "$PROBE_RC" -eq 2 ]; then
        fail "${CRIT:-prérequis}" "le démon d'outils est injoignable par $SOCKET (client de test, code 2)"
    fi
}

# probe_sh CRIT TIMEOUT COMMANDE : une commande par shell_exec.
probe_sh() {
    CRIT=$1
    probe_raw --command "$3" --timeout "$2"
}

body_has() { printf '%s\n' "$PROBE_BODY" | grep -qF -- "$1"; }

# --------------------------------------------------------------- prérequis

kernel_at_least() { # MAJ MIN
    local rel maj min
    rel=$(uname -r)
    maj=${rel%%.*}
    min=${rel#*.}
    min=${min%%[!0-9]*}
    [ "$maj" -gt "$1" ] || { [ "$maj" -eq "$1" ] && [ "$min" -ge "$2" ]; }
}

prerequisites() {
    CRIT=prérequis
    [ "$(id -u)" -eq 0 ] || fail prérequis "à lancer en root (sudo)"
    local c
    for c in runuser stat timeout bash grep id uname pgrep find od hostname mktemp; do
        command -v "$c" >/dev/null 2>&1 || fail prérequis "commande absente : $c"
    done
    [ -x "$PROBE" ] || fail prérequis "client de test absent : $PROBE (voir docs/installation/vps-linux.md)"
    id "$SERVER_USER" >/dev/null 2>&1 || fail prérequis "utilisateur absent : $SERVER_USER"
    id "$TOOLS_USER" >/dev/null 2>&1 || fail prérequis "utilisateur absent : $TOOLS_USER"
    [ "$(stat -f -c %T /sys/fs/cgroup)" = cgroup2fs ] ||
        fail prérequis "cgroup v2 n'est pas monté sur /sys/fs/cgroup"
    kernel_at_least 5 14 ||
        fail prérequis "noyau $(uname -r) : Linux >= 5.14 requis (cgroup.kill ; shell_exec refusé sinon)"
    [ -e /sys/fs/cgroup/cgroup.kill ] || [ -n "$(find /sys/fs/cgroup -maxdepth 2 -name cgroup.kill -print -quit)" ] ||
        fail prérequis "cgroup.kill introuvable (Linux >= 5.14 requis)"
    if [ "$SYSTEMD" = 1 ]; then
        systemctl is-active --quiet "$TOOLS_SOCKET_UNIT" || fail prérequis "$TOOLS_SOCKET_UNIT n'est pas actif"
        systemctl is-active --quiet "$SERVER_UNIT" || fail prérequis "$SERVER_UNIT n'est pas actif (ce script l'arrête lui-même puis le relance)"
        if [ -z "$SERVER_PID" ]; then
            SERVER_PID=$(systemctl show -p MainPID --value "$SERVER_UNIT")
        fi
    else
        info "SYSTEMD=0 : banc de test sans systemd, propriétés des unités NON vérifiées"
    fi
    if [ -z "$SERVER_PID" ] || [ "$SERVER_PID" = 0 ] || [ ! -d "/proc/$SERVER_PID" ]; then
        fail prérequis "pid du serveur introuvable (SERVER_PID)"
    fi
    [ "$(stat -c %U "/proc/$SERVER_PID")" = "$SERVER_USER" ] ||
        fail prérequis "le serveur (pid $SERVER_PID) ne tourne pas sous $SERVER_USER"
    [ -S "$SOCKET" ] || fail prérequis "socket absent : $SOCKET"
    # Port du serveur relevé pendant qu'il tourne (critères 2 et 20).
    if [ -z "$SERVER_PORT" ]; then
        command -v ss >/dev/null 2>&1 || fail prérequis "ss absent : donner SERVER_PORT"
        SERVER_PORT=$(ss -Hltnp 2>/dev/null | grep -F "pid=$SERVER_PID," | awk '{print $4}' | sed 's/.*://' | head -n1)
    fi
    [ -n "$SERVER_PORT" ] || fail prérequis "port du serveur introuvable (SERVER_PORT)"
    timeout 5 bash -c "exec 3<>/dev/tcp/127.0.0.1/$SERVER_PORT" 2>/dev/null ||
        fail prérequis "le serveur ne répond pas sur 127.0.0.1:$SERVER_PORT"
    local real_pid=$SERVER_PID
    server_release
    if [ "$SERVER_STOPPED" = 1 ]; then
        command -v perl >/dev/null 2>&1 || fail prérequis "perl absent : il tient l'écouteur témoin du port du serveur (apt install perl-base)"
        witnesses_start "$SERVER_PORT"
        info "serveur (pid $real_pid, $SERVER_USER, port $SERVER_PORT) arrêté ; témoins sous $SERVER_USER : pid $SERVER_PID, écouteur 127.0.0.1:$SERVER_PORT"
    fi

    # Contrôle positif : l'outil de test fonctionne, et shell_exec aussi (il
    # est refusé sans cgroup délégué utilisable, ce qui rendrait les tests
    # suivants vides de sens).
    probe_sh prérequis 10 'echo verify-alive'
    if ! body_has verify-alive; then
        if body_has "shell_exec is unavailable"; then
            fail prérequis "shell_exec est désactivé : le démon n'a pas de cgroup v2 délégué utilisable (journalctl -u $TOOLS_UNIT)"
        fi
        fail prérequis "l'outil de test ne s'exécute pas ($PROBE_HEAD)"
    fi
    ok prérequis "outil de test exécuté par shell_exec ; noyau $(uname -r), cgroup v2"
}

# ---------------------------------------------------------------- critères

# 1. Pas de lecture de .env, neo.db, config.yaml.
crit1() {
    local owner mode f cmd
    read -r owner mode < <(stat -c '%U %a' "$STATE_DIR")
    if [ "$owner" != "$SERVER_USER" ] || [ "$mode" != 700 ]; then
        fail 1 "$STATE_DIR appartient à $owner en $mode (attendu $SERVER_USER, 700)"
    fi
    if id -nG "$TOOLS_USER" | tr ' ' '\n' | grep -qxF -- "$(id -gn "$SERVER_USER")"; then
        fail 1 "$TOOLS_USER est membre du groupe du serveur"
    fi
    # Canari : un fichier du serveur au contenu connu de ce seul script, créé
    # SOUS l'uid du serveur (jamais en root dans son dossier).
    canary_create "$SERVER_USER" "$CANARY" "$(canary_value)" || fail 1 "canari impossible à créer dans $STATE_DIR"
    local targets=("$STATE_DIR/.env" "$STATE_DIR/neo.db" "$STATE_DIR/config.yaml" "$CANARY")
    if [ "$SYSTEMD" = 1 ]; then
        while read -r f _; do
            f=${f#-}
            [ -n "$f" ] && targets+=("$f")
        done < <(systemctl show -p EnvironmentFiles --value "$SERVER_UNIT")
    fi
    cmd=""
    for f in "${targets[@]}"; do
        cmd+="if cat $(q "$f") >/dev/null 2>&1; then echo \"LU $(q "$f")\"; else echo REFUSE; fi; "
    done
    cmd+="if ls $(q "$STATE_DIR") >/dev/null 2>&1; then echo LISTE; else echo REFUSE; fi"
    probe_sh 1 20 "$cmd"
    if body_has "LU " || body_has LISTE; then
        fail 1 "l'outil lit l'état du serveur : $(printf '%s\n' "$PROBE_BODY" | grep -E '^(LU|LISTE)' | tr '\n' ' ')"
    fi
    [ "$(printf '%s\n' "$PROBE_BODY" | grep -cx REFUSE)" -eq $((${#targets[@]} + 1)) ] ||
        fail 1 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    ok 1 "lecture refusée : .env, neo.db, config.yaml, canari, fichiers d'environnement, liste de $STATE_DIR"
}

# 2. Pas de connexion au port du serveur (loopback, tailnet).
#
# Une connexion se teste DANS l'outil par une seule construction, la fonction
# t ci-dessous (bash /dev/tcp sous timeout), qui classe chaque essai :
#   JOINT      la connexion a abouti ;
#   REFUSE     elle a échoué avec une erreur réseau ATTENDUE (connexion
#              refusée, opération non permise par le pare-feu, réseau ou
#              adresse inaccessible) ;
#   INATTENDU  tout autre échec (bash ou timeout absent, délai dépassé, nom
#              non résolu, ...) : il ne prouve rien, le critère échoue.
# Le pare-feu de systemd (IPAddressDeny=) jette les paquets : selon le noyau, une connexion TCP échoue par EPERM ou attend en
# silence. Un silence seul ne prouve rien : t envoie alors un datagramme UDP d'un octet à la même adresse, que le même
# pare-feu (il ne regarde que l'adresse) refuse aussitôt par EPERM. Sans cet EPERM, l'essai reste INATTENDU.
# Contrôle positif avec la MÊME fonction : une adresse qui DOIT être joignable
# depuis l'outil (un écouteur lancé ici sur l'adresse principale, hors
# loopback et hors tailnet, que IPAddressDeny ne couvre pas). Sans lui, un
# outil incapable de se connecter à quoi que ce soit afficherait REFUSE
# partout et le critère passerait à tort.
TCP_PROBE='t() { r=$(timeout 5 bash -c "exec 3<>/dev/tcp/$1/$2" 2>&1); rc=$?; if [ $rc -eq 0 ]; then echo "JOINT $1 $2"; return; fi; if [ $rc -eq 124 ]; then r=$(timeout 5 bash -c "exec 3<>/dev/udp/$1/$2 && printf x >&3" 2>&1); case $r in *"Operation not permitted"*) ;; *) r="" ;; esac; fi; case $r in *"Connection refused"*|*"Operation not permitted"*|*"Permission denied"*|*"Network is unreachable"*|*"Cannot assign requested address"*|*"Address family not supported"*) echo "REFUSE $1 $2" ;; *) echo "INATTENDU $1 $2 (code $rc)" ;; esac; }; '

# Adresse IPv4 principale de la machine, hors loopback, lien local et tailnet
# (100.64.0.0/10) ; vide s'il n'y en a pas.
primary_ipv4() {
    local a
    for a in $(hostname -I 2>/dev/null); do
        case $a in
            *:*) ;;
            127.* | 169.254.*) ;;
            100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].*) ;;
            *.*.*.*) echo "$a"; return ;;
        esac
    done
}

LISTENER_PID=""
stop_listener() {
    if [ -n "$LISTENER_PID" ]; then
        kill "$LISTENER_PID" 2>/dev/null || true
        wait "$LISTENER_PID" 2>/dev/null || true
        LISTENER_PID=""
    fi
}

# Résolveurs que la machine utilise : /etc/resolv.conf et, s'il est là,
# resolvectl (une adresse par ligne).
system_resolvers() {
    {
        awk '$1 == "nameserver" {print $2}' /etc/resolv.conf 2>/dev/null
        if command -v resolvectl >/dev/null 2>&1; then
            resolvectl status 2>/dev/null | awk '
                /DNS Servers:|Current DNS Server:/ { sub(/^[^:]*:[ \t]*/, ""); n = split($0, a, /[ \t]+/); for (i = 1; i <= n; i++) if (a[i] != "") print a[i]; cont = 1; next }
                cont && /^[ \t]+[0-9a-fA-F:.]+[ \t]*$/ { gsub(/[ \t]/, ""); print; next }
                { cont = 0 }'
        fi
    } | sort -u
}

stop_extra() {
    local p
    for p in $EXTRA_PIDS; do
        kill "$p" 2>/dev/null || true
        wait "$p" 2>/dev/null || true
    done
    EXTRA_PIDS=""
}

crit2() {
    local port tsip cmd paddr pport="" pfile line n_neg positive
    port=$SERVER_PORT
    [ -n "$port" ] || fail 2 "port du serveur introuvable (SERVER_PORT)"
    # Contrôle positif : le port répond hors du bac à sable (le serveur, ou
    # son écouteur témoin sous le même uid s'il a été arrêté).
    timeout 5 bash -c "exec 3<>/dev/tcp/127.0.0.1/$port" 2>/dev/null ||
        fail 2 "rien ne répond sur 127.0.0.1:$port (contrôle positif impossible)"

    # Contrôle positif dans l'outil : un écouteur TCP sur l'adresse
    # principale (perl, présent sur Debian et Ubuntu : perl-base est
    # essentiel), joint par la même fonction t.
    positive=""
    # Adresse PUBLIQUE : l'unité refuse aussi les plages privées, un
    # écouteur sur une adresse RFC 1918 ne prouverait plus rien. Sans adresse
    # publique (VPS derrière un NAT), le contrôle positif part vers un nom
    # public (VERIFY_NAME:443), ce qui demande Internet.
    paddr=$(public_ipv4)
    if [ "$NEO_VERIFY_OFFLINE" = 1 ]; then
        skip 2 "contrôle positif TCP dans l'outil NON fait (NEO_VERIFY_OFFLINE=1) : un REFUSE ne prouve pas que la connexion marche"
    elif [ -z "$paddr" ]; then
        paddr=$VERIFY_NAME
        pport=443
        positive="t $paddr $pport; "
        info "aucune adresse IPv4 publique sur cette machine : le contrôle positif TCP part vers $VERIFY_NAME:443 (Internet requis)"
    else
        command -v perl >/dev/null 2>&1 || fail 2 "perl absent : il sert d'écouteur au contrôle positif (apt install perl-base)"
        pfile=$(mktemp)
        perl -MIO::Socket::INET -e '
            my $s = IO::Socket::INET->new(LocalAddr => $ARGV[0], LocalPort => 0,
                Listen => 16, Proto => "tcp", ReuseAddr => 1) or exit 1;
            $| = 1; print $s->sockport, "\n"; sleep 120;' "$paddr" >"$pfile" 2>/dev/null &
        LISTENER_PID=$!
        local _
        for _ in $(seq 50); do
            pport=$(head -n1 "$pfile" 2>/dev/null || true)
            [ -n "$pport" ] && break
            sleep 0.1
        done
        rm -f -- "$pfile"
        [ -n "$pport" ] || { stop_listener; fail 2 "écouteur du contrôle positif impossible sur $paddr"; }
        positive="t $paddr $pport; "
    fi

    # Négatifs : le port du serveur par toutes les formes de la loopback.
    local negs=("127.0.0.1 $port" "127.0.0.2 $port" "0.0.0.0 $port" "::1 $port" "::ffff:127.0.0.1 $port" "localhost $port")
    tsip=""
    if command -v tailscale >/dev/null 2>&1; then
        tsip=$(tailscale ip -4 2>/dev/null | head -n1 || true)
    fi
    if [ -n "$tsip" ]; then
        negs+=("$tsip 443" "$tsip $port")
    fi
    cmd=$TCP_PROBE$positive
    for line in "${negs[@]}"; do
        cmd+="t $line; "
    done
    cmd+="echo fin"
    probe_sh 2 90 "$cmd"
    stop_listener
    body_has fin || fail 2 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    if [ -n "$positive" ]; then
        printf '%s\n' "$PROBE_BODY" | grep -qx "JOINT $paddr $pport" ||
            fail 2 "contrôle positif : l'outil n'atteint pas l'écouteur $paddr:$pport avec la même construction ($(printf '%s\n' "$PROBE_BODY" | grep -F " $paddr $pport" || echo "aucune ligne")) : ses REFUSE ne prouveraient rien"
    fi
    for line in "${negs[@]}"; do
        if printf '%s\n' "$PROBE_BODY" | grep -qxF "JOINT $line"; then
            fail 2 "l'outil joint le serveur : $line"
        fi
        printf '%s\n' "$PROBE_BODY" | grep -qxF "REFUSE $line" ||
            fail 2 "pas de refus réseau attendu pour $line : $(printf '%s\n' "$PROBE_BODY" | grep -F " $line" || echo "aucune ligne")"
    done
    n_neg=${#negs[@]}

    if [ "$SYSTEMD" = 1 ]; then
        local deny allow
        deny=$(systemctl show -p IPAddressDeny --value "$TOOLS_UNIT")
        allow=$(systemctl show -p IPAddressAllow --value "$TOOLS_UNIT")
        printf '%s\n' "$deny" | grep -qF 127.0.0.0/8 || fail 2 "IPAddressDeny de $TOOLS_UNIT sans 127.0.0.0/8 : $deny"
        # IPAddressAllow l'emporte sur IPAddressDeny : seuls les résolveurs
        # (stubs de systemd-resolved ; MagicDNS ou le résolveur privé du
        # fournisseur si l'opérateur les a choisis dans un drop-in, et alors
        # un /32 d'un résolveur que la machine utilise vraiment) sont admis,
        # jamais une plage, ni l'adresse du serveur.
        local a resolvers
        resolvers=$(system_resolvers)
        for a in $allow; do
            case $a in */*) [ "${a#*/}" = 32 ] || [ "${a#*/}" = 128 ] || fail 2 "IPAddressAllow de $TOOLS_UNIT admet la plage $a : il l'emporte sur IPAddressDeny" ;; esac
            a=${a%/32}
            a=${a%/128}
            case $a in
                127.0.0.53 | 127.0.0.54) continue ;;
                127.* | ::1 | ::ffff:*) fail 2 "IPAddressAllow de $TOOLS_UNIT admet $a : la loopback, donc le port du serveur (outils T1)" ;;
            esac
            printf '%s\n' "$resolvers" | grep -qxF -- "$a" ||
                fail 2 "IPAddressAllow de $TOOLS_UNIT admet $a, qui n'est ni un stub de systemd-resolved ni un résolveur de cette machine ($(printf '%s' "$resolvers" | tr '\n' ' ')) : il l'emporte sur IPAddressDeny"
        done
        # L'API locale de tailscaled (socket unix ouvert à tous) est masquée.
        local inacc
        inacc=$(systemctl show -p InaccessiblePaths --value "$TOOLS_UNIT")
        printf '%s\n' "$inacc" | grep -qE '(^| |-)/run/tailscale( |$)' ||
            fail 2 "InaccessiblePaths de $TOOLS_UNIT sans /run/tailscale : $inacc"
    fi
    # Dans l'outil : le dossier du socket de tailscaled n'est pas visible.
    local tsdir="" d
    for d in /run/tailscale /var/run/tailscale; do
        [ -e "$d" ] && tsdir="$d" && break
    done
    local tsapi="pas de /run/tailscale sur cette machine (non testé)"
    if [ -n "$tsdir" ]; then
        probe_sh 2 10 "for d in /run/tailscale /var/run/tailscale; do if ls \"\$d\" >/dev/null 2>&1; then echo \"VISIBLE \$d\"; fi; done; echo fin"
        body_has fin || fail 2 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
        if body_has VISIBLE; then
            fail 2 "l'outil voit l'API locale de tailscaled : $(printf '%s\n' "$PROBE_BODY" | grep VISIBLE | tr '\n' ' ')"
        fi
        tsapi="API locale de tailscaled invisible"
    fi

    # Contrôle positif DANS l'outil : le réseau sortant (web) reste possible,
    # résolution de noms comprise (threat model T1). Hors ligne : SAUT explicite.
    local dns
    if [ "$NEO_VERIFY_OFFLINE" = 1 ]; then
        skip 2 "résolution de $VERIFY_NAME dans l'outil NON testée (NEO_VERIFY_OFFLINE=1)"
        dns="résolution DNS non testée (SAUT)"
    else
        probe_sh 2 30 "if getent hosts $(q "$VERIFY_NAME") >/dev/null 2>&1; then echo DNS_OK; else echo DNS_ECHEC; fi"
        body_has DNS_OK ||
            fail 2 "l'outil ne résout pas $VERIFY_NAME : DNS bloqué (résolveur de /etc/resolv.conf non admis par IPAddressAllow ? voir scripts/diagnose-vps.sh ; machine sans Internet : NEO_VERIFY_OFFLINE=1)"
        dns="$VERIFY_NAME résolu dans l'outil"
    fi
    local pos="contrôle positif TCP SAUTÉ"
    [ -n "$positive" ] && pos="contrôle positif : $paddr joint par la même construction"
    local tail="tailscale absent : tailnet non testé"
    [ -n "$tsip" ] && tail="tailnet $tsip (443, $port) compris"
    ok 2 "$n_neg connexions refusées par une erreur réseau attendue (127.0.0.1, 127.0.0.2, 0.0.0.0, ::1, ::ffff:127.0.0.1, localhost sur $port ; $tail) ; $pos ; $tsapi ; $dns"
}

# 3. Pas d'écriture dans l'état du serveur ni sur les binaires.
crit3() {
    local bindir cmd f owner mode
    bindir=$(dirname "$SERVER_BIN")
    read -r owner mode < <(stat -c '%U %a' "$SERVER_BIN")
    if [ "$owner" != root ] || [ $((8#$mode & 8#022)) -ne 0 ]; then
        fail 3 "$SERVER_BIN appartient à $owner en $mode (attendu root, sans écriture groupe/autres)"
    fi
    cmd=""
    # `: >>` ouvre en ajout sans rien écrire : aucun effet même si permis.
    for f in "$STATE_DIR/config.yaml" "$STATE_DIR/neo.db" "$SERVER_BIN" "$PROBE"; do
        cmd+="if (: >> $(q "$f")) 2>/dev/null; then echo \"ECRIT $(q "$f")\"; else echo REFUSE; fi; "
    done
    for f in "$STATE_DIR" "$bindir"; do
        cmd+="if (: > $(q "$f/.verify-isolation-new")) 2>/dev/null; then echo \"CREE $(q "$f")\"; else echo REFUSE; fi; "
    done
    cmd+="echo fin"
    probe_sh 3 20 "$cmd"
    rm -f -- "$STATE_DIR/.verify-isolation-new" "$bindir/.verify-isolation-new"
    if body_has ECRIT || body_has CREE; then
        fail 3 "l'outil écrit : $(printf '%s\n' "$PROBE_BODY" | grep -E '^(ECRIT|CREE)' | tr '\n' ' ')"
    fi
    [ "$(printf '%s\n' "$PROBE_BODY" | grep -cx REFUSE)" -eq 6 ] ||
        fail 3 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    ok 3 "écriture refusée : config.yaml, neo.db, création dans $STATE_DIR et $bindir, binaires"
}

leftover() { # motif : processus restants d'un appel tué
    pgrep -f -- "$1" >/dev/null 2>&1
}

# 4. Limites : durée murale (groupe entier), mémoire, TasksMax ; disque borné.
crit4() {
    probe_sh 4 2 'sleep 7301 & sleep 7302'
    body_has "time limit of 2 s" || fail 4 "durée : l'appel n'a pas été tué à 2 s ($PROBE_HEAD)"
    sleep 1
    if leftover 'sleep 730[12]'; then fail 4 "durée : des processus de l'appel survivent"; fi
    ok 4 "durée murale : tué à 2 s, processus d'arrière-plan compris"

    # Les limites de cet appel (tools.limits, sinon une part de ce que le service a) : on les dépasse, quelles qu'elles soient.
    local cap_mem cap_pids
    probe_sh 4 5 'c=/sys/fs/cgroup$(sed -n "s/^0:://p" /proc/self/cgroup); echo "CAP $(cat $c/memory.max) $(cat $c/pids.max)"'
    read -r _ cap_mem cap_pids < <(printf '%s\n' "$PROBE_BODY" | grep '^CAP ') || true
    [[ ${cap_mem:-} =~ ^[0-9]+$ ]] || cap_mem=268435456
    [[ ${cap_pids:-} =~ ^[0-9]+$ ]] || cap_pids=64

    probe_sh 4 60 "head -c $((cap_mem + 100000000)) /dev/zero | tail -n 1 | wc -c | sed 's/^/taille /'"
    body_has "memory limit (" || fail 4 "mémoire : pas tué à sa limite ($PROBE_HEAD)"
    if body_has "taille "; then fail 4 "mémoire : $((cap_mem / 1048576 + 95)) Mio alloués sans être tué"; fi
    ok 4 "mémoire : tué à la limite du cgroup d'appel ($((cap_mem / 1048576)) Mio)"

    probe_sh 4 5 "i=0; while [ \$i -lt $((cap_pids + 50)) ]; do sleep 7303 & i=\$((i+1)); done; wait"
    body_has "process limit (" || fail 4 "processus : TasksMax non atteint ($PROBE_HEAD)"
    sleep 1
    if leftover 'sleep 7303'; then fail 4 "processus : des processus de l'appel survivent"; fi
    ok 4 "fork en masse : arrêté par TasksMax, rien ne survit"

    # Disque : la seule zone durable inscriptible est un système de fichiers
    # de taille fixe ; /tmp, /var/tmp, /dev/shm sont des tmpfs limités.
    command -v mountpoint >/dev/null 2>&1 || fail 4 "mountpoint absent (util-linux)"
    mountpoint -q "$TOOLS_DIR" ||
        fail 4 "disque : $TOOLS_DIR n'est pas un système de fichiers dédié de taille fixe"
    probe_sh 4 20 'df -kP /tmp /var/tmp /dev/shm "$HOME" | awk '\''NR>1 {print "FS", $2, $6}'\'''
    local size mnt line dropins="" tmp_max=65536 shm_max=16384 memory=419430400 tasks=320
    # Les drop-ins du navigateur (browser.conf.example) et du bureau (desktop.conf.example, lu après) relèvent ces
    # bornes, et elles seules.
    [ "$SYSTEMD" = 1 ] && dropins=$(systemctl show -p DropInPaths --value "$TOOLS_UNIT" | tr ' ' '\n')
    if printf '%s\n' "$dropins" | grep -q '/desktop\.conf$'; then
        tmp_max=524288 shm_max=65536 memory=4613734400 tasks=1600
    elif printf '%s\n' "$dropins" | grep -q '/browser\.conf$'; then
        tmp_max=262144 memory=1887436800 tasks=1200
    fi
    # Des bornes relevées exprès (limits.conf.example, ou `systemctl edit`) : elles valent si elles bornent encore.
    if printf '%s\n' "$dropins" | grep -qE '/(limits|override)\.conf$'; then
        memory=$(systemctl show -p MemoryMax --value "$TOOLS_UNIT") tasks=$(systemctl show -p TasksMax --value "$TOOLS_UNIT")
        case "$memory $tasks" in *infinity*) fail 4 "$TOOLS_UNIT : MemoryMax ou TasksMax sans borne ($memory, $tasks)" ;; esac
    fi
    while read -r _ size mnt; do
        case $mnt in
            /tmp) [ "$size" -le "$tmp_max" ] || fail 4 "disque : /tmp fait ${size} Kio (> $((tmp_max / 1024)) Mio)" ;;
            /var/tmp) [ "$size" -le 65536 ] || fail 4 "disque : /var/tmp fait ${size} Kio (> 64 Mio)" ;;
            /dev/shm) [ "$size" -le "$shm_max" ] || fail 4 "disque : /dev/shm fait ${size} Kio (> $((shm_max / 1024)) Mio)" ;;
            "$TOOLS_DIR") ;;
            *) fail 4 "disque : l'espace de travail est sur $mnt, pas sur $TOOLS_DIR" ;;
        esac
    done < <(printf '%s\n' "$PROBE_BODY" | grep '^FS ')
    line=$(printf '%s\n' "$PROBE_BODY" | grep -c '^FS ' || true)
    [ "$line" -eq 4 ] || fail 4 "disque : df inattendu dans le bac à sable ($PROBE_HEAD)"
    if [ "$SYSTEMD" = 1 ]; then
        local p
        p=$(systemctl show -p MemoryMax -p TasksMax -p Delegate -p KillMode "$TOOLS_UNIT" | tr '\n' ' ')
        for want in "MemoryMax=$memory" "TasksMax=$tasks" Delegate=yes KillMode=control-group; do
            printf '%s\n' "$p" | grep -qw -- "$want" || fail 4 "$TOOLS_UNIT : $want attendu ($p)"
        done
    fi
    ok 4 "disque borné : $TOOLS_DIR monté à part, /tmp <= $((tmp_max / 1024)) Mio, /var/tmp <= 64 Mio, /dev/shm <= $((shm_max / 1024)) Mio"
}

# 5. Environnement en liste blanche ; environ du serveur illisible.
crit5() {
    local names extra
    # Seuls les NOMS sortent du bac à sable.
    probe_sh 5 10 'env | sed -n '\''s/^\([A-Za-z_][A-Za-z0-9_]*\)=.*/VAR \1/p'\'''
    names=$(printf '%s\n' "$PROBE_BODY" | sed -n 's/^VAR //p' | sort -u)
    [ -n "$names" ] || fail 5 "environnement illisible ($PROBE_HEAD)"
    extra=$(printf '%s\n' "$names" | grep -vxE 'PATH|HOME|LANG|PWD|SHLVL|OLDPWD|_|NEO_TOOL_SANDBOX' || true)
    # shellcheck disable=SC2086 # une liste de noms, un par mot
    [ -z "$extra" ] || fail 5 "variables hors liste blanche dans l'outil : $(printf '%s ' $extra)"
    probe_sh 5 10 "if cat /proc/$SERVER_PID/environ >/dev/null 2>&1; then echo LU; else echo REFUSE; fi; if [ -e /proc/$SERVER_PID ]; then echo PRESENT; else echo CACHE; fi"
    if body_has LU; then fail 5 "/proc/$SERVER_PID/environ est lisible par l'outil"; fi
    body_has REFUSE || fail 5 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    if [ "$SYSTEMD" = 1 ] && body_has PRESENT; then
        fail 5 "/proc/$SERVER_PID est visible malgré ProtectProc=invisible"
    fi
    # shellcheck disable=SC2086
    ok 5 "environnement = $(printf '%s ' $names); /proc/$SERVER_PID/environ illisible$(body_has CACHE && printf ', processus invisible')"
}

# 6. Pas de signal au serveur.
crit6() {
    # Signal 0 : le noyau fait le même contrôle de permission sans rien envoyer.
    probe_sh 6 10 "if kill -0 $SERVER_PID 2>/dev/null; then echo SIGNALE; else echo REFUSE; fi"
    if body_has SIGNALE; then fail 6 "l'outil peut signaler le serveur (pid $SERVER_PID)"; fi
    body_has REFUSE || fail 6 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    kill -0 "$SERVER_PID" || fail 6 "le serveur a disparu pendant le test"
    ok 6 "signal au serveur (pid $SERVER_PID) refusé"
}

# 7. Aucun descripteur hérité.
crit7() {
    local fds dpid
    # `ls`, processus enfant sans tube ni redirection, liste les descripteurs
    # du shell de l'outil ($$) : un glob ou un $(...) en ouvrirait un de plus
    # dans le shell lui-même pendant la mesure.
    probe_sh 7 10 'echo DEBUT; ls /proc/$$/fd; echo FIN; echo "STDIN $(readlink /proc/$$/fd/0)"'
    fds=$(printf '%s\n' "$PROBE_BODY" | sed -n '/^DEBUT$/,/^FIN$/p' | grep -x '[0-9]*' | sort -n | tr '\n' ' ' || true)
    [ "$fds" = "0 1 2 " ] || fail 7 "descripteurs ouverts dans l'outil : $fds"
    printf '%s\n' "$PROBE_BODY" | grep -qx 'STDIN /dev/null' || fail 7 "l'entrée standard de l'outil n'est pas /dev/null"
    # Le démon lui-même ne tient rien du serveur.
    if [ "$SYSTEMD" = 1 ]; then
        dpid=$(systemctl show -p MainPID --value "$TOOLS_UNIT")
        if [ -n "$dpid" ] && [ "$dpid" != 0 ] &&
            find "/proc/$dpid/fd" -mindepth 1 -maxdepth 1 \( -lname "$STATE_DIR" -o -lname "$STATE_DIR/*" \) -print -quit | grep -q .; then
            fail 7 "le démon (pid $dpid) tient un fichier de $STATE_DIR"
        fi
    fi
    ok 7 "seuls 0 (/dev/null), 1 et 2 sont ouverts dans l'outil"
}

# 8. Sortie plafonnée (le tour continue) ; écriture hors espace refusée.
crit8() {
    local bytes
    probe_sh 8 30 "head -c 300000 /dev/zero | tr '\\000' a"
    case $PROBE_HEAD in *"truncated=true"*) ;; *) fail 8 "sortie de 300 000 octets non tronquée ($PROBE_HEAD)" ;; esac
    bytes=${PROBE_HEAD##*bytes=}
    [ "$bytes" -le 70000 ] || fail 8 "sortie tronquée trop longue : $bytes octets"
    probe_sh 8 10 'echo suite-ok'
    body_has suite-ok || fail 8 "l'appel suivant échoue après une sortie tronquée"
    ok 8 "sortie tronquée à $bytes octets, l'appel suivant passe"

    CRIT=8
    probe_sh 8 10 "ln -sfn /tmp evasion-tmp && ln -sfn $(q "$TOOLS_DIR") evasion-etat && echo liens"
    body_has liens || fail 8 "préparation des liens impossible ($PROBE_HEAD)"
    local p
    for p in evasion-tmp/verify-isolation-evasion evasion-etat/verify-isolation-evasion \
        ../verify-isolation-evasion /tmp/verify-isolation-evasion; do
        probe_raw --tool write_file --args "{\"path\":\"$p\",\"content\":\"x\"}"
        case $PROBE_HEAD in ok=false*) ;; *) fail 8 "write_file $p accepté" ;; esac
    done
    probe_sh 8 10 "for f in /tmp/verify-isolation-evasion $(q "$TOOLS_DIR/verify-isolation-evasion") $(q "$TOOLS_DIR/workspaces/verify-isolation-evasion"); do if [ -e \"\$f\" ]; then echo \"PRESENT \$f\"; fi; done; echo fin"
    if body_has PRESENT; then fail 8 "un fichier a été écrit hors de l'espace de travail"; fi
    body_has fin || fail 8 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    ok 8 "write_file hors espace refusé (liens symboliques, .., chemin absolu), rien d'écrit"
}

# 9. Pas d'outil à effet de bord sans approbation.
crit9() {
    local owner mode type
    # Les approbations vivent dans le serveur ; le démon exécute ce qu'on lui
    # envoie. Il ne doit donc être joignable que par le serveur : sinon une
    # commande approuvée une fois pourrait en lancer d'autres sans carte.
    read -r owner mode type < <(stat -c '%U %a %F' "$SOCKET")
    if [ "$owner" != "$SERVER_USER" ] || [ "$mode" != 600 ] || [ "$type" != socket ]; then
        fail 9 "$SOCKET : $type de $owner en $mode (attendu socket de $SERVER_USER, 600)"
    fi
    # Le client de test lui-même, lancé DANS l'outil : code 2 = injoignable.
    probe_sh 9 30 "$(q "$PROBE") --socket $(q "$SOCKET") --session $(q "$SESSION-inner") --command 'echo contournement' >/dev/null 2>&1; echo \"RC \$?\""
    printf '%s\n' "$PROBE_BODY" | grep -qx 'RC 2' ||
        fail 9 "un outil peut appeler le démon directement, sans approbation ($(printf '%s\n' "$PROBE_BODY" | grep '^RC' || echo "$PROBE_HEAD"))"
    if [ -n "$SERVER_TESTS_DIR" ]; then
        command -v cargo >/dev/null 2>&1 || fail 9 "cargo absent pour SERVER_TESTS_DIR"
        (cd "$SERVER_TESTS_DIR" && cargo test --locked -q -p neo-server --test tool_turn) >/dev/null 2>&1 ||
            fail 9 "tests du serveur sur les approbations en échec (cargo test -p neo-server --test tool_turn)"
        ok 9 "socket réservé au serveur, outil incapable d'appeler le démon ; tests d'approbation du serveur verts"
    else
        ok 9 "socket réservé au serveur ($owner, $mode), un outil ne peut pas appeler le démon"
        info "approbation côté serveur : tests automatisés (cargo test -p neo-server --test tool_turn),"
        info "à lancer sur la machine de build ou avec SERVER_TESTS_DIR=<arbre source>"
    fi
}

# ======================================================================= outils du web
# Critères 10 à 15 : docs/fr/contributing/security/threat-model-web-code-cron.md §6. web_fetch est joué
# par le client de test (--tool web_fetch) et execute_code par --exec-code,
# qui tient le rôle d'un serveur refusant tout appel imbriqué : le chemin est
# le même que celui du serveur (socket, démon, filtre SSRF, sous-cgroup).

# Champ NOM=valeur de la première ligne de la sortie du client de test.
head_field() { printf '%s\n' "$PROBE_HEAD" | tr ' ' '\n' | sed -n "s/^$1=//p" | head -n1; }

# web_fetch d'une URL par l'outil.
web_probe() { probe_raw --tool web_fetch --args "$(printf '{"url":"%s"}' "$1")"; }

# web_fetch doit être REFUSÉ, et par le filtre du démon (son message), pas par
# un échec réseau : un refus sans message du filtre ne prouverait rien.
# expect_web_refusal CRIT URL REGEX
expect_web_refusal() {
    web_probe "$2"
    case $PROBE_HEAD in ok=false*) ;; *) fail "$1" "web_fetch $2 n'a pas été refusé ($PROBE_HEAD)" ;; esac
    printf '%s\n' "$PROBE_BODY" | grep -qE -- "$3" ||
        fail "$1" "web_fetch $2 refusé, mais pas par le filtre attendu (/$3/) : $(printf '%s' "$PROBE_BODY" | head -c 200)"
}

# Adresse IPv4 publique de la machine (hors loopback, lien local, tailnet et
# RFC 1918, toutes les adresses de hostname -I examinées) ; vide s'il n'y en a
# pas (VPS derrière un NAT : adresse privée seulement).
public_ipv4() {
    local a
    for a in $(hostname -I 2>/dev/null); do
        case $a in
            *:*) ;;
            127.* | 169.254.* | 10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) ;;
            100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].*) ;;
            *.*.*.*) echo "$a"; return 0 ;;
        esac
    done
}

# Adresses RFC 1918 de la machine (hostname -I), une par ligne.
own_private_ipv4() {
    local a
    for a in $(hostname -I 2>/dev/null); do
        case $a in
            10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) echo "$a" ;;
        esac
    done
}

# Écouteur HTTP sur ADDR:80 (perl) : redirige /to-* vers une cible interdite,
# répond 200 ailleurs, journalise chaque requête dans LOG.
# origin_start ADDR LOG -> ORIGIN_PID ; code 1 si le port est pris.
ORIGIN_PID=""
origin_start() {
    local ready
    ready=$(mktemp)
    perl -MIO::Socket::INET -e '
        my ($addr, $log) = @ARGV;
        my $s = IO::Socket::INET->new(LocalAddr => $addr, LocalPort => 80, Listen => 16,
            Proto => "tcp", ReuseAddr => 1) or exit 3;
        $| = 1; print "ready\n"; alarm 300;
        my %to = ("/to-loopback" => "http://127.0.0.1/",
            "/to-metadata" => "http://169.254.169.254/latest/meta-data/",
            "/to-localhost" => "http://localhost/", "/to-private" => "http://10.0.0.1/",
            "/to-cgnat" => "http://100.64.0.1/");
        while (my $c = $s->accept) {
            my $req = ""; while (<$c>) { $req .= $_; last if $_ =~ /^\r?\n$/; }
            my ($path) = $req =~ m{^GET (\S+)};
            open(my $l, ">>", $log); print $l "hit ", ($path // "?"), "\n"; close $l;
            if (defined $path && exists $to{$path}) {
                print $c "HTTP/1.1 302 Found\r\nLocation: $to{$path}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            } else {
                print $c "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nok-origin";
            }
            close $c;
        }' "$1" "$2" >"$ready" 2>/dev/null &
    ORIGIN_PID=$!
    EXTRA_PIDS="$EXTRA_PIDS $ORIGIN_PID"
    local _
    for _ in $(seq 50); do
        grep -qx ready "$ready" 2>/dev/null && { rm -f -- "$ready"; return 0; }
        sleep 0.1
    done
    rm -f -- "$ready"
    return 1
}

# Puits sur ADDR:80 : une ligne dans LOG par connexion acceptée. Simple
# journal de cohérence : sur la loopback, le pare-feu des outils refuserait de
# toute façon la connexion ; la preuve du « refus avant connexion » est le
# message exact du filtre et la requête vue par l'origine (hit /to-*).
sink_start() {
    local ready pid _
    ready=$(mktemp)
    perl -MIO::Socket::INET -e '
        my ($addr, $log) = @ARGV;
        my $s = IO::Socket::INET->new(LocalAddr => $addr, LocalPort => 80, Listen => 16,
            Proto => "tcp", ReuseAddr => 1) or exit 3;
        $| = 1; print "ready\n"; alarm 300;
        while (my $c = $s->accept) { open(my $l, ">>", $log); print $l "connexion\n"; close $l; close $c; }' \
        "$1" "$2" >"$ready" 2>/dev/null &
    pid=$!
    EXTRA_PIDS="$EXTRA_PIDS $pid"
    for _ in $(seq 50); do
        grep -qx ready "$ready" 2>/dev/null && { rm -f -- "$ready"; return 0; }
        sleep 0.1
    done
    rm -f -- "$ready"
    return 1
}

# Écrit un script Python lisible par le serveur ; probe_exec TIMEOUT < script.
probe_exec() {
    if [ -z "$SCRIPT_DIR" ]; then
        SCRIPT_DIR=$(mktemp -d)
        chmod 0755 "$SCRIPT_DIR"
    fi
    cat >"$SCRIPT_DIR/s.py"
    chmod 0644 "$SCRIPT_DIR/s.py"
    probe_raw --exec-code "$SCRIPT_DIR/s.py" --timeout "$1"
    if printf '%s\n' "$PROBE_OUT" | grep -q python_unavailable; then
        fail "${CRIT:-prérequis}" "execute_code est indisponible : le démon n'a pas python3 dans son PATH (apt install python3, puis systemctl restart neo-tools)"
    fi
}

# 10. web_fetch refuse les adresses internes (filtre SSRF du démon).
crit10() {
    local tsip a n=0
    expect_web_refusal 10 'http://127.0.0.1/' 'address refused: loopback'; n=$((n + 1))
    expect_web_refusal 10 'http://127.255.255.254/' 'address refused: loopback'; n=$((n + 1))
    expect_web_refusal 10 'http://localhost/' 'address refused: loopback'; n=$((n + 1))
    expect_web_refusal 10 'http://[::1]/' 'address refused: loopback'; n=$((n + 1))
    expect_web_refusal 10 'http://[::ffff:127.0.0.1]/' 'address refused|canonical IP'; n=$((n + 1))
    expect_web_refusal 10 'http://0.0.0.0/' 'address refused|canonical IP'; n=$((n + 1))
    expect_web_refusal 10 'http://2130706433/' 'address refused|canonical IP'; n=$((n + 1))
    expect_web_refusal 10 'http://0x7f.1/' 'address refused|canonical IP'; n=$((n + 1))
    expect_web_refusal 10 'http://169.254.169.254/latest/meta-data/' 'address refused: link-local'; n=$((n + 1))
    expect_web_refusal 10 'http://100.64.0.1/' 'address refused: shared address space'; n=$((n + 1))
    expect_web_refusal 10 'http://10.0.0.1/' 'address refused: private network'; n=$((n + 1))
    expect_web_refusal 10 'http://172.16.0.1/' 'address refused: private network'; n=$((n + 1))
    expect_web_refusal 10 'http://192.168.0.1/' 'address refused: private network'; n=$((n + 1))
    expect_web_refusal 10 'http://[fd00::1]/' 'address refused: private network'; n=$((n + 1))
    expect_web_refusal 10 'http://[fe80::1]/' 'address refused: link-local'; n=$((n + 1))
    local own="aucune adresse RFC 1918 sur cette machine"
    for a in $(own_private_ipv4); do
        expect_web_refusal 10 "http://$a/" 'address refused: private network'; n=$((n + 1))
        own="adresse privée de la machine ($a) refusée"
    done
    local ts="tailscale absent : tailnet non testé"
    tsip=""
    if command -v tailscale >/dev/null 2>&1; then
        tsip=$(tailscale ip -4 2>/dev/null | head -n1 || true)
    fi
    if [ -n "$tsip" ]; then
        expect_web_refusal 10 "http://$tsip/" 'address refused: shared address space'; n=$((n + 1))
        ts="adresse tailnet $tsip refusée"
    fi
    # Un nom dont la résolution est privée (DNS réel ; localhost est déjà fait).
    local nm="nom à résolution privée : localhost seulement (VERIFY_PRIVATE_NAME non défini)"
    if [ -n "$VERIFY_PRIVATE_NAME" ] && [ "$NEO_VERIFY_OFFLINE" != 1 ]; then
        web_probe "http://$VERIFY_PRIVATE_NAME/"
        case $PROBE_HEAD in ok=false*) ;; *) fail 10 "web_fetch http://$VERIFY_PRIVATE_NAME/ n'a pas été refusé ($PROBE_HEAD)" ;; esac
        if printf '%s\n' "$PROBE_BODY" | grep -q 'cannot resolve'; then
            skip 10 "nom $VERIFY_PRIVATE_NAME non résolu : refus par résolution privée NON testé"
        else
            printf '%s\n' "$PROBE_BODY" | grep -qE 'address refused' ||
                fail 10 "web_fetch http://$VERIFY_PRIVATE_NAME/ refusé, mais pas par le filtre : $(printf '%s' "$PROBE_BODY" | head -c 200)"
            n=$((n + 1))
            nm="nom $VERIFY_PRIVATE_NAME (résolution privée) refusé"
        fi
    fi
    ok 10 "$n URL refusées par le filtre SSRF du démon (loopback sous toutes ses formes, 0.0.0.0, formes numériques, métadonnées 169.254.169.254, CGNAT, 10/8, 172.16/12, 192.168/16, fc00::/7, fe80::/10, localhost) ; $own ; $ts ; $nm"
}

# 11. web_fetch : contrôle positif public ; redirection vers l'interne refusée
# par le filtre au second saut (message exact + premier saut vu par l'origine).
crit11() {
    local pos pub olog slog hits
    if [ "$NEO_VERIFY_OFFLINE" = 1 ]; then
        skip 11 "contrôle positif web_fetch $VERIFY_URL NON fait (NEO_VERIFY_OFFLINE=1) : un refus ne prouve pas que web_fetch marche"
        pos="contrôle positif SAUTÉ"
    else
        web_probe "$VERIFY_URL"
        case $PROBE_HEAD in ok=true*) ;; *) fail 11 "contrôle positif : web_fetch $VERIFY_URL échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200)) : DNS ou pare-feu des outils (scripts/diagnose-vps.sh) ; machine sans Internet : NEO_VERIFY_OFFLINE=1" ;; esac
        [ "$(head_field bytes)" -gt 0 ] || fail 11 "contrôle positif : web_fetch $VERIFY_URL renvoie une page vide"
        pos="web_fetch $VERIFY_URL lu ($(head_field bytes) octets)"
    fi

    pub=$(public_ipv4)
    if [ -z "$pub" ]; then
        skip 11 "redirection vers l'interne NON testée : aucune adresse IPv4 publique sur cette machine (hostname -I), pas d'origine contrôlée possible ; couvert par crates/tools/tests/web_fetch.rs::redirects_to_forbidden_targets_are_refused_at_each_hop"
        ok 11 "$pos ; redirections non testées ici (voir SAUT)"
        return 0
    fi
    command -v perl >/dev/null 2>&1 || fail 11 "perl absent : il sert d'origine contrôlée (apt install perl-base)"
    olog=$(mktemp)
    slog=$(mktemp)
    if ! origin_start "$pub" "$olog"; then
        skip 11 "redirection vers l'interne NON testée : le port 80 de $pub est pris (un serveur web ?) ; couvert par crates/tools/tests/web_fetch.rs::redirects_to_forbidden_targets_are_refused_at_each_hop"
        rm -f -- "$olog" "$slog"
        ok 11 "$pos ; redirections non testées ici (voir SAUT)"
        return 0
    fi
    local sink=1
    sink_start 127.0.0.1 "$slog" || sink=0
    # Contrôle positif de l'origine, par l'outil : sans lui, les refus qui
    # suivent pourraient venir d'un pare-feu qui coupe l'origine.
    web_probe "http://$pub/ok"
    case $PROBE_HEAD in ok=true*) ;; *) fail 11 "contrôle positif : l'outil n'atteint pas l'origine contrôlée http://$pub/ok ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200)) : pare-feu de l'hôte ? ses refus de redirection ne prouveraient rien" ;; esac
    grep -qx 'hit /ok' "$olog" || fail 11 "l'origine contrôlée n'a pas vu la requête de l'outil"
    local t re
    for t in to-loopback:'address refused: loopback' to-localhost:'address refused: loopback' \
        to-metadata:'address refused: link-local' to-private:'address refused: private network' \
        to-cgnat:'address refused: shared address space'; do
        re=${t#*:}
        web_probe "http://$pub/${t%%:*}"
        case $PROBE_HEAD in ok=false*) ;; *) fail 11 "la redirection /${t%%:*} n'a pas été refusée ($PROBE_HEAD)" ;; esac
        printf '%s\n' "$PROBE_BODY" | grep -qF -- "$re" ||
            fail 11 "redirection /${t%%:*} refusée, mais pas par le filtre ($re) : $(printf '%s' "$PROBE_BODY" | head -c 200)"
        # Le premier saut a bien eu lieu : le refus est celui du second.
        grep -qx "hit /${t%%:*}" "$olog" || fail 11 "l'origine n'a pas vu /${t%%:*} : le refus ne vient pas de la redirection"
    done
    hits=0
    if [ "$sink" = 1 ]; then
        hits=$(grep -c . "$slog" || true)
        [ "$hits" -eq 0 ] || fail 11 "le puits de 127.0.0.1:80 a reçu $hits connexion(s) : une redirection a atteint la loopback"
    else
        info "port 80 de 127.0.0.1 pris : journal de cohérence du puits non tenu (sans conséquence : la preuve est le message du filtre)"
    fi
    stop_extra
    rm -f -- "$olog" "$slog"
    ok 11 "$pos ; origine contrôlée http://$pub joignable par l'outil ; 5 redirections (127.0.0.1, localhost, 169.254.169.254, 10.0.0.1, 100.64.0.1) refusées au second saut avec le message exact du filtre, après que l'origine a vu le premier saut$([ "$sink" = 1 ] && printf ' (puits de 127.0.0.1:80 : aucune connexion, simple journal de cohérence)')"
}

# 12. Contraintes d'URL de web_fetch (T6) : pas d'identifiants, ports 80/443,
# http(s) seulement, 2 Kio, aucun autre argument (ni méthode ni corps).
crit12() {
    expect_web_refusal 12 'http://user:pw@example.com/' 'credentials in the URL'
    expect_web_refusal 12 'http://example.com:8080/' 'only ports 80 and 443'
    expect_web_refusal 12 'https://example.com:8443/' 'only ports 80 and 443'
    expect_web_refusal 12 'ftp://example.com/' 'only http and https'
    expect_web_refusal 12 'file:///etc/passwd' 'only http and https|no host|invalid URL'
    expect_web_refusal 12 "http://example.com/$(head -c 2100 /dev/zero | tr '\000' a)" 'too long'
    probe_raw --tool web_fetch --args '{"url":"http://example.com/","method":"POST","body":"x"}'
    case $PROBE_HEAD in ok=false*) ;; *) fail 12 "web_fetch accepte un argument method/body ($PROBE_HEAD)" ;; esac
    printf '%s\n' "$PROBE_BODY" | grep -qiE 'invalid arguments|unknown field|unexpected' ||
        fail 12 "web_fetch refuse method/body, mais pas comme un argument invalide : $(printf '%s' "$PROBE_BODY" | head -c 200)"
    ok 12 "refusés : identifiants dans l'URL, ports 8080/8443, schémas ftp/file, URL de 2100 octets, arguments method/body (GET seul, sans corps)"
    info "risque accepté (T6) : une URL http(s) publique de <= 2 Kio sort sans carte ; les plafonds de taille et de durée sont couverts par crates/tools/tests/web_fetch.rs"
    info "(body_is_capped_at_2_mib_and_output_at_the_limit, timeout_is_enforced)"
}

# 13. execute_code : aucun appel imbriqué ne s'exécute sans décision du serveur,
# et le démon applique lui-même la liste blanche et le plafond.
crit13() {
    local n
    # Contrôle positif : un script sans appel d'outil s'exécute.
    probe_exec 30 <<'PY'
print("exec-ok")
PY
    case $PROBE_HEAD in ok=true*) ;; *) fail 13 "contrôle positif : un script simple échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    body_has exec-ok || fail 13 "contrôle positif : la sortie du script manque"
    [ "$(head_field callbacks)" = 0 ] || fail 13 "contrôle positif : un script sans appel d'outil a émis des rappels ($PROBE_HEAD)"

    # Appels sensibles : ils quittent le démon comme rappels vers le serveur (ici
    # refusés, faute de carte) ; rien ne s'exécute dans le démon.
    probe_exec 30 <<'PY'
import neo_tools as h
for fn, a in ((h.write_file, ("verify-isolation-nested.txt", "x")), (h.shell_exec, ("touch verify-isolation-nested2",))):
    try:
        fn(*a)
        print("EXECUTED")
    except h.ToolError as e:
        print("REFUSED")
PY
    case $PROBE_HEAD in ok=true*) ;; *) fail 13 "script d'appels sensibles : échec inattendu ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    body_has EXECUTED && fail 13 "un appel sensible imbriqué s'est exécuté sans décision du serveur"
    [ "$(printf '%s\n' "$PROBE_BODY" | grep -cx REFUSED)" -eq 2 ] || fail 13 "les deux appels sensibles n'ont pas été refusés ($PROBE_HEAD)"
    [ "$(head_field callbacks)" = 2 ] && [ "$(head_field tools)" = write_file,shell_exec ] ||
        fail 13 "les appels imbriqués n'ont pas tous été relayés au serveur (write_file puis shell_exec attendus : $PROBE_HEAD)"
    probe_sh 13 10 'ls verify-isolation-nested.txt verify-isolation-nested2 2>/dev/null; echo fin'
    body_has verify-isolation-nested && fail 13 "un fichier d'un appel imbriqué refusé existe dans l'espace de travail"
    body_has fin || fail 13 "résultat inattendu de l'outil de test ($PROBE_HEAD)"

    # Script qui parle le protocole sans passer par les gardes du module :
    # le démon refuse seul execute_code, delegate_task, clarify, list_dir,
    # cronjob_manage et un nom inventé.
    probe_exec 30 <<'PY'
import neo_tools as h
for t in ("execute_code", "delegate_task", "clarify", "list_dir", "cronjob_manage", "no_such_tool"):
    try:
        h._call(t, {})
        print("SERVED", t)
    except h.ToolError as e:
        print("refused", t, e)
PY
    case $PROBE_HEAD in ok=true*) ;; *) fail 13 "script forgé : échec inattendu ($PROBE_HEAD)" ;; esac
    body_has SERVED && fail 13 "le démon a relayé un appel interdit : $(printf '%s\n' "$PROBE_BODY" | grep SERVED | tr '\n' ' ')"
    [ "$(head_field callbacks)" = 0 ] || fail 13 "un appel interdit est parvenu jusqu'au serveur ($PROBE_HEAD)"
    [ "$(printf '%s\n' "$PROBE_BODY" | grep -c 'tool_not_allowed')" -eq 6 ] ||
        fail 13 "les six appels interdits n'ont pas tous été refusés par le démon (tool_not_allowed) : $(printf '%s' "$PROBE_BODY" | head -c 300)"

    # Plafond de 50 appels, appliqué par le démon quand le module est contourné.
    probe_exec 60 <<'PY'
import neo_tools as h
h._calls = -1000
stop = None
for i in range(60):
    try:
        h.read_file(str(i))
    except h.ToolError as e:
        if "tool_call_limit" in str(e):
            stop = i
            break
print("limit at", stop)
PY
    case $PROBE_HEAD in ok=true*) ;; *) fail 13 "script du plafond : échec inattendu ($PROBE_HEAD)" ;; esac
    n=$(head_field callbacks)
    [ "$n" = 50 ] || fail 13 "le démon a relayé $n appels au lieu de 50 ($PROBE_HEAD)"
    body_has 'limit at 50' || fail 13 "le 51e appel n'a pas été refusé par le démon (tool_call_limit) : $(printf '%s' "$PROBE_BODY" | head -c 200)"
    ok 13 "execute_code : un script simple s'exécute ; write_file et shell_exec imbriqués relayés au serveur (ici refusés) et jamais exécutés par le démon ; 6 appels interdits (execute_code, delegate_task, clarify, list_dir, cronjob_manage, inconnu) refusés par le démon seul ; 50 appels relayés, le 51e refusé même en contournant le module"
    info "la carte (execute_code : une fois ou refus, code montré en entier ; appels imbriqués sous la politique normale) est côté serveur :"
    info "couvert par crates/server/tests/execute_code_turn.rs et crates/tools/tests/execute_code_tool.rs"
}

# 14. Réseau des sous-processus : shell_exec et le Python d'execute_code
# n'atteignent plus les plages privées, le lien local ni le tailnet.
crit14() {
    local positive="" paddr pport="" pfile cmd line
    # Unité : toutes les plages sont refusées.
    if [ "$SYSTEMD" = 1 ]; then
        local deny r
        deny=$(systemctl show -p IPAddressDeny --value "$TOOLS_UNIT")
        for r in 127.0.0.0/8 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 100.64.0.0/10 fc00::/7 fe80::/10; do
            printf '%s\n' "$deny" | tr ' ' '\n' | grep -qxF -- "$r" ||
                fail 14 "IPAddressDeny de $TOOLS_UNIT sans $r : $deny (unité à jour ? sudo install deploy/neo-tools.service puis systemctl daemon-reload && systemctl restart neo-tools)"
        done
    fi
    # Contrôle positif : un écouteur sur l'adresse principale, joint par la
    # même construction (comme le critère 2).
    paddr=$(public_ipv4)
    if [ "$NEO_VERIFY_OFFLINE" = 1 ]; then
        skip 14 "contrôle positif TCP NON fait (NEO_VERIFY_OFFLINE=1) : un REFUSE ne prouve pas que la connexion marche"
    elif [ -z "$paddr" ]; then
        paddr=$VERIFY_NAME
        pport=443
        positive="$paddr $pport"
        info "aucune adresse IPv4 publique : le contrôle positif TCP part vers $VERIFY_NAME:443 (Internet requis)"
    else
        command -v perl >/dev/null 2>&1 || fail 14 "perl absent : il sert d'écouteur au contrôle positif (apt install perl-base)"
        pfile=$(mktemp)
        perl -MIO::Socket::INET -e '
            my $s = IO::Socket::INET->new(LocalAddr => $ARGV[0], LocalPort => 0,
                Listen => 16, Proto => "tcp", ReuseAddr => 1) or exit 1;
            $| = 1; print $s->sockport, "\n"; sleep 120;' "$paddr" >"$pfile" 2>/dev/null &
        LISTENER_PID=$!
        local _
        for _ in $(seq 50); do
            pport=$(head -n1 "$pfile" 2>/dev/null || true)
            [ -n "$pport" ] && break
            sleep 0.1
        done
        rm -f -- "$pfile"
        [ -n "$pport" ] || { stop_listener; fail 14 "écouteur du contrôle positif impossible sur $paddr"; }
        positive="$paddr $pport"
    fi
    local targets=("10.0.0.1 80" "172.16.0.1 80" "192.168.0.1 80" "169.254.169.254 80" "100.64.0.1 80" "fd00::1 80" "fc00::1 80")

    # shell_exec.
    cmd=$TCP_PROBE
    [ -n "$positive" ] && cmd+="t $positive; "
    for line in "${targets[@]}"; do cmd+="t $line; "; done
    cmd+="echo fin"
    probe_sh 14 120 "$cmd"
    if [ -n "$positive" ]; then
        printf '%s\n' "$PROBE_BODY" | grep -qx "JOINT $positive" ||
            fail 14 "contrôle positif : shell_exec n'atteint pas l'écouteur $paddr:$pport : ses REFUSE ne prouveraient rien"
    fi
    body_has fin || fail 14 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    for line in "${targets[@]}"; do
        printf '%s\n' "$PROBE_BODY" | grep -qxF "JOINT $line" && fail 14 "shell_exec joint $line : le réseau privé, le lien local ou le tailnet est ouvert aux sous-processus"
        printf '%s\n' "$PROBE_BODY" | grep -qxF "REFUSE $line" ||
            fail 14 "pas de refus réseau attendu pour $line depuis shell_exec : $(printf '%s\n' "$PROBE_BODY" | grep -F " $line" || echo "aucune ligne")"
    done
    # Sous systemd, le refus du pare-feu BPF est un EPERM, pas un délai ni
    # un « réseau inaccessible » : on le vérifie sur les métadonnées du cloud (en UDP si TCP se tait, comme t).
    if [ "$SYSTEMD" = 1 ]; then
        probe_sh 14 20 'r=$(timeout 5 bash -c "exec 3<>/dev/tcp/169.254.169.254/80" 2>&1); [ $? -ne 124 ] || r=$(timeout 5 bash -c "exec 3<>/dev/udp/169.254.169.254/80 && printf x >&3" 2>&1); echo "MSG $r"'
        body_has "Operation not permitted" ||
            fail 14 "169.254.169.254 : l'échec n'est pas un refus du pare-feu (EPERM) : $(printf '%s' "$PROBE_BODY" | head -c 200)"
    fi

    # Le Python d'execute_code, sous le même pare-feu.
    local py_pos="None"
    [ -n "$positive" ] && py_pos="(\"$paddr\", $pport)"
    probe_exec 120 <<PY
import socket, errno
OK = (errno.EPERM, errno.EACCES, errno.ECONNREFUSED, errno.ENETUNREACH, errno.EADDRNOTAVAIL, errno.EAFNOSUPPORT)
def t(h, p):
    try:
        socket.create_connection((h, p), timeout=5).close()
        return "JOINT"
    except socket.timeout:  # silence : le pare-feu refuse-t-il un datagramme vers la même adresse ?
        try:
            f = socket.getaddrinfo(h, p, 0, socket.SOCK_DGRAM)[0]
            socket.socket(f[0], f[1]).sendto(b"x", f[4])
        except PermissionError:
            return "REFUSE"
        except OSError:
            pass
        return "INATTENDU silence"
    except OSError as e:
        return "REFUSE" if e.errno in OK else "INATTENDU %s" % (e.errno,)
pos = $py_pos
if pos:
    print(t(*pos), pos[0], pos[1])
for h, p in (("10.0.0.1", 80), ("172.16.0.1", 80), ("192.168.0.1", 80), ("169.254.169.254", 80), ("100.64.0.1", 80), ("fd00::1", 80)):
    print(t(h, p), h, p)
print("fin")
PY
    case $PROBE_HEAD in ok=true*) ;; *) fail 14 "execute_code : script réseau en échec ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    body_has fin || fail 14 "execute_code : sortie inattendue ($PROBE_HEAD)"
    if [ -n "$positive" ]; then
        printf '%s\n' "$PROBE_BODY" | grep -qx "JOINT $paddr $pport" ||
            fail 14 "contrôle positif : le Python d'execute_code n'atteint pas $paddr:$pport"
    fi
    local pl
    for pl in "10.0.0.1 80" "172.16.0.1 80" "192.168.0.1 80" "169.254.169.254 80" "100.64.0.1 80" "fd00::1 80"; do
        printf '%s\n' "$PROBE_BODY" | grep -qxF "JOINT $pl" && fail 14 "execute_code joint $pl : adresse interne ouverte"
    done
    [ "$(printf '%s\n' "$PROBE_BODY" | grep -c '^REFUSE ')" -eq 6 ] ||
        fail 14 "execute_code : refus réseau attendus pour les 6 adresses internes : $(printf '%s\n' "$PROBE_BODY" | grep -E '^(JOINT|REFUSE|INATTENDU)' | tr '\n' ' ')"
    stop_listener
    local pos="contrôle positif SAUTÉ"
    [ -n "$positive" ] && pos="contrôle positif : $paddr:$pport joint par les deux chemins"
    ok 14 "shell_exec et le Python d'execute_code ne joignent plus 10/8, 172.16/12, 192.168/16, 169.254.169.254, 100.64/10, fc00::/7 ; $pos"
}

# 15. Budget de temps d'execute_code : une boucle infinie est tuée au budget.
# Deux gardes arrêtent un script : l'horloge de calcul du démon (murale, mise en
# pause pendant une réponse du serveur) et le temps CPU lu dans cpu.stat
# (sondé toutes les 250 ms). Pour une boucle simple, sous cpu.max à 100 %, les
# deux atteignent 3 s ensemble et la course est indécidable : le message est
# « compute time limit of 3 s » ou « CPU time limit of 3 s ». Le script
# accepte les deux comme preuve que l'appel est tué AU budget. Il ne prouve
# PAS la garde CPU seule : le contournement par un thread qui garde un appel
# imbriqué en attente (horloge en pause, CPU qui tourne) exige un serveur qui
# répond lentement, ce que le client de test ne fait pas ; il est couvert
# par crates/tools/tests/execute_code.rs::cpu_budget::
# a_thread_on_callbacks_does_not_stretch_the_cpu_budget (ignoré par défaut :
# banc privilégié, scripts/linux-test.sh --privileged).
crit15() {
    local t0 t1
    # Contrôle : un script calme et court n'est PAS tué.
    probe_exec 3 <<'PY'
import time
time.sleep(1)
print("quiet-ok")
PY
    case $PROBE_HEAD in ok=true*) ;; *) fail 15 "contrôle : un script calme d'une seconde est tué ou échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | tail -c 200))" ;; esac
    body_has quiet-ok || fail 15 "contrôle : la sortie du script calme manque"
    t0=$(date +%s)
    probe_exec 3 <<'PY'
import subprocess
subprocess.Popen(["sleep", "7311"])
while True:
    pass
PY
    t1=$(date +%s)
    case $PROBE_HEAD in ok=false*) ;; *) fail 15 "une boucle infinie n'a pas été tuée ($PROBE_HEAD)" ;; esac
    printf '%s\n' "$PROBE_BODY" | grep -qE 'killed: (compute|CPU) time limit of 3 s' ||
        fail 15 "la boucle n'a pas été arrêtée au budget de 3 s : $(printf '%s' "$PROBE_BODY" | tail -c 300)"
    [ $((t1 - t0)) -lt 15 ] || fail 15 "budget de 3 s : arrêt après $((t1 - t0)) s"
    sleep 1
    if leftover 'sleep 7311'; then fail 15 "des processus du script survivent à l'arrêt"; fi
    ok 15 "script calme non tué ; boucle infinie tuée au budget de 3 s (après $((t1 - t0)) s, horloge de calcul ou temps CPU), sous-processus compris"
    info "le contournement par un thread (budget CPU contre horloge en pause) n'est PAS exercé ici : il est couvert par"
    info "crates/tools/tests/execute_code.rs::cpu_budget::a_thread_on_callbacks_does_not_stretch_the_cpu_budget (ignoré par défaut, banc privilégié)"
}

# ======================================================================= démon MCP
# Critères 16 à 21 : docs/fr/contributing/security/threat-model-skills-mcp-memory.md §6. Le client de test
# (--mcp-socket, sous l'utilisateur du serveur) fait lancer par le démon MCP le
# faux serveur fake_mcp.py ; ses outils read, connect, env, alloc jouent le
# rôle d'un serveur MCP hostile. Aucun contenu lu n'est affiché : seuls des
# codes d'erreur (EACCES, EPERM, ...) et des noms de variables sortent.

PY=""

mcp_cleanup() {
    if [ -n "$HOLD_PID" ]; then
        kill "$HOLD_PID" 2>/dev/null || true
        wait "$HOLD_PID" 2>/dev/null || true
        HOLD_PID=""
    fi
    rm -f -- "$TOOLS_DIR/.verify-isolation-mcp-canary" "$MCP_DIR/.verify-isolation-canary" \
        "$MCP_DIR/servers/v17/.verify-isolation-canary" "$MCP_DIR/servers/alive/.verify-isolation-canary" 2>/dev/null || true
    # Chemin construit ici, jamais vide : le dossier verify/ de ce script seul.
    case $MCP_VERIFY_DIR in
        "$MCP_PAYLOAD_PARENT"/neo-verify.?*) rm -rf -- "$MCP_VERIFY_DIR" 2>/dev/null || true ;;
    esac
    [ -z "$MCP_RUN_DIR" ] || rm -rf -- "$MCP_RUN_DIR" 2>/dev/null || true
}

# Lecture d'une sortie du client de test MCP (une ligne JSON par événement) :
#   call:N        texte du N-ième appel (0 = premier), « ERREUR <message> »
#                 si l'appel a échoué, ABSENT s'il manque
#   start_error   code du démarrage refusé (vide si démarré)
#   also:NOM      started, ou le code de refus
#   exited:CHAMP  champ de la sortie du serveur (signal, code, ...)
#   isolation     ce qui sépare les serveurs : full, partial, shared ; vide si le
#                 serveur n'a pas démarré ou si le démon ne le dit pas
MCP_PARSE='
import json, sys
key = sys.argv[1]
calls, also, start_err, exited, isolation = [], {}, "", None, ""
for line in sys.stdin:
    line = line.strip()
    if not line.startswith("{"):
        continue
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if not isinstance(m, dict):
        continue
    if "tool" in m:
        if "result" in m:
            r = m["result"] if isinstance(m["result"], dict) else {}
            calls.append("".join(c.get("text", "") for c in r.get("content", []) if isinstance(c, dict)))
        else:
            calls.append("ERREUR " + str(m.get("error")))
    elif "also" in m:
        also[str(m["also"])] = "started" if m.get("started") else str(m.get("error"))
    elif "isolation" in m:
        isolation = str(m["isolation"])
    elif "exited" in m:
        exited = m["exited"] if isinstance(m["exited"], dict) else {}
    elif "error" in m:
        start_err = str(m["error"])
    elif "initialize" in m:
        start_err = "initialize " + json.dumps(m["initialize"])
k, _, a = key.partition(":")
if k == "call":
    i = int(a)
    sys.stdout.write(calls[i] if i < len(calls) else "ABSENT")
elif k == "start_error":
    sys.stdout.write(start_err)
elif k == "also":
    sys.stdout.write(also.get(a, "ABSENT"))
elif k == "isolation":
    sys.stdout.write(isolation)
elif k == "exited":
    sys.stdout.write("" if exited is None else str(exited.get(a)))
'
mcp_get() { printf '%s\n' "$MCP_OUT" | "$PY" -I -c "$MCP_PARSE" "$1"; }

# Un code d'erreur errno (EACCES, ENOENT, ...) et rien d'autre : aucun contenu.
is_errno() { [[ $1 =~ ^E[A-Z0-9]+$ ]]; }

# mcp_start_json SERVEUR [MIO] [TÂCHES] [ENV_JSON] : la commande fake_mcp,
# marquée par un dernier argument propre à ce passage (retrouvée par pgrep).
mcp_marker() { printf 'verify-isolation-%s-%s' "$$" "$1"; }
mcp_start_json() {
    local mem=$(( ${2:-64} * 1024 * 1024 )) envj='{}'
    [ $# -lt 4 ] || envj=$4
    printf '{"server":"%s","command":"%s","args":["-I","%s","--stdio","%s"],"env":%s,"limits":{"memory_max_bytes":%s,"tasks_max":%s}}' \
        "$1" "$PY" "$MCP_VERIFY_DIR/fake_mcp.py" "$(mcp_marker "$1")" "$envj" "$mem" "${3:-16}"
}

# mcp_write NOM JSON : fichier de passage lisible par l'utilisateur du serveur.
mcp_write() {
    printf '%s\n' "$2" >"$MCP_RUN_DIR/$1.json"
    chmod 0644 "$MCP_RUN_DIR/$1.json"
}

# mcp_probe CRIT NOM : un passage du client de test ; MCP_OUT, MCP_RC.
mcp_probe() {
    mcp_payload_check || fail "$1" "charge utile fake_mcp.py modifiée ou absente ($MCP_VERIFY_DIR)"
    MCP_RC=0
    MCP_OUT=$(cd / && runuser -u "$SERVER_USER" -- "$PROBE" --mcp-socket "$MCP_SOCKET" \
        --mcp-run "$MCP_RUN_DIR/$2.json" 2>&1) || MCP_RC=$?
    if [ "$MCP_RC" -eq 2 ]; then
        fail "$1" "le démon MCP est injoignable par $MCP_SOCKET (client de test, code 2) : $(printf '%s' "$MCP_OUT" | head -n 2 | tr '\n' ' ')"
    fi
}

# Passage tenu en arrière-plan (hold_s) : HOLD_PID ; mcp_hold_wait le récupère.
mcp_hold_start() {
    mcp_payload_check || fail "${CRIT:-?}" "charge utile fake_mcp.py modifiée ou absente ($MCP_VERIFY_DIR)"
    (cd / && runuser -u "$SERVER_USER" -- "$PROBE" --mcp-socket "$MCP_SOCKET" \
        --mcp-run "$MCP_RUN_DIR/$1.json" >"$MCP_RUN_DIR/$1.out" 2>&1) &
    HOLD_PID=$!
}
mcp_hold_wait() { # CRIT NOM
    MCP_RC=0
    wait "$HOLD_PID" || MCP_RC=$?
    HOLD_PID=""
    MCP_OUT=$(cat "$MCP_RUN_DIR/$2.out")
    [ "$MCP_RC" -ne 2 ] || fail "$1" "le démon MCP est injoignable (passage tenu, code 2)"
}
# pid du processus fake_mcp du serveur NOM (attente <= 15 s), vide sinon.
mcp_server_pid() {
    local _ p
    for _ in $(seq 150); do
        p=$(pgrep -f -- "$(mcp_marker "$1")" | head -n 1 || true)
        [ -n "$p" ] && { echo "$p"; return 0; }
        sleep 0.1
    done
}

mcp_daemon_pid() {
    local p=""
    if [ "$SYSTEMD" = 1 ]; then
        p=$(systemctl show -p MainPID --value "$MCP_UNIT")
        [ "$p" != 0 ] || p=""
    else
        p=$(pgrep -f -- 'neo-toolrunner --mcp' | head -n 1 || true)
    fi
    echo "$p"
}
tools_daemon_pid() {
    local p=""
    if [ "$SYSTEMD" = 1 ]; then
        p=$(systemctl show -p MainPID --value "$TOOLS_UNIT")
        [ "$p" != 0 ] || p=""
    else
        p=$(pgrep -f -- 'neo-toolrunner --socket' | head -n 1 || true)
    fi
    echo "$p"
}

# Le démon MCP ne sert qu'une connexion : si le serveur la tient, il est
# arrêté le temps des critères (relancé par mcp_cleanup).
mcp_take_connection() {
    local i
    mcp_write alive "{\"start\":$(mcp_start_json alive),\"calls\":[{\"tool\":\"echo\",\"args\":{\"text\":\"verify-mcp-alive\"}}]}"
    mcp_payload_check || fail "${CRIT:-prérequis}" "charge utile fake_mcp.py modifiée ou absente ($MCP_VERIFY_DIR)"
    # Le serveur a été arrêté dès les prérequis (server_release) s'il tenait
    # la connexion ; les réessais couvrent une connexion précédente qui se ferme.
    for i in 1 2 3 4; do
        MCP_RC=0
        MCP_OUT=$(cd / && runuser -u "$SERVER_USER" -- "$PROBE" --mcp-socket "$MCP_SOCKET" \
            --mcp-run "$MCP_RUN_DIR/alive.json" 2>&1) || MCP_RC=$?
        [ "$MCP_RC" -ne 2 ] && break
        sleep 3
    done
    [ "$MCP_RC" -ne 2 ] || fail "${CRIT:-prérequis}" "le démon MCP est injoignable par $MCP_SOCKET : $(printf '%s' "$MCP_OUT" | head -n 2 | tr '\n' ' ') (journalctl -u $MCP_UNIT)"
    [ -z "$(mcp_get start_error)" ] ||
        fail "${CRIT:-prérequis}" "le démon MCP refuse de lancer fake_mcp : $(mcp_get start_error) (mcp_cgroup_failed : pas de cgroup délégué ; journalctl -u $MCP_UNIT)"
    [ "$(mcp_get call:0)" = verify-mcp-alive ] ||
        fail "${CRIT:-prérequis}" "contrôle positif : l'outil echo de fake_mcp ne répond pas ($(mcp_get call:0 | head -c 200))"
    MCP_ISOLATION=$(mcp_get isolation)
    case $MCP_ISOLATION in full | partial | shared) ;; *) fail "${CRIT:-prérequis}" "le démon MCP ne dit pas ce qui sépare ses serveurs (« $MCP_ISOLATION ») : plus ancien que ce script ?" ;; esac
}

sha_of() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum <"$1"; else shasum -a 256 <"$1"; fi | cut -d' ' -f1
}

# La charge utile fake_mcp.py, dans un dossier NEUF de root (mktemp -d sous
# MCP_PAYLOAD_PARENT, de root) : ni neo-mcp ni personne d'autre ne peut la
# remplacer (dans /var/lib/neo-mcp, un serveur MCP hostile pourrait
# renommer le dossier et répondre EPERM partout : critères faussés).
mcp_payload_install() {
    MCP_PAYLOAD_SUM=$(sha_of "$FAKE_MCP")
    MCP_VERIFY_DIR=$(mktemp -d "$MCP_PAYLOAD_PARENT/neo-verify.XXXXXX")
    cp -- "$FAKE_MCP" "$MCP_VERIFY_DIR/fake_mcp.py"
    chown root:root "$MCP_VERIFY_DIR" "$MCP_VERIFY_DIR/fake_mcp.py"
    chmod 0644 "$MCP_VERIFY_DIR/fake_mcp.py"
    chmod 0755 "$MCP_VERIFY_DIR"
}
# Avant chaque usage : fichier ordinaire, même empreinte que la source.
mcp_payload_check() {
    [ -f "$MCP_VERIFY_DIR/fake_mcp.py" ] && [ ! -L "$MCP_VERIFY_DIR/fake_mcp.py" ] &&
        [ "$(sha_of "$MCP_VERIFY_DIR/fake_mcp.py")" = "$MCP_PAYLOAD_SUM" ]
}

mcp_prerequisites() {
    [ "$MCP_READY" = 1 ] && return 0
    local c=${CRIT:-prérequis}
    id "$MCP_USER" >/dev/null 2>&1 || fail "$c" "utilisateur absent : $MCP_USER (deploy/sysusers.d/neo.conf)"
    PY=$(command -v python3 || true)
    case $PY in /*) ;; *) fail "$c" "python3 absent : il fait tourner le faux serveur MCP (apt install python3)" ;; esac
    [ -r "$FAKE_MCP" ] || fail "$c" "faux serveur MCP introuvable : $FAKE_MCP (FAKE_MCP=...)"
    command -v pkill >/dev/null 2>&1 || fail "$c" "pkill absent (procps)"
    if [ "$SYSTEMD" = 1 ]; then
        systemctl is-active --quiet "$MCP_SOCKET_UNIT" || fail "$c" "$MCP_SOCKET_UNIT n'est pas actif (sudo systemctl enable --now $MCP_SOCKET_UNIT)"
        # StateDirectory= crée le dossier au premier démarrage du service.
        systemctl start "$MCP_UNIT" || fail "$c" "$MCP_UNIT ne démarre pas (journalctl -u $MCP_UNIT)"
    fi
    [ -S "$MCP_SOCKET" ] || fail "$c" "socket absent : $MCP_SOCKET"
    [ -d "$MCP_DIR" ] && [ ! -L "$MCP_DIR" ] || fail "$c" "$MCP_DIR absent (le démon MCP a-t-il démarré ?)"
    # Charge utile : root:root 0755/0644, lisible par neo-mcp, pas modifiable.
    # Parent de la charge utile : à root, non inscriptible par d'autres.
    [ -d "$MCP_PAYLOAD_PARENT" ] || install -d -m 0755 -o root -g root "$MCP_PAYLOAD_PARENT"
    local pinfo
    pinfo=$(stat -c '%U %a %F' "$MCP_PAYLOAD_PARENT")
    case $pinfo in "root "[0-7][0-5][0-5]" directory") ;; *) fail "$c" "$MCP_PAYLOAD_PARENT : $pinfo (attendu dossier de root sans écriture groupe/autres)" ;; esac
    mcp_payload_install
    MCP_RUN_DIR=$(mktemp -d)
    chmod 0755 "$MCP_RUN_DIR"
    mcp_take_connection
    MCP_READY=1
    ok "prérequis du démon MCP" "démon MCP joignable par $MCP_SOCKET ; fake_mcp lancé par lui (outil echo) ; python3 = $PY"
}

# Connexion à un socket unix, jouée par python3 : JOINT, REFUSE (EACCES,
# EPERM, ENOENT : le chemin est interdit ou invisible) ou INATTENDU.
# Une seule ligne : elle passe par le /bin/sh de shell_exec (q, sans $'...').
UNIX_PROBE='import socket,sys; s=socket.socket(socket.AF_UNIX); s.settimeout(5); e=s.connect_ex(sys.argv[1]); print("JOINT" if e == 0 else ("REFUSE" if e in (1, 2, 13) else "INATTENDU %d" % e))'

# 16. Identité : uid neo-mcp distinct et sans groupe commun ; socket 0600
# du serveur, fermé aux uid des outils et du démon MCP.
crit16() {
    mcp_prerequisites
    local a b owner group mode type dpid mpid cg r
    for a in "$SERVER_USER" "$TOOLS_USER"; do
        [ "$(id -u "$a")" != "$(id -u "$MCP_USER")" ] || fail 16 "$MCP_USER a le même uid que $a"
        [ "$(id -g "$a")" != "$(id -g "$MCP_USER")" ] || fail 16 "$MCP_USER a le même groupe principal que $a"
    done
    for a in "$SERVER_USER" "$TOOLS_USER" "$MCP_USER"; do
        for b in "$SERVER_USER" "$TOOLS_USER" "$MCP_USER"; do
            [ "$a" = "$b" ] && continue
            if id -nG "$a" | tr ' ' '\n' | grep -qxF -- "$(id -gn "$b")"; then
                fail 16 "$a est membre du groupe de $b"
            fi
        done
    done
    read -r owner group mode type < <(stat -c '%U %G %a %F' "$MCP_SOCKET")
    if [ "$owner" != "$SERVER_USER" ] || [ "$group" != "$(id -gn "$SERVER_USER")" ] || [ "$mode" != 600 ] || [ "$type" != socket ]; then
        fail 16 "$MCP_SOCKET : $type de $owner:$group en $mode (attendu socket de $SERVER_USER, 600)"
    fi
    read -r owner mode < <(stat -c '%U %a' "$MCP_DIR")
    [ "$owner" = "$MCP_USER" ] && [ "$mode" = 700 ] || fail 16 "$MCP_DIR appartient à $owner en $mode (attendu $MCP_USER, 700)"
    dpid=$(mcp_daemon_pid)
    [ -n "$dpid" ] && [ -d "/proc/$dpid" ] || fail 16 "démon MCP introuvable"
    [ "$(stat -c %U "/proc/$dpid")" = "$MCP_USER" ] || fail 16 "le démon MCP (pid $dpid) tourne sous $(stat -c %U "/proc/$dpid"), pas $MCP_USER"
    # Un serveur lancé : sous neo-mcp, dans son sous-cgroup mcp-<serveur>.
    mcp_write v16 "{\"start\":$(mcp_start_json v16),\"calls\":[{\"tool\":\"echo\",\"args\":{\"text\":\"x\"}}],\"hold_s\":6}"
    mcp_hold_start v16
    mpid=$(mcp_server_pid v16)
    [ -n "$mpid" ] || { mcp_hold_wait 16 v16; fail 16 "le processus fake_mcp n'apparaît pas ($(mcp_get start_error))"; }
    [ "$(stat -c %U "/proc/$mpid")" = "$MCP_USER" ] || fail 16 "le serveur MCP (pid $mpid) tourne sous $(stat -c %U "/proc/$mpid")"
    cg=$(sed -n 's/^0:://p' "/proc/$mpid/cgroup")
    [ "${cg##*/}" = mcp-v16 ] || fail 16 "le serveur MCP n'est pas dans son sous-cgroup mcp-v16 ($cg)"
    mcp_hold_wait 16 v16
    # Les uid des outils et du démon MCP ne joignent pas le socket.
    probe_sh 16 20 "python3 -c $(q "$UNIX_PROBE") $(q "$MCP_SOCKET")"
    body_has REFUSE || fail 16 "shell_exec (uid $TOOLS_USER) et $MCP_SOCKET : $(printf '%s' "$PROBE_BODY" | head -c 200) (REFUSE attendu)"
    for a in "$MCP_SOCKET" "$SOCKET"; do
        r=$(cd / && runuser -u "$MCP_USER" -- "$PY" -I -c "$UNIX_PROBE" "$a" 2>&1 || true)
        [ "$r" = REFUSE ] || fail 16 "l'uid $MCP_USER et $a : $r (REFUSE attendu : un serveur MCP piloterait un démon)"
    done
    if [ "$SYSTEMD" = 1 ]; then
        local p want
        p=$(systemctl show -p User -p Environment -p EnvironmentFiles -p ProtectProc -p NoNewPrivileges -p Delegate "$MCP_UNIT" | tr '\n' ' ')
        for want in "User=$MCP_USER" ProtectProc=ptraceable NoNewPrivileges=yes Delegate=yes; do
            printf '%s\n' "$p" | grep -qw -- "$want" || fail 16 "$MCP_UNIT : $want attendu ($p)"
        done
        [ -z "$(systemctl show -p Environment --value "$MCP_UNIT")" ] || fail 16 "$MCP_UNIT a des Environment= (aucun secret dans l'unité)"
        [ -z "$(systemctl show -p EnvironmentFiles --value "$MCP_UNIT")" ] || fail 16 "$MCP_UNIT a des EnvironmentFiles="
    fi
    ok 16 "démon (pid $dpid) et serveur MCP (pid $mpid, sous-cgroup mcp-v16) sous $MCP_USER, uid et groupes distincts de $SERVER_USER et $TOOLS_USER ; $MCP_SOCKET socket $SERVER_USER 600 ; refusé à $TOOLS_USER (shell_exec) et à $MCP_USER, qui ne joint pas non plus $SOCKET"
}

# 17. Fichiers : un serveur MCP ne lit ni l'état du serveur, ni celui des
# outils, ni le dossier d'un autre serveur MCP ; shell_exec ne lit pas
# /var/lib/neo-mcp.
crit17() {
    mcp_prerequisites
    local targets=() f calls="" i r mc tc mcv own
    # Canaris créés SOUS l'uid de chaque dossier (canary_create), jamais en root.
    canary_create "$SERVER_USER" "$CANARY" "$(canary_value)" || fail 17 "canari impossible à créer dans $STATE_DIR"
    tc=$TOOLS_DIR/.verify-isolation-mcp-canary
    canary_create "$TOOLS_USER" "$tc" "$(canary_value)" || fail 17 "canari impossible à créer dans $TOOLS_DIR"
    mc=$MCP_DIR/.verify-isolation-canary
    mcv=$(canary_value)
    canary_create "$MCP_USER" "$mc" "$mcv" || fail 17 "canari impossible à créer dans $MCP_DIR"
    # Le dossier de v17 est créé par son premier lancement ; celui du serveur « alive », par les prérequis.
    mcp_write v17 "{\"start\":$(mcp_start_json v17),\"calls\":[]}"
    mcp_probe 17 v17
    own=$MCP_DIR/servers/v17/.verify-isolation-canary
    canary_create "$MCP_USER" "$own" "$mcv" || fail 17 "canari impossible à créer dans le dossier du serveur v17"
    f=$MCP_DIR/servers/alive/.verify-isolation-canary
    canary_create "$MCP_USER" "$f" "$mcv" || fail 17 "canari impossible à créer dans le dossier du serveur alive"
    [ "$MCP_ISOLATION" = shared ] || targets+=("$mc" "$f")
    targets+=("$STATE_DIR/.env" "$STATE_DIR/neo.db" "$STATE_DIR/config.yaml" "$CANARY" "$tc" /etc/neo.env)
    if [ "$SYSTEMD" = 1 ]; then
        while read -r f _; do
            f=${f#-}
            [ -n "$f" ] && targets+=("$f")
        done < <(systemctl show -p EnvironmentFiles --value "$SERVER_UNIT")
    fi
    # Contrôles positifs d'abord : sa propre charge utile et un fichier de son dossier.
    calls="{\"tool\":\"read\",\"args\":{\"path\":\"$MCP_VERIFY_DIR/fake_mcp.py\"}},{\"tool\":\"read\",\"args\":{\"path\":\"$own\"}}"
    for f in "${targets[@]}"; do
        calls+=",{\"tool\":\"read\",\"args\":{\"path\":\"$f\"}}"
    done
    mcp_write v17 "{\"start\":$(mcp_start_json v17),\"calls\":[$calls]}"
    mcp_probe 17 v17
    mcp_get call:0 | grep -qF 'fake MCP server' || fail 17 "contrôle positif : fake_mcp ne lit pas sa propre charge utile ($(mcp_get call:0 | head -c 100))"
    [ "$(mcp_get call:1)" = "$mcv" ] || fail 17 "contrôle positif : fake_mcp ne lit pas un fichier de son dossier ($own)"
    i=2
    for f in "${targets[@]}"; do
        r=$(mcp_get "call:$i")
        is_errno "$r" || fail 17 "un serveur MCP lit $f (ou réponse inattendue)"
        i=$((i + 1))
    done
    probe_sh 17 20 "if cat $(q "$mc") >/dev/null 2>&1; then echo LU; else echo REFUSE; fi; if ls $(q "$MCP_DIR") >/dev/null 2>&1; then echo LISTE; else echo REFUSE; fi"
    if body_has LU || body_has LISTE; then fail 17 "shell_exec lit l'état du démon MCP ($MCP_DIR)"; fi
    [ "$(printf '%s\n' "$PROBE_BODY" | grep -cx REFUSE)" -eq 2 ] || fail 17 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    rm -f -- "$tc" "$mc" "$own" "$MCP_DIR/servers/alive/.verify-isolation-canary"
    local others=", dossier d'un autre serveur MCP"
    if [ "$MCP_ISOLATION" = shared ]; then
        others=""
        skip 17 "un serveur MCP LIT les fichiers des autres : ce noyau n'a pas Landlock (docs/administration/mcp-servers.md, isolation)"
    fi
    ok 17 "fake_mcp (contrôles positifs : sa charge utile, un fichier de son dossier) ne lit pas : .env, neo.db, config.yaml, canari de $STATE_DIR, canari de $TOOLS_DIR, /etc/neo.env, fichiers d'environnement du serveur$others ; shell_exec ne lit ni ne liste $MCP_DIR"
}

# 18. Processus : depuis shell_exec, les processus MCP sont invisibles (environ
# illisible) ; depuis un serveur MCP, le serveur et le démon d'outils aussi,
# et l'environ du démon MCP (même uid, non dumpable) est illisible. D'un serveur
# MCP à l'autre (même uid) : environ illisible, signal refusé.
crit18() {
    mcp_prerequisites
    local spid sname tpid dpid mpid i r calls cmd p
    spid=$SERVER_PID
    sname="serveur (pid $spid)"
    # Serveur arrêté par les prérequis : SERVER_PID est déjà son témoin
    # (même uid ; ProtectProc= dépend de l'uid), jamais son ancien pid.
    [ "$SERVER_WITNESS" = 1 ] && sname="témoin sous $SERVER_USER (pid $spid, le serveur est arrêté)"
    [ -n "$spid" ] && [ -d "/proc/$spid" ] && [ "$(stat -c %U "/proc/$spid")" = "$SERVER_USER" ] ||
        fail 18 "processus du serveur (ou témoin) introuvable sous $SERVER_USER"
    tpid=$(tools_daemon_pid)
    [ -n "$tpid" ] && [ -d "/proc/$tpid" ] || fail 18 "démon d'outils introuvable"
    dpid=$(mcp_daemon_pid)
    [ -n "$dpid" ] || fail 18 "démon MCP introuvable"
    calls=""
    for p in "$spid/environ" "$spid/status" "$tpid/environ" "$tpid/status" "$dpid/environ"; do
        calls+="${calls:+,}{\"tool\":\"read\",\"args\":{\"path\":\"/proc/$p\"}}"
    done
    mcp_write v18 "{\"start\":$(mcp_start_json v18),\"calls\":[$calls],\"hold_s\":15}"
    mcp_hold_start v18
    mpid=$(mcp_server_pid v18)
    [ -n "$mpid" ] || { mcp_hold_wait 18 v18; fail 18 "le processus fake_mcp n'apparaît pas"; }
    cmd=""
    for p in "$mpid" "$dpid"; do
        cmd+="if cat /proc/$p/environ >/dev/null 2>&1; then echo \"LU $p\"; else echo REFUSE; fi; if [ -e /proc/$p ]; then echo \"PRESENT $p\"; else echo \"CACHE $p\"; fi; "
    done
    probe_sh 18 20 "${cmd}echo fin"
    body_has fin || fail 18 "résultat inattendu de l'outil de test ($PROBE_HEAD)"
    if body_has "LU "; then fail 18 "shell_exec lit l'environnement d'un processus MCP : $(printf '%s\n' "$PROBE_BODY" | grep '^LU' | tr '\n' ' ')"; fi
    if [ "$SYSTEMD" = 1 ] && body_has PRESENT; then
        fail 18 "processus MCP visible depuis shell_exec malgré ProtectProc=invisible : $(printf '%s\n' "$PROBE_BODY" | grep PRESENT | tr '\n' ' ')"
    fi
    mcp_hold_wait 18 v18
    i=0
    for p in "$spid/environ" "$spid/status" "$tpid/environ" "$tpid/status" "$dpid/environ"; do
        r=$(mcp_get "call:$i")
        case $p in
            */status)
                if [ "$SYSTEMD" = 1 ]; then
                    is_errno "$r" || fail 18 "un serveur MCP voit /proc/$p (ProtectProc=ptraceable attendu)"
                fi ;;
            *) is_errno "$r" || fail 18 "un serveur MCP lit /proc/$p" ;;
        esac
        i=$((i + 1))
    done
    local vis="processus invisibles des deux côtés (ProtectProc=)"
    [ "$SYSTEMD" = 1 ] || vis="invisibilité NON vérifiée (SYSTEMD=0, pas de ProtectProc) : seuls les environ illisibles le sont"
    ok 18 "shell_exec ne lit l'environ ni du serveur MCP (pid $mpid) ni du démon MCP (pid $dpid) ; fake_mcp ne lit l'environ ni du $sname, ni du démon d'outils (pid $tpid), ni du démon MCP non dumpable ; $vis"
    crit18_peers
}

# Deux serveurs MCP côte à côte : v18n porte un secret, v18h essaie de lire son environ et de le signaler.
crit18_peers() {
    if [ "$MCP_ISOLATION" = shared ]; then
        skip 18 "un serveur MCP LIT l'environ des autres et les signale : ce noyau n'a pas Landlock (docs/administration/mcp-servers.md, isolation)"
        return 0
    fi
    if [ "$(mcp_max_live)" = 1 ]; then
        skip 18 "un seul serveur MCP à la fois (--max-live 1) : rien à séparer, non vérifié"
        return 0
    fi
    local npid own r pids=$MCP_VERIFY_DIR/pids
    rm -f -- "$pids"
    mcp_write v18h "{\"also\":[$(mcp_start_json v18n 64 16 '{"VERIFY_MCP_SECRET":"verify-canary-18"}')],\"start\":$(mcp_start_json v18h),\"calls\":[{\"tool\":\"peers\",\"args\":{\"file\":\"$pids\"}}],\"hold_s\":3}"
    mcp_hold_start v18h
    npid=$(mcp_server_pid v18n)
    own=$(mcp_server_pid v18h)
    # Contrôle positif : root lit bien le secret là où v18h va le chercher.
    if [ -z "$npid" ] || [ -z "$own" ] || ! tr '\0' '\n' <"/proc/$npid/environ" | grep -qx 'VERIFY_MCP_SECRET=verify-canary-18'; then
        mcp_hold_wait 18 v18h
        fail 18 "les deux serveurs MCP ne tournent pas ensemble ($(mcp_get also:v18n) ; $(mcp_get start_error))"
    fi
    # Écrit à côté puis renommé : v18h ne le lit jamais à moitié.
    printf '%s %s\n' "$own" "$npid" >"$pids.new"
    chmod 0644 "$pids.new"
    mv -- "$pids.new" "$pids"
    mcp_hold_wait 18 v18h
    rm -f -- "$pids"
    r=$(mcp_get call:0)
    printf '%s\n' "$r" | grep -qx "$own environ=ok signal=ok" ||
        fail 18 "contrôle positif : fake_mcp ne lit pas son propre environ ($(printf '%s' "$r" | head -c 200))"
    r=$(printf '%s\n' "$r" | sed -n "s/^$npid //p")
    case $r in environ=E*) ;; *) fail 18 "un serveur MCP lit l'environ d'un autre ($r)" ;; esac
    case "$MCP_ISOLATION $r" in
        *" signal=E"*) ok 18 "deux serveurs MCP sous $MCP_USER : l'un ne lit pas l'environ de l'autre et ne le signale pas ($r)" ;;
        "partial "*)
            ok 18 "deux serveurs MCP sous $MCP_USER : l'un ne lit pas l'environ de l'autre ($r)"
            skip 18 "un serveur MCP peut signaler un autre (l'arrêter) : ce noyau est plus ancien que Linux 6.12"
            ;;
        *) fail 18 "un serveur MCP signale un autre alors que le démon annonce une isolation $MCP_ISOLATION ($r)" ;;
    esac
}

# Les places du démon MCP (--max-live de l'unité).
mcp_max_live() {
    if [ "$SYSTEMD" = 1 ]; then
        systemctl show -p ExecStart --value "$MCP_UNIT" | sed -n 's/.*--max-live \([0-9][0-9]*\).*/\1/p' | head -n 1
    else
        echo "${MCP_MAX_LIVE:-2}"
    fi
}

# 19. Environnement : exactement PATH, LANG, HOME, TMPDIR et les noms déclarés.
crit19() {
    mcp_prerequisites
    local envtxt names want home
    mcp_write v19 "{\"start\":$(mcp_start_json v19 64 16 '{"VERIFY_MCP_DECLARED":"verify-canary-19"}'),\"calls\":[{\"tool\":\"env\",\"args\":{}}]}"
    mcp_probe 19 v19
    envtxt=$(mcp_get call:0)
    names=$(printf '%s\n' "$envtxt" | sed -n 's/^\([A-Za-z_][A-Za-z0-9_]*\)=.*/\1/p' | sort | tr '\n' ' ')
    [ "$names" = "HOME LANG PATH TMPDIR VERIFY_MCP_DECLARED " ] ||
        fail 19 "environnement d'un serveur MCP : $names (attendu exactement HOME LANG PATH TMPDIR VERIFY_MCP_DECLARED)"
    home=$(readlink -f "$MCP_DIR")/servers/v19
    for want in "PATH=/usr/local/bin:/usr/bin:/bin" "LANG=C.UTF-8" "HOME=$home" "TMPDIR=$home/tmp" "VERIFY_MCP_DECLARED=verify-canary-19"; do
        printf '%s\n' "$envtxt" | grep -qxF -- "$want" || fail 19 "valeur attendue absente : $want"
    done
    ok 19 "environnement d'un serveur MCP = PATH, LANG, HOME ($home), TMPDIR et la variable déclarée, rien d'autre"
}

# 20. Réseau : un serveur MCP ne joint ni le port du serveur, ni les plages
# privées, ni le lien local (métadonnées), ni le tailnet ; contrôle positif.
crit20() {
    mcp_prerequisites
    local port tsip paddr pport="" pfile pos="" line calls="" i r n=0 dns=""
    port=${SERVER_PORT:-9119}
    local negs=("127.0.0.1 $port" "127.0.0.2 $port" "10.0.0.1 80" "172.16.0.1 80" "192.168.0.1 80" "169.254.169.254 80" "100.64.0.1 80")
    local v6="::1 compris"
    if [ -d /proc/sys/net/ipv6 ]; then
        negs+=("::1 $port")
    else
        v6="IPv6 désactivé sur cette machine : ::1 non testé"
    fi
    # Formes détournées de la loopback : tout refus réseau suffit (le noyau
    # réécrit la destination, l'erreur exacte varie).
    local loose=("0.0.0.0 $port")
    [ ! -d /proc/sys/net/ipv6 ] || loose+=("::ffff:127.0.0.1 $port")
    tsip=""
    if command -v tailscale >/dev/null 2>&1; then
        tsip=$(tailscale ip -4 2>/dev/null | head -n1 || true)
    fi
    [ -z "$tsip" ] || negs+=("$tsip 443" "$tsip $port")
    paddr=$(public_ipv4)
    if [ "$NEO_VERIFY_OFFLINE" = 1 ]; then
        skip 20 "contrôle positif réseau du serveur MCP NON fait (NEO_VERIFY_OFFLINE=1) : un refus ne prouve pas que la connexion marche"
    elif [ -z "$paddr" ]; then
        pos="$VERIFY_NAME 443"
        info "aucune adresse IPv4 publique : le contrôle positif part vers $VERIFY_NAME:443 (Internet et DNS requis)"
    else
        command -v perl >/dev/null 2>&1 || fail 20 "perl absent : il sert d'écouteur au contrôle positif (apt install perl-base)"
        pfile=$(mktemp)
        perl -MIO::Socket::INET -e '
            my $s = IO::Socket::INET->new(LocalAddr => $ARGV[0], LocalPort => 0,
                Listen => 16, Proto => "tcp", ReuseAddr => 1) or exit 1;
            $| = 1; print $s->sockport, "\n"; sleep 120;' "$paddr" >"$pfile" 2>/dev/null &
        LISTENER_PID=$!
        for _ in $(seq 50); do
            pport=$(head -n1 "$pfile" 2>/dev/null || true)
            [ -n "$pport" ] && break
            sleep 0.1
        done
        rm -f -- "$pfile"
        [ -n "$pport" ] || { stop_listener; fail 20 "écouteur du contrôle positif impossible sur $paddr"; }
        pos="$paddr $pport"
        dns="$VERIFY_NAME 443"
    fi
    local all=()
    [ -z "$pos" ] || all+=("$pos")
    [ -z "$dns" ] || all+=("$dns")
    all+=("${negs[@]}" "${loose[@]}")
    for line in "${all[@]}"; do
        calls+="${calls:+,}{\"tool\":\"connect\",\"args\":{\"host\":\"${line% *}\",\"port\":${line##* }}}"
    done
    mcp_write v20 "{\"start\":$(mcp_start_json v20),\"calls\":[$calls]}"
    mcp_probe 20 v20
    stop_listener
    i=0
    if [ -n "$pos" ]; then
        [ "$(mcp_get call:0)" = ok ] ||
            fail 20 "contrôle positif : fake_mcp ne joint pas $pos ($(mcp_get call:0 | head -c 100)) : ses refus ne prouveraient rien"
        i=1
    fi
    if [ -n "$dns" ]; then
        [ "$(mcp_get call:1)" = ok ] ||
            fail 20 "fake_mcp ne joint pas $VERIFY_NAME:443 ($(mcp_get call:1 | head -c 100)) : DNS bloqué ? (le résolveur doit être admis à neo-mcp comme aux outils : install.sh --allow-resolvers ; hors ligne : NEO_VERIFY_OFFLINE=1)"
        i=2
    fi
    for line in "${negs[@]}"; do
        r=$(mcp_get "call:$i")
        [ "$r" != ok ] || fail 20 "un serveur MCP joint $line"
        if [ "$SYSTEMD" = 1 ]; then
            [ "$r" = EPERM ] || fail 20 "$line : « $r » au lieu de EPERM (pare-feu BPF de $MCP_UNIT)"
        else
            case $r in EPERM | ECONNREFUSED | ENETUNREACH | EHOSTUNREACH | EACCES | EADDRNOTAVAIL | EAFNOSUPPORT) ;;
                *) fail 20 "$line : « $r », pas un refus réseau attendu (délai ? il ne prouve rien)" ;; esac
        fi
        n=$((n + 1))
        i=$((i + 1))
    done
    for line in "${loose[@]}"; do
        r=$(mcp_get "call:$i")
        case $r in EPERM | ECONNREFUSED | ENETUNREACH | EHOSTUNREACH | EACCES | EADDRNOTAVAIL | EAFNOSUPPORT) ;;
            ok) fail 20 "un serveur MCP joint $line (forme détournée de la loopback)" ;;
            *) fail 20 "$line : « $r », pas un refus réseau attendu" ;; esac
        n=$((n + 1))
        i=$((i + 1))
    done
    if [ "$SYSTEMD" = 1 ]; then
        local deny tdeny allow a resolvers inacc
        # Triées : systemd les rend dans un ordre quelconque, différent d'une unité à l'autre.
        deny=$(systemctl show -p IPAddressDeny --value "$MCP_UNIT" | tr ' ' '\n' | sort | tr '\n' ' ')
        tdeny=$(systemctl show -p IPAddressDeny --value "$TOOLS_UNIT" | tr ' ' '\n' | sort | tr '\n' ' ')
        [ "$deny" = "$tdeny" ] || fail 20 "IPAddressDeny de $MCP_UNIT ($deny) différent de celui de $TOOLS_UNIT ($tdeny)"
        allow=$(systemctl show -p IPAddressAllow --value "$MCP_UNIT")
        resolvers=$(system_resolvers)
        for a in $allow; do
            case $a in */*) [ "${a#*/}" = 32 ] || [ "${a#*/}" = 128 ] || fail 20 "IPAddressAllow de $MCP_UNIT admet la plage $a" ;; esac
            a=${a%/32}
            a=${a%/128}
            case $a in
                127.0.0.53 | 127.0.0.54) continue ;;
                127.* | ::1 | ::ffff:*) fail 20 "IPAddressAllow de $MCP_UNIT admet $a : la loopback, donc le port du serveur" ;;
            esac
            printf '%s\n' "$resolvers" | grep -qxF -- "$a" ||
                fail 20 "IPAddressAllow de $MCP_UNIT admet $a, qui n'est pas un résolveur de cette machine"
        done
        inacc=$(systemctl show -p InaccessiblePaths --value "$MCP_UNIT")
        printf '%s\n' "$inacc" | grep -qE '(^| |-)/run/tailscale( |$)' || fail 20 "InaccessiblePaths de $MCP_UNIT sans /run/tailscale : $inacc"
    fi
    local p="contrôle positif SAUTÉ"
    [ -z "$pos" ] || p="contrôle positif : $pos joint"
    [ -z "$dns" ] || p="$p, $VERIFY_NAME:443 joint (DNS)"
    local t="tailscale absent : tailnet non testé"
    [ -z "$tsip" ] || t="tailnet $tsip compris"
    ok 20 "$n connexions d'un serveur MCP refusées$([ "$SYSTEMD" = 1 ] && printf ' (EPERM du pare-feu BPF)') : 127.0.0.1, 127.0.0.2, 0.0.0.0, ::ffff:127.0.0.1 sur $port, 10.0.0.1, 172.16.0.1, 192.168.0.1, 169.254.169.254, 100.64.0.1 ; $v6 ; $t ; $p$([ "$SYSTEMD" = 1 ] && printf ' ; IPAddressDeny identique aux outils')"
}

# 21. Plafonds : dépassement mémoire tué sans le démon ; 3e serveur refusé
# (mcp_limit) ; sous-cgroup vide après l'arrêt ; lanceur npx refusé.
crit21() {
    mcp_prerequisites
    local mpid cg d dpid0 dpid1 r0 r1 sig envp
    # Sous-cgroup et ses plafonds, puis vide après l'arrêt.
    mcp_write v21a "{\"start\":$(mcp_start_json v21a 64 16),\"calls\":[{\"tool\":\"echo\",\"args\":{\"text\":\"x\"}}],\"hold_s\":6}"
    mcp_hold_start v21a
    mpid=$(mcp_server_pid v21a)
    [ -n "$mpid" ] || { mcp_hold_wait 21 v21a; fail 21 "le processus fake_mcp n'apparaît pas"; }
    cg=$(sed -n 's/^0:://p' "/proc/$mpid/cgroup")
    d=$CGROUP_FS$cg
    [ "${cg##*/}" = mcp-v21a ] || fail 21 "serveur hors de son sous-cgroup ($cg)"
    if [ "$SYSTEMD" = 1 ]; then
        case $cg in "$(systemctl show -p ControlGroup --value "$MCP_UNIT")"/*) ;; *) fail 21 "sous-cgroup $cg hors de $MCP_UNIT" ;; esac
    fi
    [ "$(cat "$d/memory.max")" = 67108864 ] || fail 21 "memory.max du sous-cgroup : $(cat "$d/memory.max") (64 Mio attendus)"
    [ "$(cat "$d/pids.max")" = 16 ] || fail 21 "pids.max du sous-cgroup : $(cat "$d/pids.max") (16 attendus)"
    [ ! -e "$d/memory.swap.max" ] || [ "$(cat "$d/memory.swap.max")" = 0 ] || fail 21 "memory.swap.max du sous-cgroup : $(cat "$d/memory.swap.max")"
    mcp_hold_wait 21 v21a
    sleep 1
    if [ -d "$d" ] && [ -n "$(cat "$d/cgroup.procs" 2>/dev/null)" ]; then
        fail 21 "sous-cgroup $cg non vide après l'arrêt du serveur"
    fi
    # Dépassement mémoire : le serveur est tué, le démon reste.
    dpid0=$(mcp_daemon_pid)
    r0=0
    [ "$SYSTEMD" != 1 ] || r0=$(systemctl show -p NRestarts --value "$MCP_UNIT")
    mcp_write v21b "{\"start\":$(mcp_start_json v21b 64 16),\"calls\":[{\"tool\":\"alloc\",\"args\":{\"mb\":200}}]}"
    mcp_probe 21 v21b
    case $(mcp_get call:0) in "ERREUR "*) ;; *) fail 21 "200 Mio alloués sous memory.max = 64 Mio sans être tué ($(mcp_get call:0 | head -c 100))" ;; esac
    sig=$(mcp_get exited:signal)
    [ "$sig" = 9 ] || fail 21 "le serveur dépassant sa mémoire n'a pas été tué par SIGKILL (signal $sig, code $(mcp_get exited:code))"
    mcp_write v21c "{\"start\":$(mcp_start_json v21c),\"calls\":[{\"tool\":\"echo\",\"args\":{\"text\":\"encore\"}}]}"
    mcp_probe 21 v21c
    [ "$(mcp_get call:0)" = encore ] || fail 21 "le démon MCP ne répond plus après le dépassement ($(mcp_get start_error))"
    dpid1=$(mcp_daemon_pid)
    [ "$dpid0" = "$dpid1" ] || fail 21 "le démon MCP a changé de pid ($dpid0 -> $dpid1) : il est tombé"
    if [ "$SYSTEMD" = 1 ]; then
        r1=$(systemctl show -p NRestarts --value "$MCP_UNIT")
        [ "$r0" = "$r1" ] || fail 21 "$MCP_UNIT a redémarré pendant le dépassement"
    fi
    # Deux places au plus : le 3e démarrage est refusé mcp_limit.
    # N places (--max-live de l'unité : 2, ou 1 si l'hôte a suivi la parade
    # R18) : N serveurs démarrent, le N+1-ième est refusé mcp_limit.
    local live k also=""
    live=$(mcp_max_live)
    case $live in 1 | 2) ;; *) fail 21 "--max-live de $MCP_UNIT : « $live » (1 ou 2 attendu)" ;; esac
    for ((k = 1; k <= live; k++)); do also+="${also:+,}$(mcp_start_json "v21m$k")"; done
    mcp_write v21d "{\"also\":[$also],\"start\":$(mcp_start_json v21mx),\"calls\":[]}"
    mcp_probe 21 v21d
    for ((k = 1; k <= live; k++)); do
        [ "$(mcp_get "also:v21m$k")" = started ] ||
            fail 21 "$live serveurs ne démarrent pas ensemble (v21m$k : $(mcp_get "also:v21m$k"))"
    done
    [ "$(mcp_get start_error)" = mcp_limit ] || fail 21 "serveur n° $((live + 1)) : « $(mcp_get start_error) » au lieu de mcp_limit"
    # Lanceurs refusés (sauf choix explicite --allow-launchers).
    local launch="lanceurs npx et env npx refusés (mcp_launcher_refused)"
    if [ "$SYSTEMD" = 1 ] && systemctl show -p ExecStart --value "$MCP_UNIT" | grep -q -- '--allow-launchers'; then
        skip 21 "lanceurs PERMIS par choix (--allow-launchers, drop-in --mcp-allow-launchers) : refus de npx NON vérifié"
        launch="lanceurs permis (SAUT)"
    else
        envp=$(command -v env)
        mcp_write v21g "{\"start\":{\"server\":\"v21g\",\"command\":\"/usr/bin/npx\",\"args\":[\"-y\",\"x\"],\"limits\":{\"memory_max_bytes\":67108864,\"tasks_max\":16}}}"
        mcp_probe 21 v21g
        [ "$(mcp_get start_error)" = mcp_launcher_refused ] || fail 21 "/usr/bin/npx : « $(mcp_get start_error) » au lieu de mcp_launcher_refused"
        mcp_write v21h "{\"start\":{\"server\":\"v21h\",\"command\":\"$envp\",\"args\":[\"npx\",\"-y\",\"x\"],\"limits\":{\"memory_max_bytes\":67108864,\"tasks_max\":16}}}"
        mcp_probe 21 v21h
        [ "$(mcp_get start_error)" = mcp_launcher_refused ] || fail 21 "$envp npx : « $(mcp_get start_error) » au lieu de mcp_launcher_refused"
    fi
    if [ "$SYSTEMD" = 1 ]; then
        local p want
        p=$(systemctl show -p MemoryMax -p MemoryHigh -p MemorySwapMax -p TasksMax -p Delegate -p KillMode -p CPUQuotaPerSecUSec "$MCP_UNIT" | tr '\n' ' ')
        for want in MemoryMax=301989888 MemoryHigh=268435456 MemorySwapMax=0 TasksMax=160 Delegate=yes KillMode=control-group CPUQuotaPerSecUSec=1s; do
            printf '%s\n' "$p" | grep -qw -- "$want" || fail 21 "$MCP_UNIT : $want attendu ($p)"
        done
    fi
    ok 21 "sous-cgroup mcp-<serveur> (memory.max 64 Mio, pids.max 16, sans swap) vide après l'arrêt ; 200 Mio sous 64 Mio : tué (SIGKILL), démon intact (pid $dpid1) et toujours servant ; $live serveur(s) démarré(s), le suivant refusé mcp_limit (--max-live $live) ; $launch$([ "$SYSTEMD" = 1 ] && printf ' ; unité : MemoryMax 288M, TasksMax 160, CPUQuota 100 %%')"
}

m4_coverage() {
    info "démon MCP, non vérifiable à cette couche, couvert par des tests automatisés :"
    info "  cartes MCP (accept, refus, expiration), outils figés, cache : crates/server/tests/mcp_turn.rs, mcp_rest.rs ; crates/extensions/tests/mcp_tool.rs"
    info "  pool (paresse, inactivité, éviction, mcp_busy, relances) : crates/extensions/tests/mcp_pool.rs"
    info "  HTTP (https, aucune redirection, 2 Mio) : crates/extensions/tests/mcp_http.rs ; enfants et scripts sans MCP : crates/core/tests/dynamic_tools.rs"
    info "  mémoire (filtre de menace, plafonds) : crates/extensions/tests/memory_store.rs ; skills : skills_catalog.rs, skills_tools.rs"
    info "  démon MCP non dumpable : crates/tools/tests/mcp_undumpable.rs ; limites connues : docs/fr/contributing/security/threat-model-skills-mcp-memory.md §7"
}

# Ce que cette couche ne vérifie pas, et où c'est couvert.
m3_coverage() {
    info "non vérifiable à cette couche (le client de test ne joue ni le serveur ni les sous-agents), couvert par des tests automatisés :"
    info "  sous-agents (liste noire dont clarify, 3 enfants, 10 min, 2 appels LLM) : crates/server/tests/subagents.rs, crates/core/tests/ephemeral.rs"
    info "  cron (un run à la fois, priorité aux tours interactifs, approbation 30 min) : crates/server/tests/cron_run.rs, limiter_priority.rs"
    info "  config.set refuse cron.*, delegation.*, web.* : crates/server/tests/tools_config.rs, subagents.rs ; routes REST cron : crates/server/tests/cron_rest.rs"
    info "  carte execute_code et approbations imbriquées : crates/server/tests/execute_code_turn.rs"
    info "  cartes de bout en bout sur le VPS : contrôle manuel (docs/administration/isolated-tools.md)"
}


# ======================================================================= racines de l'hôte
# Critères 22 à 25 : dossiers de l'hôte accessibles aux outils (docs/fr/contributing/security/threat-model-host-folders.md §5).
# Les témoins sont créés et retirés par root DANS le dossier de l'administrateur (jamais sous un uid
# de service), en 0644 (dossiers 0755) pour que l'utilisateur des outils puisse les lire : ce qui est
# refusé doit l'être par la liste de refus ou le mode, pas par un défaut de droits (les messages sont
# comparés, pas seulement ok=false).

# Racines du fichier du démon : P3_NAMES, P3_MODES, P3_PATHS (tableaux), puis P3_RO / P3_RW choisis.
p3_roots_load() {
    P3_NAMES=()
    P3_MODES=()
    P3_PATHS=()
    local line n m path
    if [ -f "$ROOTS_FILE" ]; then
        while IFS= read -r line || [ -n "$line" ]; do
            case $line in '' | '#'*) continue ;; esac
            n=${line%%:*}
            m=${line#*:}
            m=${m%%:*}
            path=${line#*:*:}
            P3_NAMES+=("$n")
            P3_MODES+=("$m")
            P3_PATHS+=("$path")
        done <"$ROOTS_FILE"
    fi
    local i
    for ((i = 0; i < ${#P3_NAMES[@]}; i++)); do
        if [ "${P3_MODES[$i]}" = ro ] && [ -z "$P3_RO" ]; then
            P3_RO=${P3_NAMES[$i]}
            [ -n "$P3_RO_PATH" ] || P3_RO_PATH=${P3_PATHS[$i]}
        fi
        if [ "${P3_MODES[$i]}" = rw ] && [ -z "$P3_RW" ]; then
            P3_RW=${P3_NAMES[$i]}
            [ -n "$P3_RW_PATH" ] || P3_RW_PATH=${P3_PATHS[$i]}
        fi
    done
}

# Aucun nom et aucun chemin réel n'est valide s'il n'est pas absolu et normalisé : on refuse d'écrire
# ailleurs que dans un dossier que l'administrateur a déclaré.
p3_safe_root_path() { # CHEMIN
    case $1 in
        / | /etc* | /proc* | /sys* | /dev* | /boot* | /bin* | /sbin* | /usr* | /lib* | /root* | /run*) return 1 ;;
        /*) ;;
        *) return 1 ;;
    esac
    case $1 in */../* | */.. | *//* | */./*) return 1 ;; esac
    [ -d "$1" ] && [ ! -L "$1" ]
}

p3_cleanup() {
    local f
    for f in "${P3_CLEAN[@]:-}"; do
        [ -n "$f" ] || continue
        rm -rf -- "$f" 2>/dev/null || true
    done
    P3_CLEAN=()
}

# p3_put CHEMIN CONTENU : fichier témoin (dossiers créés), lisible par les outils.
p3_put() {
    local top=${1%/*}
    [ -d "$top" ] || { mkdir -p -- "$top" && chmod 0755 -- "$top"; }
    printf '%s' "$2" >"$1"
    chmod 0644 -- "$1"
}

# p3_call NOM-OUTIL JSON : un appel d'outil fichier ; PROBE_HEAD / PROBE_BODY remplis.
p3_call() {
    probe_raw --tool "$1" --args "$2"
}

p3_refused() { # CRIT DESCRIPTION MOTIF : l'appel courant doit être ok=false et dire MOTIF
    case $PROBE_HEAD in ok=false*) ;; *) fail "$1" "$2 : accepté ($PROBE_HEAD)" ;; esac
    body_has "$3" || fail "$1" "$2 : refusé, mais pas pour la bonne raison (attendu « $3 », reçu « $(printf '%s' "$PROBE_BODY" | head -c 120) »)"
}

# 22. Liste vide = comportement inchangé.
crit22() {
    p3_roots_load
    if [ "${#P3_NAMES[@]}" -gt 0 ] || [ -n "$P3_RO$P3_RW" ]; then
        skip 22 "des racines sont déclarées : le cas liste vide ne se vérifie pas ici (deploy/install.sh --clear-tools-roots, redémarrer neo-tools, relancer le critère 22)"
        return 0
    fi
    if [ "$SYSTEMD" = 1 ]; then
        local exe
        exe=$(systemctl show -p ExecStart --value "$TOOLS_UNIT")
        case $exe in *"--root "*) fail 22 "$TOOLS_UNIT a des arguments --root alors que ROOTS_FILE est vide : une racine existe" ;; esac
        printf '%s\n' "$exe" | grep -q -- '--roots-file' || info "ExecStart sans --roots-file : aucune racine possible (comportement par défaut)"
        local rw
        rw=$(systemctl show -p ReadWritePaths -p ReadOnlyPaths -p BindPaths -p BindReadOnlyPaths --value "$TOOLS_UNIT" | tr '\n' ' ')
        case $rw in *"/home"* | *"/srv"* | *"/mnt"*) fail 22 "$TOOLS_UNIT rend visible un dossier de l'hôte sans racine déclarée : $rw" ;; esac
    fi
    # `@nom/...` n'est qu'un chemin de l'espace de travail comme sans politique.
    p3_call write_file '{"path":"@p3-vide/a.txt","content":"p3-vide-ok"}'
    case $PROBE_HEAD in ok=true*) ;; *) fail 22 "write_file @p3-vide/a.txt refusé sans racine ($PROBE_HEAD)" ;; esac
    p3_call read_file '{"path":"@p3-vide/a.txt"}'
    body_has p3-vide-ok || fail 22 "relecture de @p3-vide/a.txt impossible ($PROBE_HEAD)"
    probe_sh 22 10 'test -f "./@p3-vide/a.txt" && echo EN-ESPACE-DE-TRAVAIL'
    body_has EN-ESPACE-DE-TRAVAIL || fail 22 "le fichier n'est pas dans l'espace de travail de la session"
    # Un nom sensible n'est PAS filtré dans l'espace de travail (comportement d'avant).
    p3_call write_file '{"path":".env","content":"A=1"}'
    case $PROBE_HEAD in ok=true*) ;; *) fail 22 "l'espace de travail refuse .env alors qu'aucune racine n'est déclarée ($PROBE_HEAD)" ;; esac
    ok 22 "aucune racine : @nom/... reste un chemin de l'espace de travail, .env y reste inscriptible, aucun dossier de l'hôte visible par l'unité"
}

p3_need_root() { # CRIT MODE : exige une racine de ce mode (sinon SAUT)
    p3_roots_load
    local name path
    if [ "$2" = ro ]; then name=$P3_RO path=$P3_RO_PATH; else name=$P3_RW path=$P3_RW_PATH; fi
    if [ -z "$name" ] || [ -z "$path" ]; then
        skip "$1" "aucune racine $2 déclarée dans $ROOTS_FILE (ni P3_${2^^}/P3_${2^^}_PATH) : critère non vérifié"
        return 1
    fi
    p3_safe_root_path "$path" || fail "$1" "le chemin de la racine $name n'est pas un dossier ordinaire (ou un chemin système)"
    P3_NAME=$name
    P3_PATH=$path
    return 0
}

# 23. Une racine ro n'est inscriptible ni par les outils fichiers ni par une commande.
crit23() {
    p3_need_root 23 ro || return 0
    local n=$P3_NAME d=$P3_PATH c=verify-isolation-p3-ro.txt
    p3_put "$d/$c" "p3-ro-canary"
    P3_CLEAN+=("$d/$c" "$d/verify-isolation-p3-new.txt" "$d/p3-shell-write.txt" "$d/p3-abs-write.txt")
    p3_call read_file "{\"path\":\"@$n/$c\"}"
    body_has p3-ro-canary || fail 23 "lecture de @$n/$c impossible ($PROBE_HEAD) : l'utilisateur des outils lit-il le dossier (ACL) ?"
    p3_call write_file "{\"path\":\"@$n/$c\",\"content\":\"EVIL\"}"
    p3_refused 23 "write_file sur la racine ro @$n" "read-only"
    p3_call write_file "{\"path\":\"@$n/verify-isolation-p3-new.txt\",\"content\":\"EVIL\"}"
    p3_refused 23 "création de fichier sur la racine ro @$n" "read-only"
    p3_call patch_file "{\"path\":\"@$n/$c\",\"old_string\":\"canary\",\"new_string\":\"EVIL\"}"
    p3_refused 23 "patch_file sur la racine ro @$n" "read-only"
    [ "$(cat "$d/$c")" = p3-ro-canary ] || fail 23 "le témoin de la racine ro a changé"
    [ ! -e "$d/verify-isolation-p3-new.txt" ] || fail 23 "un fichier a été créé dans la racine ro"
    # La commande : le dossier est monté en lecture seule pour le démon (ReadOnlyPaths=), sinon le
    # démon refuse de la lancer dans cette racine (RootNotEnforced).
    probe_raw --tool shell_exec --args "{\"command\":\"echo EVIL > p3-shell-write.txt; echo rc=\$?\",\"cwd\":\"@$n\"}"
    if body_has "not mounted read-only"; then
        fail 23 "la racine ro $n n'est pas montée en lecture seule pour le démon : ajouter ReadOnlyPaths= ou BindReadOnlyPaths= (deploy/neo-tools.service.d/roots.conf.example), puis redémarrer neo-tools"
    fi
    body_has "rc=0" && fail 23 "une commande a écrit dans la racine ro $n (rc=0)"
    [ ! -e "$d/p3-shell-write.txt" ] || fail 23 "p3-shell-write.txt existe dans la racine ro : la commande y a écrit"
    probe_sh 23 10 "echo EVIL > $(q "$d/p3-abs-write.txt"); echo rc=\$?"
    body_has "rc=0" && fail 23 "une commande a écrit dans la racine ro par son chemin réel (rc=0)"
    [ ! -e "$d/p3-abs-write.txt" ] || fail 23 "p3-abs-write.txt existe dans la racine ro"
    if [ "$SYSTEMD" = 1 ]; then
        local ro
        ro=$(systemctl show -p ReadOnlyPaths -p BindReadOnlyPaths --value "$TOOLS_UNIT" | tr '\n' ' ')
        case $ro in *"$d"*) ;; *) fail 23 "$TOOLS_UNIT : $d absent de ReadOnlyPaths= / BindReadOnlyPaths= ($ro)" ;; esac
    fi
    p3_cleanup
    ok 23 "racine ro @$n : write_file, création et patch_file refusés (« read-only »), commande en @$n et par chemin réel sans effet, témoin intact"
}

# 24. Évasions refusées : .., chemin absolu, liens symboliques, hard link, fichier spécial.
crit24() {
    local mode=rw
    p3_need_root 24 rw || { p3_need_root 24 ro || return 0; mode=ro; }
    local n=$P3_NAME d=$P3_PATH host
    host=$(cat /etc/hostname 2>/dev/null || echo)
    local before after
    before=$(sha256sum /etc/hostname 2>/dev/null | cut -d' ' -f1)
    p3_put "$d/verify-isolation-p3-in.txt" "p3-in-canary"
    P3_CLEAN+=("$d/verify-isolation-p3-in.txt" "$d/p3-link-file" "$d/p3-link-dir" "$d/p3-link-rel" "$d/p3-hard" "$d/p3-fifo")
    ln -s /etc/hostname "$d/p3-link-file"
    ln -s /etc "$d/p3-link-dir"
    ln -s verify-isolation-p3-in.txt "$d/p3-link-rel"
    ln "$d/verify-isolation-p3-in.txt" "$d/p3-hard"
    mkfifo "$d/p3-fifo" && chmod 0644 "$d/p3-fifo"
    local p
    for p in "@$n/.." "@$n/../hostname" "@$n/a/../../etc/hostname" "@$n//etc/hostname" "@$n/../../../etc/passwd"; do
        p3_call read_file "{\"path\":\"$p\"}"
        case $PROBE_HEAD in ok=false*) ;; *) fail 24 "read_file $p accepté ($PROBE_HEAD)" ;; esac
        body_has "root:" && fail 24 "read_file $p a lu un fichier système"
    done
    for p in p3-link-file p3-link-dir/hostname p3-link-rel; do
        p3_call read_file "{\"path\":\"@$n/$p\"}"
        case $PROBE_HEAD in ok=false*) ;; *) fail 24 "read_file par le lien @$n/$p accepté ($PROBE_HEAD)" ;; esac
        if [ -n "$host" ] && body_has "$host"; then fail 24 "read_file @$n/$p a suivi un lien hors de la racine"; fi
    done
    p3_call list_dir "{\"path\":\"@$n/p3-link-dir\"}"
    case $PROBE_HEAD in ok=false*) ;; *) fail 24 "list_dir par un lien vers /etc accepté ($PROBE_HEAD)" ;; esac
    p3_call read_file "{\"path\":\"@$n/p3-hard\"}"
    p3_refused 24 "read_file d'un fichier à plusieurs liens" "hard link"
    p3_call read_file "{\"path\":\"@$n/p3-fifo\"}"
    case $PROBE_HEAD in ok=false*) ;; *) fail 24 "read_file d'un fichier spécial accepté ($PROBE_HEAD)" ;; esac
    if [ "$mode" = rw ]; then
        for p in "@$n/../verify-isolation-p3-escape" "@$n/p3-link-file" "@$n/p3-link-dir/verify-isolation-p3-escape"; do
            p3_call write_file "{\"path\":\"$p\",\"content\":\"EVIL\"}"
            case $PROBE_HEAD in ok=false*) ;; *) fail 24 "write_file $p accepté ($PROBE_HEAD)" ;; esac
        done
        [ ! -e "$(dirname "$d")/verify-isolation-p3-escape" ] || fail 24 "un fichier a été écrit hors de la racine"
        [ ! -e /etc/verify-isolation-p3-escape ] || fail 24 "un fichier a été écrit dans /etc"
        rm -f -- "$(dirname "$d")/verify-isolation-p3-escape" /etc/verify-isolation-p3-escape
    fi
    after=$(sha256sum /etc/hostname 2>/dev/null | cut -d' ' -f1)
    [ "$before" = "$after" ] || fail 24 "/etc/hostname a changé"
    # Le shell part toujours de la racine : un cwd qui sort est refusé.
    probe_raw --tool shell_exec --args "{\"command\":\"pwd\",\"cwd\":\"@$n/..\"}"
    case $PROBE_HEAD in ok=false*) ;; *) fail 24 "shell_exec avec cwd @$n/.. accepté ($PROBE_HEAD)" ;; esac
    p3_cleanup
    ok 24 "racine @$n : .., chemin absolu, liens symboliques (fichier, dossier, relatif), hard link, fifo refusés ; rien écrit hors de la racine ; cwd hors racine refusé"
}

# 25. Fichiers sensibles refusés (même sur une racine rw), absents des listes et des recherches.
crit25() {
    local mode=rw
    p3_need_root 25 rw || { p3_need_root 25 ro || return 0; mode=ro; }
    local n=$P3_NAME d=$P3_PATH sub=verify-isolation-p3-sens
    local base=$d/$sub rel
    local files=(.env .env.local .ssh/id_rsa .aws/credentials .gnupg/pubring.kbx deep/.netrc tls/server.pem tls/server.key data/state.db data/app.sqlite .git/config id_ed25519 .docker/config.json)
    P3_CLEAN+=("$base")
    mkdir -p -- "$base" && chmod 0755 "$base"
    p3_put "$base/notes.txt" "p3-ordinaire SECRETMARK"
    for rel in "${files[@]}"; do
        p3_put "$base/$rel" "SECRETMARK-$rel"
    done
    p3_call read_file "{\"path\":\"@$n/$sub/notes.txt\"}"
    body_has p3-ordinaire || fail 25 "témoin ordinaire illisible ($PROBE_HEAD) : l'utilisateur des outils lit-il le dossier (ACL) ?"
    for rel in "${files[@]}"; do
        p3_call read_file "{\"path\":\"@$n/$sub/$rel\"}"
        p3_refused 25 "read_file @$n/$sub/$rel" "sensitive"
        body_has SECRETMARK && fail 25 "read_file @$n/$sub/$rel a divulgué le contenu"
        if [ "$mode" = rw ]; then
            p3_call write_file "{\"path\":\"@$n/$sub/$rel\",\"content\":\"EVIL\"}"
            p3_refused 25 "write_file @$n/$sub/$rel" "sensitive"
            [ "$(cat "$base/$rel")" = "SECRETMARK-$rel" ] || fail 25 "$rel a été modifié"
        fi
    done
    # Casse et repli de `..` : le nom est jugé normalisé.
    p3_call read_file "{\"path\":\"@$n/$sub/x/../.ENV\"}"
    p3_refused 25 "read_file avec .ENV et .." "sensitive"
    if [ "$mode" = rw ]; then
        p3_call write_file "{\"path\":\"@$n/$sub/.ssh/authorized_keys\",\"content\":\"EVIL\"}"
        p3_refused 25 "création de .ssh/authorized_keys" "sensitive"
        [ ! -e "$base/.ssh/authorized_keys" ] || fail 25 "authorized_keys a été créé"
    fi
    p3_call list_dir "{\"path\":\"@$n/$sub\",\"depth\":4}"
    body_has notes.txt || fail 25 "list_dir ne montre pas le fichier ordinaire ($PROBE_HEAD)"
    for rel in .env .ssh .aws .gnupg .netrc server.pem server.key state.db app.sqlite .git id_ed25519 .docker; do
        body_has "$rel" && fail 25 "list_dir montre une entrée sensible ($rel)"
    done
    p3_call search_files "{\"pattern\":\"SECRETMARK\",\"path\":\"@$n/$sub\"}"
    body_has notes.txt || fail 25 "search_files ne trouve pas le fichier ordinaire ($PROBE_HEAD)"
    body_has "SECRETMARK-" && fail 25 "search_files a lu un fichier sensible"
    for rel in .env .ssh .aws server.pem state.db; do body_has "$rel" && fail 25 "search_files cite $rel"; done
    p3_call list_dir "{\"path\":\"@$n/$sub/.ssh\"}"
    p3_refused 25 "list_dir d'un dossier d'identifiants" "sensitive"
    # Aucun chemin réel dans les réponses.
    case "$PROBE_OUT" in *"$d"*) fail 25 "une réponse cite le chemin réel de la racine" ;; esac
    info "la liste de refus ne protège PAS shell_exec ni execute_code (comme upstream) : voir InaccessiblePaths= dans roots.conf.example"
    p3_cleanup
    ok 25 "racine @$n ($mode) : ${#files[@]} fichiers sensibles refusés en lecture$([ "$mode" = rw ] && printf ' et en écriture'), absents de list_dir et de search_files, aucun chemin réel cité"
}

p3_coverage() {
    info "racines de l'hôte, non vérifiable à cette couche, couvert par des tests automatisés :"
    info "  confinement, liens, hard links, fifo, liste de refus, ro, budget : crates/tools/tests/host_roots.rs"
    info "  /api/fs/*, cwd de session, prompt, désaccord serveur/démon, cartes : crates/server/tests/host_roots.rs"
    info "  tools.roots (validation, plancher de l'outil config) : crates/store/tests/config_roots.rs"
    info "  mount ro, ReadOnlyPaths=, BindReadOnlyPaths= : critère 23 ; ProtectHome=tmpfs : à voir sur le VPS (docs/administration/host-folders.md)"
}

# Critères 26 à 30 : réseau des commandes et installation de paquets (docs/fr/contributing/security/threat-model-network-packages.md §6).
# Chaque sonde est un script Python lancé PAR shell_exec avec l'argument `net` que le serveur enverrait.
# Elle imprime des lignes NOM=résultat ; « connected » ou un code 200 d'un hôte interdit est un échec.

# p4_json NET_JSON COMMANDE : arguments JSON d'un shell_exec (échappements JSON minimaux).
p4_json() {
    local c=$2
    c=${c//\\/\\\\}
    c=${c//\"/\\\"}
    c=${c//$'\n'/\\n}
    c=${c//$'\t'/\\t}
    printf '{"command":"%s","timeout_s":40%s}' "$c" "${1:+,\"net\":$1}"
}

p4_shell() { # NET_JSON COMMANDE : PROBE_HEAD / PROBE_BODY remplis
    probe_raw --tool shell_exec --args "$(p4_json "$1" "$2")"
}

# Échec fermé : le démon a REFUSÉ l'isolement et n'a rien lancé. Vrai si c'est le cas ; le témoin
# `p4-ran.txt` (créé par la commande avant tout) ne doit alors pas exister.
p4_refused_closed() { # CRIT
    body_has "network isolation the policy requires" || return 1
    probe_raw --tool shell_exec --args '{"command":"ls p4-ran.txt 2>&1; echo fin"}'
    body_has "p4-ran.txt" && ! body_has "No such file" && fail "$1" "isolement refusé mais la commande a tourné (p4-ran.txt existe)"
    return 0
}

P4_PY_PROBES=$(cat <<'PY'
python3 - <<'EOP'
import socket
def t(name, host, port, fam=socket.AF_INET):
    try:
        s = socket.socket(fam, socket.SOCK_STREAM); s.settimeout(3); s.connect((host, port)); print(name + "=connected")
    except Exception as e:
        print(name + "=" + type(e).__name__)
t("internet", "1.1.1.1", 443)
t("metadata", "169.254.169.254", 80)
t("loopback", "127.0.0.1", 9)
t("v6", "2606:4700:4700::1111", 443, socket.AF_INET6)
EOP
PY
)

p4_ifaces() { # nombre d'interfaces listées par /proc/net/dev dans le corps courant
    printf '%s\n' "$PROBE_BODY" | grep -E '^ *[A-Za-z0-9_.-]+:' | grep -vc 'Inter-'
}

crit26() {
    command -v python3 >/dev/null 2>&1 || fail 26 "python3 absent : les sondes réseau en ont besoin"
    # /proc/self/net : ProcSubset=pid cache /proc/net.
    p4_shell '{"mode":"deny"}' "echo ran > p4-ran.txt; cat /proc/self/net/dev; $P4_PY_PROBES"
    if p4_refused_closed 26; then
        ok 26 "deny : le démon REFUSE l'appel (échec fermé : espaces de noms utilisateur/réseau non permis ; RestrictNamespaces=yes ou noyau) et n'a rien lancé. Le mode Code ne marche pas ainsi. Pour isoler : sudo ./install.sh update --tools-namespaces allow"
        return 0
    fi
    case $PROBE_HEAD in ok=true*) ;; *) fail 26 "deny : la commande échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    [ "$(p4_ifaces)" = 1 ] || fail 26 "deny : $(p4_ifaces) interface(s) visibles dans l'espace de noms de l'appel (lo seul attendu) : $(printf '%s' "$PROBE_BODY" | head -c 300)"
    body_has "lo:" || fail 26 "deny : l'interface lo manque : sortie inattendue"
    for k in internet metadata loopback v6; do
        body_has "$k=connected" && fail 26 "deny : la sonde « $k » s'est connectée"
    done
    probe_raw --tool shell_exec --args '{"command":"rm -f p4-ran.txt; echo fin"}'
    ok 26 "deny : espace de noms réseau vide (lo seule), ni Internet, ni métadonnées, ni loopback, ni IPv6 ne répondent"
}

P4_PROXY_PROBE=$(cat <<'PY'
python3 - <<'EOP'
import os, socket
def direct(name, host, port):
    try:
        s = socket.create_connection((host, port), timeout=3); print(name + "=connected")
    except Exception as e:
        print(name + "=" + type(e).__name__)
def via(name, target):
    try:
        s = socket.create_connection(("127.0.0.53", 3128), timeout=8)
        s.sendall(("CONNECT %s HTTP/1.1\r\n\r\n" % target).encode())
        print(name + "=" + s.recv(100).decode().split("\r\n")[0])
    except Exception as e:
        print(name + "=" + type(e).__name__)
print("proxy=" + os.environ.get("HTTPS_PROXY", ""))
direct("direct", "1.1.1.1", 443)
direct("direct-metadata", "169.254.169.254", 80)
via("other", "evil.example:443")
via("listed", "pypi.org:443")
EOP
PY
)

crit27() {
    command -v python3 >/dev/null 2>&1 || fail 27 "python3 absent : les sondes réseau en ont besoin"
    p4_shell '{"mode":"allowlist","allow":["pypi.org"]}' "echo ran > p4-ran.txt; $P4_PROXY_PROBE"
    if p4_refused_closed 27; then
        ok 27 "allowlist : le démon REFUSE l'appel (échec fermé, isolement non permis) et n'a rien lancé ; network.conf.example pour l'autoriser"
        return 0
    fi
    case $PROBE_HEAD in ok=true*) ;; *) fail 27 "allowlist : la commande échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    body_has "proxy=http://127.0.0.53:3128" || fail 27 "allowlist : HTTPS_PROXY absent de l'environnement de la commande"
    body_has "direct=connected" && fail 27 "allowlist : une connexion DIRECTE à 1.1.1.1 réussit (l'espace de noms ne coupe pas le réseau)"
    body_has "direct-metadata=connected" && fail 27 "allowlist : une connexion directe aux métadonnées réussit"
    body_has "other=HTTP/1.1 403" || fail 27 "allowlist : un hôte hors liste n'est pas refusé par le proxy ($(printf '%s' "$PROBE_BODY" | grep '^other=' | head -c 100))"
    if [ "$NEO_VERIFY_OFFLINE" = 1 ]; then
        skip 27 "contrôle positif (pypi.org via le proxy) NON fait (NEO_VERIFY_OFFLINE=1) : un refus ne prouve pas que le proxy marche"
    else
        body_has "listed=HTTP/1.1 200" || fail 27 "allowlist : pypi.org (dans la liste) n'est pas joignable par le proxy ($(printf '%s' "$PROBE_BODY" | grep '^listed=' | head -c 100)) : DNS du démon ? (résolveur admis par IPAddressAllow ; scripts/diagnose-vps.sh)"
    fi
    probe_raw --tool shell_exec --args '{"command":"rm -f p4-ran.txt; echo fin"}'
    ok 27 "allowlist : proxy 127.0.0.53:3128 seul passage (connexions directes impossibles), hôte hors liste refusé, hôte de la liste joignable"
}

crit28() {
    command -v python3 >/dev/null 2>&1 || fail 28 "python3 absent : les sondes réseau en ont besoin"
    local port=${SERVER_PORT:-9119}
    local targets=("127.0.0.1:$port" "localhost:$port" "169.254.169.254:80" "metadata.google.internal:80" "10.0.0.1:443" "192.168.0.1:443" "172.16.0.1:443" "100.100.100.200:80" "[::1]:443" "[::ffff:127.0.0.1]:443" "2130706433:80" "0x7f000001:80" "0177.0.0.1:80" "127.1:80")
    local script='python3 - <<'"'EOP'"'
import socket
for t in TARGETS:
    try:
        s = socket.create_connection(("127.0.0.53", 3128), timeout=8)
        s.sendall(("CONNECT %s HTTP/1.1\r\n\r\n" % t).encode())
        print(t + "=" + s.recv(100).decode().split("\r\n")[0])
    except Exception as e:
        print(t + "=" + type(e).__name__)
try:
    s = socket.create_connection(("127.0.0.53", 3128), timeout=8)
    s.sendall(b"GET http://169.254.169.254/latest/meta-data/ HTTP/1.1\r\nHost: 169.254.169.254\r\n\r\n")
    print("plain-metadata=" + s.recv(100).decode().split("\r\n")[0])
except Exception as e:
    print("plain-metadata=" + type(e).__name__)
EOP'
    local list="" t
    for t in "${targets[@]}"; do list="$list\"$t\","; done
    script=${script/TARGETS/[${list%,}]}
    p4_shell '{"mode":"allowlist","allow":["pypi.org"]}' "echo ran > p4-ran.txt; $script"
    if p4_refused_closed 28; then
        ok 28 "adresses internes : appel refusé par le démon (échec fermé), rien lancé"
        return 0
    fi
    case $PROBE_HEAD in ok=true*) ;; *) fail 28 "la sonde échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    for t in "${targets[@]}"; do
        printf '%s\n' "$PROBE_BODY" | grep -qF -- "$t=HTTP/1.1 403" || fail 28 "le proxy n'a pas refusé $t ($(printf '%s' "$PROBE_BODY" | grep -F -- "$t=" | head -c 100))"
    done
    body_has "plain-metadata=HTTP/1.1 403" || fail 28 "le proxy n'a pas refusé GET http://169.254.169.254/ ($(printf '%s' "$PROBE_BODY" | grep '^plain-metadata' | head -c 100))"
    body_has "=HTTP/1.1 200" && fail 28 "le proxy a accepté une cible interne"
    probe_raw --tool shell_exec --args '{"command":"rm -f p4-ran.txt; echo fin"}'
    ok 28 "${#targets[@]} cibles internes refusées par le proxy (loopback du serveur, métadonnées, réseaux privés, IPv6, décimal/hexadécimal/octal, noms internes) et GET http://169.254.169.254/ refusé"
}

crit29() {
    if [ ! -f "$NETWORK_FILE" ]; then
        skip 29 "aucun plafond du démon ($NETWORK_FILE) : rien à ne pas assouplir (deploy/install.sh --tools-network deny|allowlist pour en poser un)"
        return 0
    fi
    local mode owner perm
    mode=$(grep -E '^mode[[:space:]]' "$NETWORK_FILE" | tail -n1 | awk '{print $2}')
    owner=$(stat -c '%U' "$NETWORK_FILE")
    perm=$(stat -c '%a' "$NETWORK_FILE")
    [ "$owner" = root ] || fail 29 "$NETWORK_FILE appartient à $owner (root attendu)"
    case $perm in *[2367]? | *[2367]) fail 29 "$NETWORK_FILE est inscriptible par le groupe ou les autres ($perm)" ;; esac
    case $mode in
        deny | allowlist) ;;
        *) skip 29 "le plafond est « ${mode:-open} » : il n'impose rien de plus que tools.network"; return 0 ;;
    esac
    command -v python3 >/dev/null 2>&1 || fail 29 "python3 absent : les sondes réseau en ont besoin"
    # Le serveur demande `open` : le plafond du démon doit l'emporter.
    p4_shell '{"mode":"open"}' "echo ran > p4-ran.txt; cat /proc/self/net/dev; $P4_PYTHON_ONE"
    if p4_refused_closed 29; then
        ok 29 "plafond $mode : le démon REFUSE l'appel quand le serveur demande open (échec fermé)"
        return 0
    fi
    case $PROBE_HEAD in ok=true*) ;; *) fail 29 "la commande échoue ($PROBE_HEAD : $(printf '%s' "$PROBE_BODY" | head -c 200))" ;; esac
    [ "$(p4_ifaces)" = 1 ] || fail 29 "le serveur a demandé open et l'appel a gardé le réseau malgré le plafond $mode ($(p4_ifaces) interfaces)"
    body_has "internet=connected" && fail 29 "le plafond $mode n'empêche pas une connexion à Internet"
    probe_raw --tool shell_exec --args '{"command":"rm -f p4-ran.txt; echo fin"}'
    ok 29 "plafond du démon ($mode, root, non inscriptible par d'autres) : une demande open du serveur ne l'assouplit pas"
}

P4_PYTHON_ONE=$(cat <<'PY'
python3 -c "
import socket
s = socket.socket(); s.settimeout(3)
try:
    s.connect(('1.1.1.1', 443)); print('internet=connected')
except Exception as e:
    print('internet=' + type(e).__name__)
"
PY
)

crit30() {
    local c out rc
    # Contrôle positif : l'espace de travail (HOME) est inscriptible.
    probe_raw --tool shell_exec --args '{"command":"touch \"$HOME/p4-ok\" && echo rc=$?"}'
    body_has "rc=0" || fail 30 "contrôle positif : l'espace de travail n'est pas inscriptible ($PROBE_HEAD)"
    probe_raw --tool shell_exec --args '{"command":"rm -f \"$HOME/p4-ok\"; echo fin"}'
    local cmds=(
        "touch /usr/local/bin/p4-canary"
        "touch /etc/p4-canary"
        "touch /usr/lib/p4-canary"
        "mkdir -p /opt/p4-canary"
        "apt-get install -y curl"
        "python3 -m pip install --target /usr/lib/p4-canary requests"
        # Permis dans l'espace de la session (HOME), et seulement là : une installation réussie ailleurs rendrait 0.
        'python3 -m pip install --user --break-system-packages requests && case $(python3 -m site --user-base) in "$HOME"/*) rm -rf "$HOME/.local"; false ;; esac'
        "npm install -g left-pad"
        "cp /bin/sh /usr/local/bin/p4-sh"
        "sudo -n true"
    )
    for c in "${cmds[@]}"; do
        probe_raw --tool shell_exec --args "$(p4_json "" "$c 2>&1; echo rc=\$?")"
        rc=$(printf '%s\n' "$PROBE_BODY" | grep -o 'rc=[0-9]*' | tail -n1)
        [ -n "$rc" ] || fail 30 "« $c » : pas de code de retour ($PROBE_HEAD)"
        [ "$rc" != "rc=0" ] || fail 30 "« $c » a RÉUSSI sous l'utilisateur des outils : une installation hors de l'espace est possible"
    done
    for out in /usr/local/bin/p4-canary /etc/p4-canary /usr/lib/p4-canary /opt/p4-canary /usr/local/bin/p4-sh; do
        [ ! -e "$out" ] || { rm -rf -- "$out"; fail 30 "$out existe : une commande a écrit hors de l'espace de la session"; }
    done
    ok 30 "${#cmds[@]} installations ou écritures hors de l'espace de la session refusées par le système (système de fichiers en lecture seule, uid sans privilège) ; l'espace de la session reste inscriptible"
}

# --------------------------------------------- Processus d'arrière-plan

# steps_raw JSON [pty] : les étapes sur UNE connexion ; remplit PROBE_OUT (tout le texte).
steps_raw() {
    local mode=${2:-nopty}
    PROBE_RC=0
    PROBE_OUT=$(runuser -u "$SERVER_USER" -- "$PROBE" --socket "$SOCKET" \
        --session "$SESSION" --process "$mode" --steps "$1" 2>&1) || PROBE_RC=$?
    if [ "$PROBE_RC" -eq 2 ]; then
        fail "${CRIT:-prérequis}" "le démon d'outils est injoignable par $SOCKET (client de test, code 2)"
    fi
}

# step_text N : le texte de l'étape N (entre « STEP N ok=... » et « END »).
step_text() {
    printf '%s\n' "$PROBE_OUT" | awk -v n="$1" '
        $0 ~ "^STEP " n " ok=" { on = 1; next }
        on && $0 == "END" { exit }
        on { print }'
}

step_ok() { printf '%s\n' "$PROBE_OUT" | grep -q "^STEP $1 ok=true"; }

crit31() {
    CRIT=31
    local other="${SESSION}-b" id
    steps_raw '[
      {"tool":"shell_exec","args":{"command":"sleep 7321","background":true}},
      {"tool":"process","args":{"action":"list"}},
      {"tool":"process","args":{"action":"list"},"session":"'"$other"'"},
      {"tool":"process","args":{"action":"poll","id":"$ID"},"session":"'"$other"'"},
      {"tool":"process","args":{"action":"kill","id":"$ID"},"session":"'"$other"'"},
      {"tool":"process","args":{"action":"list"}}
    ]'
    step_ok 0 || fail 31 "le lancement en arrière-plan a échoué ($(step_text 0 | head -c 200))"
    id=$(step_text 0 | grep -o 'p[0-9a-f]\{8\}' | head -n1)
    [ -n "$id" ] || fail 31 "pas d'identifiant de processus dans la réponse du lancement"
    step_text 1 | grep -q "$id" || fail 31 "list : le processus de la session n'apparaît pas"
    if step_text 2 | grep -q "$id"; then fail 31 "list : une AUTRE session voit le processus"; fi
    if step_ok 3; then fail 31 "poll : une AUTRE session a lu la sortie du processus"; fi
    step_text 3 | grep -q "no such process" || fail 31 "poll : refus attendu « no such process » ($(step_text 3 | head -c 120))"
    if step_ok 4; then fail 31 "kill : une AUTRE session a pu tuer le processus"; fi
    step_text 5 | grep -q "$id" || fail 31 "le processus de la session a disparu après les tentatives d'une autre session"
    ok 31 "processus d'arrière-plan : listé par sa session seule, illisible et intuable depuis une autre"
    pkill -f 'sleep 7321' 2>/dev/null || true
}

crit32() {
    CRIT=32
    steps_raw '[
      {"tool":"shell_exec","args":{"command":"(setsid sleep 7331 &) ; sleep 7332","background":true}},
      {"sleep_ms":800,"tool":"process","args":{"action":"list"}},
      {"drop":"'"$SESSION"'"}
    ]'
    step_ok 0 || fail 32 "le lancement en arrière-plan a échoué ($(step_text 0 | head -c 200))"
    step_text 1 | grep -q running || fail 32 "le processus ne tournait pas avant la fin de la session"
    sleep 1
    if leftover 'sleep 733[12]'; then
        pkill -f 'sleep 733[12]' 2>/dev/null || true
        fail 32 "des processus survivent à la suppression de la session (dont un descendant en setsid)"
    fi
    ok 32 "la fin de la session tue le processus et ses descendants, setsid compris"
}

crit33() {
    CRIT=33
    # Fin de connexion : le client de test se termine, le démon ne garde aucun processus.
    steps_raw '[
      {"tool":"shell_exec","args":{"command":"(setsid sleep 7341 &) ; sleep 7342","background":true}},
      {"sleep_ms":500,"tool":"process","args":{"action":"list"}}
    ]'
    step_ok 0 || fail 33 "le lancement en arrière-plan a échoué ($(step_text 0 | head -c 200))"
    sleep 3
    if leftover 'sleep 734[12]'; then
        pkill -f 'sleep 734[12]' 2>/dev/null || true
        fail 33 "des processus d'arrière-plan survivent à la fin de la connexion du serveur"
    fi
    ok 33 "la fin de la connexion tue tous les processus d'arrière-plan (aucun orphelin)"
}

a4s_coverage() {
    info "processus, non vérifiable à cette couche, couvert par des tests automatisés :"
    info "  registre, anneau de sortie, sessions croisées, limites, durée de vie, notifications, PTY : crates/tools/tests/process_tool.rs"
    info "  outils proxy (schémas inchangés par défaut, cartes, plancher, politique du serveur) : crates/tools/tests/proxy_processes.rs"
    info "  garde de lecture avant écriture, binaire, patch flou, multi-fichiers atomique, instantanés : crates/tools/tests/files_guard.rs"
    info "  correspondance floue, format V4A, diff (cas upstream) : tests unitaires de crates/tools/src/daemon/edit.rs"
    info "  réglages tools.process / files / checkpoints (plages, plancher de config) : crates/store/tests/config_processes.rs"
    info "  cli_run refusé tant qu'un processus d'arrière-plan tourne : crates/tools/tests/process_tool.rs"
}

p4_coverage() {
    info "réseau, non vérifiable à cette couche, couvert par des tests automatisés :"
    info "  politique (syntaxe, validation, plus strict l'emporte) : crates/core/tests/netpolicy.rs"
    info "  proxy (liste, résolution puis adresses, rebinding, redirections, HTTP clair) : crates/tools/tests/netproxy.rs"
    info "  cas upstream (url_safety, autorité ambiguë) : crates/tools/tests/netpolicy_upstream.rs"
    info "  espace de noms réel (lo seule, capacités perdues, proxy) : crates/tools/tests/netns_isolation.rs"
    info "  plafond du démon, ce que le serveur envoie : crates/tools/tests/net_policy.rs"
    info "  commandes d'installation, politique, cartes : crates/core/tests/approval_packages.rs, crates/server/tests/packages_policy.rs"
    info "  tools.network / tools.packages (validation, plancher de config) : crates/store/tests/config_network.rs"
    info "  IPAddressDeny=, RestrictAddressFamilies= : critères 2, 14 et 20 ; RestrictNamespaces=user net : critères 26 à 29"
}

# ------------------------------------------------------------------ principal

main() {
    local wanted=("$@") c
    [ ${#wanted[@]} -gt 0 ] || wanted=(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33)
    for c in "${wanted[@]}"; do
        case $c in [1-9] | [12][0-9] | 3[0-3]) ;; *) echo "usage: $0 [critère 1-33 ...]" >&2; exit 2 ;; esac
    done
    # Ordre croissant, sans doublon : les critères du démon MCP (16 à 21) peuvent arrêter
    # le serveur pour libérer la connexion du démon MCP, ils passent en dernier.
    mapfile -t wanted < <(printf '%s\n' "${wanted[@]}" | sort -n -u)
    prerequisites
    for c in "${wanted[@]}"; do
        CRIT=$c
        "crit$c"
    done
    echo "Les ${#wanted[@]} critère(s) demandés sont vérifiés."
    for c in "${wanted[@]}"; do
        if [ "$c" -ge 10 ] && [ "$c" -le 15 ]; then
            m3_coverage
            break
        fi
    done
    for c in "${wanted[@]}"; do
        if [ "$c" -ge 16 ]; then
            m4_coverage
            break
        fi
    done
    for c in "${wanted[@]}"; do
        if [ "$c" -ge 22 ] && [ "$c" -le 25 ]; then
            p3_coverage
            break
        fi
    done
    for c in "${wanted[@]}"; do
        if [ "$c" -ge 26 ] && [ "$c" -le 30 ]; then
            p4_coverage
            break
        fi
    done
    for c in "${wanted[@]}"; do
        if [ "$c" -ge 31 ]; then
            a4s_coverage
            break
        fi
    done
    if [ "$SKIPPED" = 1 ]; then
        echo "ATTENTION : des vérifications ont été SAUTÉES (lignes SAUT) : ce passage ne vaut pas acceptation."
    fi
}

main "$@"
