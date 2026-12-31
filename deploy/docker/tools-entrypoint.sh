#!/bin/sh
# Point d'entrée des conteneurs « tools », « mcp » et « engine » du pod Kubernetes (deploy/helm/neo,
# tools, mcp, engine ; docs/installation/kubernetes-tools.md) : NEO_DAEMON=tools (défaut) lance le démon d'outils, NEO_DAEMON=mcp celui
# des serveurs MCP stdio, NEO_DAEMON=engine celui des harnais externes (Claude Code, Codex... sous l'uid 10004).
#
# Il démarre en root avec CAP_SYS_ADMIN, pour UNE chose : rendre le cgroup du conteneur écrivable (le runtime le monte
# en lecture seule) et le confier au démon, comme le fait systemd avec `Delegate=yes`. Puis il abandonne tout : uid 10002,
# aucune capacité (ensemble borné vidé), no_new_privs. Le démon, et donc toutes les commandes de l'agent, tournent sans
# aucun privilège ; seul le code ci-dessous a vu le root, et il ne lit rien qui vienne de l'agent.
set -eu

ROLE="${NEO_DAEMON:-tools}"
SERVER_UID=10001  # le serveur : seul pair accepté sur la socket (--peer-uid)
case "$ROLE" in
    tools)
        RUN_UID=${NEO_TOOLS_UID:-10002} # le démon d'outils et ses commandes (deploy/docker-sandbox peut en choisir un autre)
        RUN=/run/neo
        WORK=/var/lib/neo-tools
        ;;
    mcp)
        RUN_UID=10003 # le démon MCP et les serveurs MCP : un uid DIFFÉRENT (la mémoire du démon contient leurs secrets)
        RUN=/run/neo-mcp
        WORK=/var/lib/neo-mcp
        ;;
    engine)
        RUN_UID=10004 # le démon des harnais et les harnais : un uid DIFFÉRENT de tous les autres (ils ont leur propre boucle d'outils)
        RUN=/run/neo-engine
        WORK=/var/lib/neo-engine
        ;;
    *)
        echo "neo-tools-entrypoint: NEO_DAEMON doit valoir tools, mcp ou engine (reçu : $ROLE)" >&2
        exit 1
        ;;
esac
# Le cgroup confié au démon : celui du conteneur, ou un cgroup que l'appelant a préparé (deploy/docker-sandbox).
CG=${NEO_TOOLS_CGROUP:-/sys/fs/cgroup}

if [ "$(id -u)" != 0 ]; then
    echo "neo-tools-entrypoint: doit démarrer en root (il abandonne ses droits avant le démon)" >&2
    exit 1
fi

# Le dossier de travail de l'image, /data, est celui du serveur : le démon ne peut pas le lire et refuserait de démarrer.
cd /

# Confinement des commandes : cgroup v2 délégué. Sans lui le démon sert les outils de fichiers mais refuse shell_exec
# (jamais de commande hors cgroup).
if [ -f "$CG/cgroup.controllers" ]; then
    [ -w "$CG/cgroup.procs" ] || \
    mount -o remount,rw "$CG" 2>/dev/null || echo "neo-tools-entrypoint: impossible de remonter $CG en écriture" >&2
    for f in "$CG" "$CG/cgroup.procs" "$CG/cgroup.subtree_control" "$CG/cgroup.threads"; do
        [ -e "$f" ] && chown "$RUN_UID:$SERVER_UID" "$f" 2>/dev/null || true
    done
else
    echo "neo-tools-entrypoint: pas de cgroup v2 sur ce nœud : shell_exec et execute_code seront refusés" >&2
fi

# Le /proc de ce conteneur ne montre à un processus que ceux qu'il pourrait tracer, comme `ProtectProc=ptraceable` de l'unité
# systemd : un serveur MCP n'y voit pas les autres. Sans cela (noyau < 5.8), le démon ne lui laisse que son propre dossier de
# /proc, ce qui le sépare autant mais prive de /proc/self les programmes qu'il lance.
if [ "$ROLE" = mcp ]; then
    mount -o remount,hidepid=ptraceable /proc 2>/dev/null || \
        echo "neo-tools-entrypoint: /proc reste sans hidepid" >&2
fi

# Abandonne tout : uid du démon, aucune capacité, no_new_privs.
drop() {
    setpriv --reuid "$RUN_UID" --regid "$SERVER_UID" --clear-groups \
        --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs -- "$@"
}

mkdir -p "$WORK"
chown "$RUN_UID:$SERVER_UID" "$RUN" "$WORK"
# Par le propriétaire : le root du conteneur n'a ni CAP_FOWNER ni CAP_DAC_OVERRIDE, il ne peut plus rien sur un dossier qu'il
# vient de donner (ni sur ceux d'avant un redémarrage du conteneur).
drop chmod 0770 "$RUN"
drop chmod 0700 "$WORK"
export HOME="$WORK"

if [ "$ROLE" = mcp ]; then
    # Les serveurs MCP ont le réseau (leurs API) mais pas le cluster : le garde `net-guard` (initContainer) refuse à cet uid
    # le loopback du pod et les réseaux privés. Les arguments ($@) : --allow-launchers, --max-live N.
    exec setpriv --reuid "$RUN_UID" --regid "$SERVER_UID" --clear-groups \
        --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs -- \
        /usr/local/bin/neo-toolrunner --mcp \
        --socket "$RUN/mcp.sock" --mcp-state "$WORK" --peer-uid "$SERVER_UID" --max-live 2 "$@"
fi

if [ "$ROLE" = engine ]; then
    # Un harnais n'a le réseau (l'API de son modèle) que par la garde `net-guard` (uid 10004 : ni le loopback du pod, ni le
    # cluster). Ses dossiers : seulement ceux que `--root NOM:rw:/chemin` (arguments $@) déclare, sinon un espace privé par
    # session sous $WORK. Sa CLI est installée sous $WORK/npm/bin (initContainer `engine-cli`).
    exec setpriv --reuid "$RUN_UID" --regid "$SERVER_UID" --clear-groups \
        --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs -- \
        /usr/local/bin/neo-toolrunner --engine \
        --socket "$RUN/engine.sock" --mcp-state "$WORK" --engine-path "$WORK/npm/bin" \
        --peer-uid "$SERVER_UID" --max-live 1 "$@"
fi

drop mkdir -p "$WORK/workspaces"
drop chmod 0700 "$WORK/workspaces"

# Réseau des commandes : `deny` (aucun réseau) par défaut, ou `allowlist` avec des --network-allow en arguments. JAMAIS
# `open` ici : les commandes partagent l'interface loopback du pod, donc le serveur (127.0.0.1:9119), qui prend pour
# argent comptant l'identité que lui transmet le proxy. Chaque appel tourne dans un espace de noms réseau vide, et l'appel
# est REFUSÉ si le noyau ne le permet pas.
MODE="${TOOLS_NETWORK_MODE:-deny}"
case "$MODE" in
    deny | allowlist) ;;
    *)
        echo "neo-tools-entrypoint: TOOLS_NETWORK_MODE doit valoir deny ou allowlist (reçu : $MODE)" >&2
        exit 1
        ;;
esac

# Un appelant qui passe `--network-file` (deploy/docker-sandbox) y met le mode ; le démon refuse lui-même un fichier douteux.
[ -n "${NEO_TOOLS_NETWORK_FILE:-}" ] || set -- --network-mode "$MODE" "$@"

exec setpriv --reuid "$RUN_UID" --regid "$SERVER_UID" --clear-groups \
    --bounding-set=-all --inh-caps=-all --ambient-caps=-all --no-new-privs -- \
    /usr/local/bin/neo-toolrunner \
    --socket "$RUN/tools.sock" --workspaces "$WORK/workspaces" \
    --peer-uid "$SERVER_UID" "$@"
