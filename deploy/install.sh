#!/usr/bin/env bash
# Installation complète, idempotente et relançable de neo sur un VPS
# (Debian/Ubuntu récent, systemd, cgroup v2, noyau >= 5.14, x86_64 ou aarch64).
#
# Usage (root) :
#   sudo ./install.sh [install]          première installation complète
#   sudo ./install.sh update             remplace les binaires, relance les services
#   sudo ./install.sh check              diagnostic seul, ne change rien
#   sudo ./install.sh uninstall [--purge]
#   sudo ./install.sh tools              le démon d'outils SEUL, pour la CLI d'un poste Linux (get.sh --cli) : ni serveur,
#                                        ni démon MCP ; relancé, il se met à jour
#   sudo ./install.sh revert-migration   annule la reprise d'une installation Hermes-rust (≤ 0.61)
#
# Une installation d'avant le changement de nom (services hermes-*, /var/lib/hermes-rust) est reprise par
# `install` comme par `update` : comptes, dossiers, disque des outils, unités et réglages deviennent neo
# (deploy/migrate-from-hermes.sh, docs/migration.md).
#
# Options :
#   --for-user COMPTE         avec tools : le compte dont la CLI se sert du démon (défaut : celui qui lance sudo)
#   --dry-run                 affiche ce qui serait fait, ne change rien
#   --web-dir DIR             interface web (export de web/ : dossier avec index.html) ; sinon web/ de
#                             l'archive, ou ../web/out d'une copie du dépôt compilée avec npm
#   --bin-dir DIR             dossier de neo-server, neo-toolrunner,
#                             neo-toolprobe et neo (la CLI ; facultative pour
#                             une archive antérieure) (défaut : bin/ à côté du script)
#   --tools-disk-size 2G      taille de l'image bornée des outils
#   --tools-disk-path PATH    chemin de l'image (défaut /var/lib/neo-tools.img)
#   --tailscale-login NOM     ajoute NOM à auth.allowed_logins
#   --allow-resolvers         ouvre aux outils (un /32 chacun) les résolveurs DNS de
#                             /etc/resolv.conf qui tombent dans une plage refusée
#                             par l'unité (MagicDNS 100.100.100.100, résolveur privé
#                             du fournisseur) ; jamais la loopback ; un autre nœud du
#                             tailnet ou 169.254.0.0/16 seulement par confirmation interactive. Ancien nom :
#                             --allow-magicdns-resolver (voir docs/administration/isolated-tools.md § 3).
#                             Le même drop-in est reporté à l'unité MCP
#                             (neo-mcp.service.d/resolver.conf)
#   --mcp-allow-launchers     permet au démon MCP les lanceurs de paquets (npx, uvx,
#                             pipx, bunx, pnpm, pnpx : ils téléchargent du code à
#                             chaque démarrage) : drop-in
#                             neo-mcp.service.d/launchers.conf (--allow-launchers) ;
#                             il faut AUSSI mcp.allow_launchers: true dans config.yaml
#   --engine                  active le démon des harnais externes (Claude Code, Codex...) sous
#                             l'uid dédié neo-engine : active neo-engine.socket. Les unités
#                             sont toujours installées, inertes sans cette option. Il faut AUSSI
#                             engines.sandbox: true dans config.yaml (non modifié par ce script) et
#                             installer les CLI pour cet uid (docs/fr/contributing/security/threat-model-engine.md).
#   --tools-root NOM:MODE:CHEMIN  (répétable) expose un dossier de l'hôte aux
#                             outils, sous le nom NOM (@NOM/...), en MODE ro ou rw :
#                             écrit /etc/neo/tools-roots (propriétaire root) et le
#                             drop-in neo-tools.service.d/roots.conf (ReadOnlyPaths=,
#                             ReadWritePaths=, BindReadOnlyPaths=), puis AFFICHE le fragment
#                             `tools.roots` à ajouter à la main dans config.yaml (le script ne
#                             l'écrit jamais : seul un humain ouvre un dossier). Aucune racine
#                             par défaut. Voir docs/administration/host-folders.md
#   --clear-tools-roots       retire le fichier de racines et le drop-in (plus aucune racine)
#   --tools-network MODE      plafond réseau du démon pour shell_exec et execute_code :
#                             open (défaut, comportement historique), allowlist ou deny.
#                             Écrit /etc/neo/tools-network (propriétaire root) ; pour
#                             deny et allowlist écrit aussi le drop-in
#                             neo-tools.service.d/network.conf (RestrictNamespaces=user net :
#                             l'isolation par espace de noms réseau en a besoin). Puis AFFICHE le
#                             fragment `tools.network` de config.yaml (à ajouter à la main).
#                             Recommandé : allowlist ou deny (docs/fr/contributing/security/threat-model-network-packages.md)
#   --tools-network-allow HOTE[:PORT] | @pypi | @npm | @crates | @registries
#                             (répétable ; avec --tools-network allowlist) hôtes joignables
#   --tools-network-internal "NOM:PORT CIDR"
#                             (répétable ; avec allowlist) service du réseau privé, par exemple
#                             "git.corp.internal:443 10.20.0.5/32"
#   --tools-proxy URL         proxy de sortie de l'entreprise pour les outils (http://hôte:port)
#   --tools-proxy-auth-env NOM
#                             nom de la variable du démon qui contient utilisateur:motdepasse
#   --tools-no-proxy HOTE     (répétable) hôte joint sans le proxy (nom, ou *.domaine)
#   --clear-tools-network     retire le plafond et le drop-in (retour à open)
#   --tools-namespaces allow|deny  le démon d'outils peut-il isoler une commande du réseau ? allow
#                             (défaut) écrit neo-tools.service.d/isolation.conf
#                             (RestrictNamespaces=user net) : le mode Code et le panneau Git en ont
#                             besoin. deny le refuse, et ce choix est gardé aux mises à jour. Coût :
#                             docs/fr/contributing/security/threat-model-network-packages.md
#   --per-profile-tools       (docs/fr/contributing/notes/workspaces.md) D'OFFICE : un démon d'outils PAR
#                             agent, chacun sous son utilisateur Linux (neo-p-NOM, dossier
#                             /var/lib/neo-tools/profiles/NOM), créé à sa première utilisation d'un outil
#                             par neo-provisioner (--auto-provision, d'office aussi). Une installation à
#                             démon unique est reprise une fois (deploy/neo-agent-accounts.sh)
#   --provision-profile NOM   (répétable ; implique --per-profile-tools) crée l'utilisateur
#                             neo-p-NOM, son dossier et active sa socket. NOM : a-z 0-9 _ -,
#                             20 caractères au plus, pas `default` (qui garde le démon unique)
#   --agent-homes UTILISATEUR  donne à chaque agent un dossier sous /home (/home/neo, /home/neo-p-NOM),
#                             lisible (lecture seule) par UTILISATEUR ; demande bindfs
#   --no-agent-homes          revient à /var/lib/neo-tools seul (aucun fichier supprimé)
#   --share-folder UTILISATEUR  ~/neo-share : ce qu'UTILISATEUR y met, il le prête à un agent depuis
#                             l'interface web ou avec `neo-share grant`, sans sudo
#   --no-share-folder         le retire (aucun fichier supprimé)
#   --single-tools-daemon     garde un seul démon d'outils pour tous les agents (sinon : un compte et un
#                             démon par agent, d'office) ; sans effet sur une installation déjà séparée
#   --auto-provision          (implique --per-profile-tools ; D'OFFICE) active le service de PROVISIONNEMENT
#                             (neo-provisioner.socket, root) : un agent sans démon d'outils est
#                             provisionné à son premier appel d'outil, et son démon est arrêté à sa
#                             suppression (ni utilisateur ni fichier supprimé). Garde-fous et risque
#                             résiduel : docs/fr/contributing/security/threat-model-provisioner.md
#   --ui-update               le bouton « Installer » de l'interface web marche : active neo-update.socket, qui
#                             laisse le serveur (sans droits root) DÉCLENCHER `neo update`, sans rien
#                             choisir (ni version, ni dépôt, ni option). Gardé aux mises à jour. Sans cette
#                             option, l'interface renvoie à `neo update`
#   --no-ui-update            la désactive
#   --cli-repo OWNER/REPO     dépôt GitHub visé par `cli_run` (GH_REPO) : défaut NikkoAKstd/neo
#   --no-cli-credentials      install et update injectent tools.credentials (commandes `gh` et `git`
#                             de cli_run : lecture de main, push de branche, PR ; jamais de merge ni de
#                             push sur main ; deploy/cli-credentials.yaml) dans config.yaml SEULEMENT
#                             si la clé est absente ; une déclaration existante n'est jamais modifiée.
#                             Le jeton GITHUB_TOKEN reste à mettre dans .env (jamais écrit ici).
#                             Cette option désactive l'injection
#   --purge                   avec uninstall : supprime aussi l'état, l'image
#                             et les utilisateurs (confirmation explicite)
#   --yes                     non interactif (jamais pour --purge ni les résolveurs :
#                             voir NEO_CONFIRM_PURGE et --allow-resolvers)
#
# Variables d'environnement lues une fois (clés jamais affichées ni passées
# en argument) : NEO_LLM_KEY, NEO_TAVILY_KEY (les anciens noms HERMES_* sont encore acceptés).
# NEO_INSTALL_SKIP_PREFLIGHT=1 : n'est accepté qu'avec --dry-run, pour
# afficher tout le plan sur une machine qui n'est pas la cible.
#
# Le script se range à côté de bin/, deploy/ et scripts/ (archive produite par
# scripts/package-release.sh), ou dans deploy/ d'une copie du dépôt.
set -euo pipefail

export PATH="$PATH:/usr/local/sbin:/usr/sbin:/sbin"

# Clés données par l'environnement : lues UNE fois dans des variables non
# exportées puis retirées de l'environnement, pour qu'aucun processus lancé par
# la suite (surtout ceux de neo) ne les hérite.
_VAL_NEO_LLM_KEY=${NEO_LLM_KEY:-${HERMES_LLM_KEY:-}}
_VAL_NEO_TAVILY_KEY=${NEO_TAVILY_KEY:-${HERMES_TAVILY_KEY:-}}
unset NEO_LLM_KEY NEO_TAVILY_KEY HERMES_LLM_KEY HERMES_TAVILY_KEY

# Liens suivis (`readlink -f`) : lancé par un lien, le kit (deploy/, scripts/, bin/) est cherché à côté du
# VRAI script, pas à côté du lien.
SELF=$(readlink -f -- "${BASH_SOURCE[0]}" 2>/dev/null || true)
[ -n "$SELF" ] || SELF=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")
SELF_DIR=$(dirname "$SELF")

# ---------------------------------------------------------------- constantes
STATE_DIR=/var/lib/neo
FSTAB=/etc/fstab # variable du script, pas de l'environnement (surchargée seulement par les tests)
TOOLS_MNT=/var/lib/neo-tools
INST_BIN=/usr/local/bin
UNIT_DIR=/etc/systemd/system
SYSUSERS_DIR=/etc/sysusers.d
SOCK=/run/neo/tools.sock
MCP_SOCK=/run/neo/mcp.sock
MCP_DIR=/var/lib/neo-mcp
ENGINE_DIR=/var/lib/neo-engine
SERVER_PORT=9119
BINARIES="neo-server neo-toolrunner neo-toolprobe"
# La CLI `neo` : le binaire de l'archive (neo) est installé sous un autre nom (neo-cli) et
# /usr/local/bin/neo est un ENVELOPPEUR (deploy/neo-cli-wrapper.sh) qui l'exécute sous l'utilisateur du
# service sur son dossier de données. Facultative : une archive sans CLI s'installe comme avant.
CLI_SRC=neo
CLI_REAL=neo-cli
CLI_WRAPPER=neo
CLI_WRAPPER_MARK='# neo-cli-wrapper'

# L'interface web (export statique de web/, servie par neo-server lui-même ; l'unité y pointe par
# NEO_WEB_DIR). Lue à chaque requête : un changement n'exige aucun redémarrage.
WEB_DST=/usr/local/share/neo/web
# rtk (raccourcit la sortie des commandes de l'agent) : neo-toolrunner le cherche ici, hors du PATH de la machine.
RTK_DST=/usr/local/libexec/neo/rtk
UNITS="neo-tools.socket neo-tools.service neo-mcp.socket neo-mcp.service neo-engine.socket neo-engine.service neo.service"
# Unités MODÈLES d'un démon d'outils par profil (jamais activées telles quelles) et la commande
# qui provisionne un profil (utilisateur Linux, dossier, socket).
TEMPLATE_UNITS="neo-tools@.service neo-tools@.socket"
# Service de provisionnement automatique (root, minuscule) : binaire facultatif (archive antérieure), unités
# toujours installées mais inertes sans --auto-provision.
PROVISIONER_BIN=neo-provisioner
PROVISIONER_UNITS="neo-provisioner.socket neo-provisioner@.service"
PROVISIONER_SOCKET_UNIT=neo-provisioner.socket
PROVISIONER_SOCK=/run/neo-provisioner/provision.sock
# Bouton « Installer » de l'interface web : unités toujours installées, inertes sans --ui-update.
UPDATE_UNITS="neo-update.socket neo-update@.service"
UPDATE_SOCKET_UNIT=neo-update.socket
UPDATE_DST=/usr/local/libexec/neo/neo-update
PROVISION_SRC=neo-provision-profile.sh
PROVISION_DST=neo-provision-profile
PROVISION_MARK='# neo-provision-profile'
# Dossiers des agents sous /home (--agent-homes) : commande installée toujours, inerte sans l'option.
HOMES_SRC=neo-agent-homes.sh
HOMES_DST=neo-agent-homes
HOMES_MARK='# neo-agent-homes'
HOMES_MARKER=/etc/neo/agent-homes
# Le dossier de partage d'une personne (--share-folder).
SHARE_SRC=neo-share-setup.sh
SHARE_DST=neo-share-setup
SHARE_BIN=neo-share
SHARE_MARK='# neo-share-setup'
SHARE_MARKER=/etc/neo/share-folder
# Un compte par agent (d'office) : la reprise d'une installation à démon unique.
ACCOUNTS_SRC=neo-agent-accounts.sh
SINGLE_MARKER=/etc/neo/single-tools-daemon
PROFILES_DIR=$TOOLS_MNT/profiles
PROFILE_SOCK_TEMPLATE='/run/neo-tools/{profile}.sock'
PROFILE_USER_PREFIX=neo-p-
TEMPLATE_DROPIN_DIR=$UNIT_DIR/neo-tools@.service.d
# Poste Linux (commande `tools`) : le socket du démon est au compte d'une personne, pas à celui du serveur.
PERSON_DROPIN_DIR=$UNIT_DIR/neo-tools.socket.d
PERSON_DROPIN=$PERSON_DROPIN_DIR/person.conf
MAGICDNS_DROPIN_DIR=$UNIT_DIR/neo-tools.service.d
MAGICDNS_DROPIN=$MAGICDNS_DROPIN_DIR/magicdns.conf # ancien nom, remplacé par resolver.conf
RESOLVER_DROPIN=$MAGICDNS_DROPIN_DIR/resolver.conf
ROOTS_DROPIN=$MAGICDNS_DROPIN_DIR/roots.conf
NETWORK_DROPIN=$MAGICDNS_DROPIN_DIR/network.conf
NAMESPACES_DROPIN=$MAGICDNS_DROPIN_DIR/isolation.conf # neo isole ses propres commandes (mode Code, panneau Git)
STATE_MODE_DROPIN=$MAGICDNS_DROPIN_DIR/state-mode.conf # StateDirectoryMode=0711 avec des démons par profil
# Drop-ins de l'unité MCP (résolveurs reportés de l'unité des outils,
# lanceurs permis par --mcp-allow-launchers).
MCP_DROPIN_DIR=$UNIT_DIR/neo-mcp.service.d
MCP_RESOLVER_DROPIN=$MCP_DROPIN_DIR/resolver.conf
MCP_LAUNCHERS_DROPIN=$MCP_DROPIN_DIR/launchers.conf

# ------------------------------------------------------------------- options
CMD=install
DRY=0
YES=0
PURGE=0
FOR_USER=""
BIN_DIR=""
DISK_SIZE=2G
DISK_PATH=/var/lib/neo-tools.img
TS_LOGIN=""
CLI_CRED=1
CLI_REPO=NikkoAKstd/neo
ALLOW_MAGICDNS=0
MCP_LAUNCHERS=0
ENGINE=0
# Racines de l'hôte des outils (NOM:MODE:CHEMIN), fichier du démon et drop-in.
TOOLS_ROOTS=()
AGENT_HOMES=""
AGENT_HOMES_OFF=0
SINGLE_DAEMON=0
SHARE_USER=""
SHARE_OFF=0
CLEAR_ROOTS=0
ROOTS_DIR=/etc/neo
ROOTS_FILE=$ROOTS_DIR/tools-roots
# Plafond réseau du démon (fichier du démon et drop-in qui autorise les espaces de noms).
TOOLS_NETWORK=""
PROC_SYS=/proc/sys
TOOLS_NAMESPACES="" # allow, deny ; vide : garder le choix en place, allow s'il n'y en a pas
TOOLS_NETWORK_ALLOW=()
TOOLS_NETWORK_INTERNAL=()
TOOLS_PROXY=""
TOOLS_PROXY_AUTH_ENV=""
TOOLS_NO_PROXY=()
CLEAR_NETWORK=0
NETWORK_FILE=$ROOTS_DIR/tools-network
# Démons d'outils par profil.
PER_PROFILE=0
AUTO_PROVISION=0
UI_UPDATE="" # 1, 0 ; vide : garder l'état en place
PROVISION_PROFILES=()
# Contenu du drop-in de résolveurs des outils que step_resolvers a écrit ou
# planifié (--dry-run) ; vide sinon. Reporté à l'unité MCP.
RESOLVER_WANT=""

FAILS=0
WARNS=0
CHANGED_CONFIG=0
STEP=0

# --------------------------------------------------------------- affichage
step() {
    STEP=$((STEP + 1))
    printf '\n== %d. %s ==\n' "$STEP" "$*"
}
ok() { printf '[ok]        %s\n' "$*"; }
# ok après une action : muet en --dry-run (la ligne [plan] suffit).
okr() { [ "$DRY" = 1 ] || ok "$@"; }
skip() { printf '[saut]      %s\n' "$*"; }
info() { printf '            %s\n' "$*"; }
plan() { printf '[plan]      %s\n' "$*"; }
warn() {
    WARNS=$((WARNS + 1))
    printf '[attention] %s\n' "$*"
}
bad() {
    FAILS=$((FAILS + 1))
    printf '[ÉCHEC]     %s\n' "$*"
}
die() {
    printf '[ÉCHEC]     %s\n' "$*" >&2
    exit 1
}

have() { command -v "$1" >/dev/null 2>&1; }

# Exécute la commande, ou l'affiche avec --dry-run.
run() {
    if [ "$DRY" = 1 ]; then
        printf '[plan]      +'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}

usage() {
    sed -n '2,/^set -euo/p' "$SELF" | sed '$d' | sed 's/^# \{0,1\}//'
}

# ------------------------------------------------------------ interaction
interactive() { [ "$YES" != 1 ] && [ -t 0 ]; }

# Confirmation ordinaire : --yes vaut oui ; sans terminal ni --yes, on refuse.
ask() {
    [ "$YES" = 1 ] && return 0
    if [ ! -t 0 ]; then
        die "confirmation nécessaire mais pas de terminal : relancer avec --yes"
    fi
    local a
    read -r -p "$1 [o/N] " a || a=""
    case $a in o | O | oui | OUI | y | Y | yes) return 0 ;; *) return 1 ;; esac
}

# Confirmation que --yes ne donne PAS : seulement au terminal.
ask_strict() {
    [ -t 0 ] || return 1
    [ "$YES" = 1 ] && return 1
    local a
    read -r -p "$1 [o/N] " a || a=""
    case $a in o | O | oui | OUI | y | Y | yes) return 0 ;; *) return 1 ;; esac
}

# ------------------------------------------------- sûreté des chemins de neo
# /var/lib/neo appartient à l'utilisateur neo, qui peut y poser des
# liens symboliques : root ne doit JAMAIS y écrire, chown ou chmod. Toutes les
# écritures dans ce dossier se font EN TANT QUE neo (as_neo), qui ne peut
# alors rien atteindre de plus que ce qu'il possède déjà ; root se contente de
# refuser (avec un message) les cibles suspectes et de lire les métadonnées
# (stat ne suit pas les liens).
#
# Chaque processus lancé comme neo démarre dans une NOUVELLE SESSION, sans
# terminal de contrôle (setsid -w : attend et propage le code de sortie ; util-linux
# >= 2.24, donc Debian 11 et Ubuntu 20.04). Sans cela, `runuser -u` garde le
# terminal de root : un serveur neo compromis pourrait suivre ce processus
# (ptrace, yama.ptrace_scope=0) et injecter des frappes dans le terminal de
# l'administrateur par TIOCSTI (noyaux < 6.2 ou legacy_tiocsti=1), soit une
# élévation neo -> root. scripts/test-install-dry-run.sh vérifie qu'aucune
# exécution comme neo ne se fait hors de ce tableau.
NEO_EXEC=(setsid -w runuser -u neo --)
as_neo() {
    if [ -t 0 ]; then
        (cd / && "${NEO_EXEC[@]}" "$@" </dev/null)
    else
        (cd / && "${NEO_EXEC[@]}" "$@")
    fi
}

# Comme NEO_EXEC, pour le compte d'une personne (commande `tools`) : la même nouvelle session, sans terminal.
PERSON_EXEC=(setsid -w runuser)
as_person() { (cd / && timeout 40 "${PERSON_EXEC[@]}" -u "$FOR_USER" -- "$@" </dev/null); }

refuse_unsafe_file() { # CHEMIN : die si lien symbolique ou pas un fichier ordinaire
    if [ -L "$1" ]; then
        die "$1 est un lien symbolique : refusé (dans un dossier de l'utilisateur neo, il pourrait rediriger une écriture de root). L'examiner puis le supprimer vous-même."
    fi
    if [ -e "$1" ] && [ ! -f "$1" ]; then
        die "$1 n'est pas un fichier ordinaire : refusé"
    fi
}

refuse_unsafe_dir() { # CHEMIN : die si lien symbolique ou pas un dossier
    if [ -L "$1" ]; then
        die "$1 est un lien symbolique : refusé (état neo migré ? voir docs/installation/vps-linux.md, « En cas de problème »). L'examiner puis le corriger vous-même."
    fi
    if [ -e "$1" ] && [ ! -d "$1" ]; then
        die "$1 n'est pas un dossier : refusé"
    fi
}

neo_cat() { # FICHIER : contenu lu par neo (jamais par root)
    as_neo cat -- "$1" 2>/dev/null
}

# ---------------------------------------------------------------- arguments
parse_args() {
    local seen_cmd=0
    while [ $# -gt 0 ]; do
        case $1 in
            install | update | check | uninstall | revert-migration | tools)
                [ "$seen_cmd" = 0 ] || die "une seule commande à la fois ($CMD, $1)"
                CMD=$1
                seen_cmd=1
                ;;
            --dry-run) DRY=1 ;;
            --yes | -y) YES=1 ;;
            --purge) PURGE=1 ;;
            --allow-resolvers | --allow-magicdns-resolver) ALLOW_MAGICDNS=1 ;;
            --mcp-allow-launchers) MCP_LAUNCHERS=1 ;;
            --engine) ENGINE=1 ;;
            --no-cli-credentials) CLI_CRED=0 ;;
            --clear-tools-roots) CLEAR_ROOTS=1 ;;
            --clear-tools-network) CLEAR_NETWORK=1 ;;
            --per-profile-tools) PER_PROFILE=1 ;;
            --no-agent-homes) AGENT_HOMES_OFF=1 ;;
            --single-tools-daemon) SINGLE_DAEMON=1 ;;
            --for-user)
                [ "$#" -ge 2 ] || die "--for-user demande un compte"
                FOR_USER=$2
                shift
                ;;
            --share-folder)
                [ "$#" -ge 2 ] || die "--share-folder demande un compte"
                SHARE_USER=$2
                shift
                ;;
            --no-share-folder) SHARE_OFF=1 ;;
            --ui-update) UI_UPDATE=1 ;;
            --no-ui-update) UI_UPDATE=0 ;;
            --auto-provision)
                AUTO_PROVISION=1
                PER_PROFILE=1
                ;;
            --provision-profile | --provision-profile=*)
                if [ "$1" = --provision-profile ]; then
                    [ $# -ge 2 ] || die "--provision-profile demande un nom de profil"
                    valid_profile_name "$2" || die "--provision-profile invalide : $2 (a-z 0-9 _ -, 20 caractères au plus, pas default)"
                    PROVISION_PROFILES+=("$2")
                    shift
                else
                    valid_profile_name "${1#*=}" || die "--provision-profile invalide : ${1#*=}"
                    PROVISION_PROFILES+=("${1#*=}")
                fi
                PER_PROFILE=1
                ;;
            --bin-dir | --web-dir | --tools-disk-size | --tools-disk-path | --tailscale-login | --cli-repo | --tools-root | --tools-network | --tools-network-allow | --tools-network-internal | --tools-proxy | --tools-proxy-auth-env | --tools-no-proxy | --tools-namespaces | --agent-homes)
                [ $# -ge 2 ] || die "$1 demande une valeur"
                case $1 in
                    --tools-network)
                        case $2 in
                            open | allowlist | deny) TOOLS_NETWORK=$2 ;;
                            *) die "--tools-network invalide : $2 (open, allowlist ou deny)" ;;
                        esac
                        ;;
                    --tools-namespaces)
                        case $2 in
                            allow | deny) TOOLS_NAMESPACES=$2 ;;
                            *) die "--tools-namespaces invalide : $2 (allow ou deny)" ;;
                        esac
                        ;;
                    --tools-network-allow)
                        valid_network_entry "$2" || die "--tools-network-allow invalide : $2 (nom DNS exact, hote[:port], ou @pypi @npm @crates @registries ; ni joker, ni adresse IP, ni nom interne)"
                        TOOLS_NETWORK_ALLOW+=("$2")
                        ;;
                    --tools-proxy)
                        [[ $2 =~ ^http://[A-Za-z0-9.-]+(:[0-9]{1,5})?/?$ ]] || die "--tools-proxy invalide : $2 (http://hôte:port, sans identifiants)"
                        TOOLS_PROXY=$2
                        ;;
                    --tools-proxy-auth-env)
                        [[ $2 =~ ^[A-Za-z_][A-Za-z0-9_]*$ ]] || die "--tools-proxy-auth-env invalide : $2 (un NOM de variable)"
                        TOOLS_PROXY_AUTH_ENV=$2
                        ;;
                    --tools-no-proxy)
                        [[ $2 =~ ^(\*\.)?[A-Za-z0-9.-]+$ ]] || die "--tools-no-proxy invalide : $2"
                        TOOLS_NO_PROXY+=("$2")
                        ;;
                    --tools-network-internal)
                        valid_internal_entry "$2" || die "--tools-network-internal invalide : $2 (\"nom:port CIDR\" dans un réseau privé, /16 ou plus étroit)"
                        TOOLS_NETWORK_INTERNAL+=("$2")
                        ;;
                    --tools-root)
                        valid_root_spec "$2" || die "--tools-root invalide : $2 (forme nom:ro|rw:/chemin/absolu normalisé, nom [a-z][a-z0-9_-]{0,31} différent de workspace, ni /, ni chemin système ou d'état, ni /home, /var, /mnt, /media eux-mêmes)"
                        TOOLS_ROOTS+=("$2")
                        ;;
                    --bin-dir) BIN_DIR=$2 ;;
                    --agent-homes)
                        [[ $2 =~ ^[a-z_][a-z0-9_-]{0,31}$ && $2 != neo && $2 != neo-* && $2 != root ]] ||
                            die "--agent-homes invalide : $2 (le compte d'une personne, pas root ni un compte de neo)"
                        AGENT_HOMES=$2
                        ;;
                    --web-dir) WEB_SRC=$2 ;;
                    --tools-disk-size) DISK_SIZE=$2 ;;
                    --tools-disk-path) DISK_PATH=$2 ;;
                    --tailscale-login) TS_LOGIN=$2 ;;
                    --cli-repo)
                        case $2 in
                            */*[!A-Za-z0-9_./-]* | *[!A-Za-z0-9_./-]*/* | /* | */ | */*/* | '') die "--cli-repo invalide : $2 (forme OWNER/REPO)" ;;
                        esac
                        CLI_REPO=$2
                        ;;
                esac
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) die "argument inconnu : $1 (voir --help)" ;;
        esac
        shift
    done
    if [ "${NEO_INSTALL_SKIP_PREFLIGHT:-0}" = 1 ] && [ "$DRY" != 1 ]; then
        die "NEO_INSTALL_SKIP_PREFLIGHT=1 n'est accepté qu'avec --dry-run"
    fi
    [[ $DISK_SIZE =~ ^[1-9][0-9]*[MGT]$ ]] || die "--tools-disk-size invalide : $DISK_SIZE (forme 512M, 2G, 1T)"
    case $DISK_PATH in
        /*) ;;
        *) die "--tools-disk-path doit être un chemin absolu" ;;
    esac
    case $DISK_PATH in
        *[[:space:]]*) die "--tools-disk-path ne doit pas contenir d'espace" ;;
        */../* | */.. | */./* | *//*) die "--tools-disk-path : chemin non normalisé (., .., //)" ;;
        /dev/* | /proc/* | /sys/* | /run/* | /var/lib/neo/* | /var/lib/neo-tools/*)
            die "--tools-disk-path : l'image doit être un fichier ordinaire hors de /dev, /proc, /sys, /run et des dossiers de neo" ;;
    esac
    if [ -n "$TS_LOGIN" ]; then
        case $TS_LOGIN in
            *[[:space:]\'\"\#\\]*) die "--tailscale-login invalide (caractères interdits)" ;;
        esac
    fi
    if [ "$PURGE" = 1 ] && [ "$CMD" != uninstall ]; then
        die "--purge ne va qu'avec uninstall"
    fi
    if [ "$CLEAR_ROOTS" = 1 ] && [ "${#TOOLS_ROOTS[@]}" -gt 0 ]; then
        die "--clear-tools-roots et --tools-root s'excluent"
    fi
    check_root_list
    check_network_options
    if [ -n "$AGENT_HOMES" ] && [ "$AGENT_HOMES_OFF" = 1 ]; then
        die "--agent-homes et --no-agent-homes s'excluent"
    fi
    case $SHARE_USER in
        root | neo | neo-*) die "--share-folder : donnez le compte d'une personne" ;;
    esac
    if [ -n "$SHARE_USER" ]; then
        [ "$SHARE_OFF" = 0 ] || die "--share-folder et --no-share-folder s'excluent"
        [ "$SINGLE_DAEMON" = 0 ] || die "--share-folder demande un compte par agent : sans --single-tools-daemon"
    fi
    [ -z "$FOR_USER" ] || [ "$CMD" = tools ] || die "--for-user ne va qu'avec tools"
    # Un poste n'a que le démon d'outils : le mettre à jour n'y installe pas le serveur.
    if [ "$CMD" = update ] && workstation; then CMD=tools; fi
    # Un compte et un démon d'outils par agent, sauf refus (ici ou lors d'une installation précédente).
    if [ "$SINGLE_DAEMON" = 1 ]; then
        [ "$PER_PROFILE" = 0 ] || die "--single-tools-daemon exclut --per-profile-tools, --provision-profile et --auto-provision"
    elif [ "$CMD" = install ] || [ "$CMD" = update ]; then
        if [ ! -f "$SINGLE_MARKER" ] || [ "$PER_PROFILE" = 1 ]; then
            PER_PROFILE=1
            AUTO_PROVISION=1
        fi
    fi
}

# Cette machine a-t-elle le démon d'outils d'un poste, sans le serveur ?
workstation() { [ -f "$PERSON_DROPIN" ] && [ ! -f "$UNIT_DIR/neo.service" ]; }

person_of_dropin() { [ ! -f "$PERSON_DROPIN" ] || sed -n 's/^SocketUser=//p' "$PERSON_DROPIN"; }

valid_profile_name() { # NOM : mêmes règles que deploy/neo-provision-profile.sh
    [[ $1 =~ ^[a-z0-9][a-z0-9_-]{0,19}$ ]] && [ "$1" != default ]
}

# ------------------------------------------- racines de l'hôte des outils
# Mêmes règles que neo_core::roots (crates/core/src/roots.rs) : le démon et le serveur les
# refont de toute façon ; ce contrôle évite d'écrire un fichier que le démon refuserait.
valid_root_spec() { # NOM:MODE:CHEMIN
    local spec=$1 name path comps
    [[ $spec =~ ^([a-z][a-z0-9_-]{0,31}):(ro|rw):(/.+)$ ]] || return 1
    name=${BASH_REMATCH[1]}
    path=${BASH_REMATCH[3]}
    [ "$name" != workspace ] || return 1
    [ "${#path}" -le 512 ] || return 1
    [[ $path != *[[:cntrl:]]* ]] || return 1
    case $path in
        */ | *//* | */./* | */. | */../* | */..) return 1 ;;
        /etc | /etc/* | /proc | /proc/* | /sys | /sys/* | /dev | /dev/* | /boot | /boot/*) return 1 ;;
        /bin | /bin/* | /sbin | /sbin/* | /usr | /usr/* | /lib | /lib/* | /lib64 | /lib64/*) return 1 ;;
        /root | /root/* | /run | /run/* | /home | /var | /var/lib | /mnt | /media) return 1 ;;
        /var/lib/neo | /var/lib/neo/* | /var/lib/neo-tools | /var/lib/neo-tools/*) return 1 ;;
        /var/lib/neo-mcp | /var/lib/neo-mcp/*) return 1 ;;
    esac
    comps=${path//[^\/]/}
    [ "${#comps}" -le 32 ] || return 1
    return 0
}

# Noms et chemins uniques, aucune imbrication (dossier contenu dans un autre).
check_root_list() {
    local i j a b na pa nb pb
    for ((i = 0; i < ${#TOOLS_ROOTS[@]}; i++)); do
        a=${TOOLS_ROOTS[$i]}
        na=${a%%:*}
        pa=${a#*:*:}
        for ((j = 0; j < i; j++)); do
            b=${TOOLS_ROOTS[$j]}
            nb=${b%%:*}
            pb=${b#*:*:}
            [ "$na" != "$nb" ] || die "--tools-root : nom en double ($na)"
            [ "$pa" != "$pb" ] || die "--tools-root : $na et $nb ont le même chemin"
            case $pa/ in "$pb"/*) die "--tools-root : $na est dans $nb (imbrication refusée)" ;; esac
            case $pb/ in "$pa"/*) die "--tools-root : $nb est dans $na (imbrication refusée)" ;; esac
        done
    done
}

roots_file_content() {
    local s
    printf '# Racines de l'\''hôte des outils, lues par neo-toolrunner --roots-file.\n'
    printf '# Une par ligne : nom:ro|rw:/chemin/absolu. Propriétaire root, 0644 : le démon refuse\n'
    printf '# ce fichier s'\''il est inscriptible par un autre. Écrit par deploy/install.sh --tools-root.\n'
    for s in "${TOOLS_ROOTS[@]}"; do
        printf '%s\n' "$s"
    done
}

# Drop-in : rend les dossiers visibles au démon et fixe leur mode au niveau du système de fichiers.
roots_dropin_content() {
    local s name mode path home=0 body=""
    for s in "${TOOLS_ROOTS[@]}"; do
        name=${s%%:*}
        mode=${s#*:}
        mode=${mode%%:*}
        path=${s#*:*:}
        case $path in
            /home/*)
                home=1
                if [ "$mode" = ro ]; then body+="BindReadOnlyPaths=$path"$'\n'; else body+="BindPaths=$path"$'\n'; fi
                ;;
            *)
                if [ "$mode" = ro ]; then body+="ReadOnlyPaths=-$path"$'\n'; else body+="ReadWritePaths=-$path"$'\n'; fi
                ;;
        esac
    done
    printf '# Écrit par deploy/install.sh --tools-root : dossiers de l'\''hôte des outils.\n'
    printf '# Exemple commenté et explications : deploy/neo-tools.service.d/roots.conf.example\n'
    printf '[Service]\n'
    [ "$home" = 0 ] || printf 'ProtectHome=tmpfs\n'
    printf '%s' "$body"
}

# Le fragment que l'humain ajoute à config.yaml (le script ne l'écrit jamais).
roots_yaml_fragment() {
    local s name mode path
    printf 'tools:\n  roots:\n'
    for s in "${TOOLS_ROOTS[@]}"; do
        name=${s%%:*}
        mode=${s#*:}
        mode=${mode%%:*}
        path=${s#*:*:}
        printf '    - {name: %s, path: "%s", mode: %s}\n' "$name" "$path" "$mode"
    done
}

step_tools_roots() {
    if [ "$CLEAR_ROOTS" = 1 ]; then
        if [ -e "$ROOTS_FILE" ] || [ -e "$ROOTS_DROPIN" ]; then
            run rm -f -- "$ROOTS_FILE" "$ROOTS_DROPIN"
            UNITS_CHANGED=1
            okr "racines des outils retirées ($ROOTS_FILE, $ROOTS_DROPIN) ; retirer aussi tools.roots de config.yaml"
        else
            skip "aucune racine installée"
        fi
        return 0
    fi
    if [ "${#TOOLS_ROOTS[@]}" -eq 0 ]; then
        if [ -f "$ROOTS_FILE" ]; then
            skip "racines des outils déjà en place ($ROOTS_FILE), conservées ; --clear-tools-roots pour les retirer"
        else
            skip "aucune racine de l'hôte pour les outils (défaut) ; --tools-root nom:ro|rw:/chemin pour en déclarer"
        fi
        return 0
    fi
    local want_file want_dropin
    want_file=$(roots_file_content)
    want_dropin=$(roots_dropin_content)
    if [ -f "$ROOTS_FILE" ] && [ "$(cat "$ROOTS_FILE")" = "$want_file" ] \
        && [ -f "$ROOTS_DROPIN" ] && [ "$(cat "$ROOTS_DROPIN")" = "$want_dropin" ]; then
        skip "racines des outils déjà en place"
    elif [ "$DRY" = 1 ]; then
        plan "écrire $ROOTS_FILE (root, 0644) : ${TOOLS_ROOTS[*]}"
        plan "écrire $ROOTS_DROPIN : $(printf '%s' "$want_dropin" | tr '\n' ' ')"
        UNITS_CHANGED=1
    else
        run install -d -m 0755 -o root -g root "$ROOTS_DIR"
        refuse_unsafe_file "$ROOTS_FILE"
        write_dropin "$ROOTS_FILE" "$want_file" || die "écriture de $ROOTS_FILE impossible"
        run install -d -m 0755 -o root -g root "$MAGICDNS_DROPIN_DIR"
        write_dropin "$ROOTS_DROPIN" "$want_dropin" || die "écriture de $ROOTS_DROPIN impossible"
        UNITS_CHANGED=1
        ok "racines des outils installées : ${TOOLS_ROOTS[*]}"
    fi
    local s path
    for s in "${TOOLS_ROOTS[@]}"; do
        path=${s#*:*:}
        [ "$DRY" = 1 ] || [ -d "$path" ] || warn "le dossier d'une racine n'existe pas encore ($s) : le démon l'ignorera tant qu'il manque"
    done
    info "À AJOUTER À LA MAIN dans config.yaml (le serveur ne propose que les racines déclarées des deux côtés ; seul un humain modifie cette clé) :"
    roots_yaml_fragment | sed 's/^/            /'
    info "Droits : l'utilisateur neo-tools doit pouvoir lire (et écrire pour un rw) ces dossiers : ACL, pas « tous » (docs/administration/host-folders.md §3)."
    info "Puis : sudo systemctl restart neo-tools neo (le démon lit sa liste au démarrage)."
}

# ------------------------------------------- réseau des outils
# Mêmes règles que neo_core::netpolicy (crates/core/src/netpolicy.rs) : le démon et le serveur
# les refont ; ici on refuse tôt, avant d'écrire quoi que ce soit.
valid_network_entry() { # ENTRÉE : @préréglage, ou hôte[:port] (nom DNS exact)
    local e=$1 host port=443
    case $e in
        @pypi | @npm | @crates | @registries) return 0 ;;
        @*) return 1 ;;
    esac
    host=$e
    if [[ $e == *:* ]]; then
        host=${e%:*}
        port=${e##*:}
        [[ $port =~ ^[0-9]{1,5}$ ]] || return 1
        [ "$((10#$port))" -ge 1 ] && [ "$((10#$port))" -le 65535 ] || return 1
    fi
    host=${host,,}
    # étiquettes alphanumériques et tirets, au moins deux, la dernière commence par une lettre
    # (refuse 127.0.0.1, 2130706433, 0x7f.1 : écritures d'une adresse), pas de joker.
    [[ $host =~ ^([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]([a-z0-9-]{0,61}[a-z0-9])?$ ]] || return 1
    case $host in
        localhost | *.localhost | metadata.google.internal | metadata.goog | *.internal | *.local | *.localdomain | *.lan | *.home.arpa) return 1 ;;
    esac
    return 0
}

valid_internal_entry() { # ENTRÉE : "nom:port CIDR" (le démon revérifie tout au démarrage)
    local target range host port net prefix
    [[ $1 =~ ^([^\ ]+)\ ([^\ ]+)$ ]] || return 1
    target=${BASH_REMATCH[1]} range=${BASH_REMATCH[2]}
    [[ $target =~ ^([A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?):([0-9]{1,5})$ ]] || return 1
    host=${BASH_REMATCH[1],,} port=${BASH_REMATCH[3]}
    [ "$((10#$port))" -ge 1 ] && [ "$((10#$port))" -le 65535 ] || return 1
    case $host in localhost | *.localhost | metadata*) return 1 ;; esac
    [[ ${host##*.} =~ ^[0-9]+$ ]] && return 1
    [[ $range =~ ^([0-9a-fA-F:.]+)/([0-9]{1,3})$ ]] || return 1
    net=${BASH_REMATCH[1],,} prefix=$((10#${BASH_REMATCH[2]}))
    case $net in
        10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) [ "$prefix" -ge 16 ] && [ "$prefix" -le 32 ] ;;
        fd7a:115c:a1e0:*) return 1 ;;
        f[cd][0-9a-f][0-9a-f]:*) [ "$prefix" -ge 48 ] && [ "$prefix" -le 128 ] ;;
        *) return 1 ;;
    esac
}

check_network_options() {
    if [ "$CLEAR_NETWORK" = 1 ] && { [ -n "$TOOLS_NETWORK" ] || [ "${#TOOLS_NETWORK_ALLOW[@]}" -gt 0 ] || [ "${#TOOLS_NETWORK_INTERNAL[@]}" -gt 0 ]; }; then
        die "--clear-tools-network et --tools-network s'excluent"
    fi
    if [ "$TOOLS_NAMESPACES" = deny ] && { [ "$TOOLS_NETWORK" = allowlist ] || [ "$TOOLS_NETWORK" = deny ]; }; then
        die "--tools-network $TOOLS_NETWORK a besoin des espaces de noms que --tools-namespaces deny refuse"
    fi
    if [ "${#TOOLS_NETWORK_ALLOW[@]}" -gt 0 ] && [ "$TOOLS_NETWORK" != allowlist ]; then
        die "--tools-network-allow ne va qu'avec --tools-network allowlist"
    fi
    if { [ -n "$TOOLS_PROXY" ] || [ -n "$TOOLS_PROXY_AUTH_ENV" ] || [ "${#TOOLS_NO_PROXY[@]}" -gt 0 ]; } && [ -z "$TOOLS_NETWORK" ]; then
        die "--tools-proxy va avec --tools-network"
    fi
    if [ "${#TOOLS_NETWORK_INTERNAL[@]}" -gt 0 ] && [ "$TOOLS_NETWORK" != allowlist ]; then
        die "--tools-network-internal ne va qu'avec --tools-network allowlist"
    fi
    if [ "${#TOOLS_NETWORK_INTERNAL[@]}" -gt 32 ]; then
        die "--tools-network-internal : 32 entrées au plus"
    fi
    if [ "$TOOLS_NETWORK" = allowlist ] && [ "${#TOOLS_NETWORK_ALLOW[@]}" -eq 0 ] && [ "${#TOOLS_NETWORK_INTERNAL[@]}" -eq 0 ]; then
        die "--tools-network allowlist demande au moins un --tools-network-allow (sinon deny)"
    fi
    if [ "${#TOOLS_NETWORK_ALLOW[@]}" -gt 64 ]; then
        die "--tools-network-allow : 64 entrées au plus"
    fi
}

network_file_content() {
    printf '# Plafond réseau du démon d'\''outils, lu par neo-toolrunner --network-file.\n'
    printf '# La politique effective d'\''un appel est la plus stricte de ce plafond et de tools.network\n'
    printf '# (config.yaml). Propriétaire root, non inscriptible par d'\''autres : le démon refuse ce\n'
    printf '# fichier s'\''il est inscriptible par un autre. Écrit par deploy/install.sh --tools-network.\n'
    printf 'mode %s\n' "$TOOLS_NETWORK"
    local a
    for a in "${TOOLS_NETWORK_ALLOW[@]}"; do
        printf 'allow %s\n' "$a"
    done
    for a in "${TOOLS_NETWORK_INTERNAL[@]}"; do
        printf 'internal %s\n' "$a"
    done
    if [ -n "$TOOLS_PROXY" ]; then
        printf 'proxy %s\n' "$TOOLS_PROXY"
        [ -z "$TOOLS_PROXY_AUTH_ENV" ] || printf 'proxy-auth-env %s\n' "$TOOLS_PROXY_AUTH_ENV"
        for a in "${TOOLS_NO_PROXY[@]}"; do
            printf 'no-proxy %s\n' "$a"
        done
    fi
}

network_dropin_content() {
    printf '[Service]\n'
    printf '# Écrit par deploy/install.sh --tools-network.\n'
    printf '# L'\''isolation réseau par appel (deny, allowlist) crée un espace de noms utilisateur et\n'
    printf '# réseau (unshare) : RestrictNamespaces=yes les interdit. Coût : les commandes gardent la\n'
    printf '# surface noyau des espaces de noms non privilégiés (docs/fr/contributing/security/threat-model-network-packages.md).\n'
    printf 'RestrictNamespaces=user net\n'
    # Le filtre IP de l'unité refuse les réseaux privés : seules les plages déclarées y font exception.
    local a
    for a in "${TOOLS_NETWORK_INTERNAL[@]}"; do
        printf 'IPAddressAllow=%s\n' "${a##* }"
    done
}

network_yaml_fragment() {
    printf 'tools:\n  network:\n    mode: %s\n' "$TOOLS_NETWORK"
    if [ "$TOOLS_NETWORK" = allowlist ]; then
        local a
        if [ "${#TOOLS_NETWORK_ALLOW[@]}" -gt 0 ]; then
            printf '    allow:\n'
            for a in "${TOOLS_NETWORK_ALLOW[@]}"; do
                printf '      - "%s"\n' "$a"
            done
        fi
        if [ "${#TOOLS_NETWORK_INTERNAL[@]}" -gt 0 ]; then
            printf '    internal:\n'
            for a in "${TOOLS_NETWORK_INTERNAL[@]}"; do
                printf '      - "%s"\n' "$a"
            done
        fi
    fi
}

step_tools_network() {
    if [ "$CLEAR_NETWORK" = 1 ]; then
        if [ -e "$NETWORK_FILE" ] || [ -e "$NETWORK_DROPIN" ]; then
            run rm -f -- "$NETWORK_FILE" "$NETWORK_DROPIN"
            UNITS_CHANGED=1
            okr "plafond réseau des outils retiré ($NETWORK_FILE, $NETWORK_DROPIN) ; retirer aussi tools.network de config.yaml"
        else
            skip "aucun plafond réseau installé"
        fi
        return 0
    fi
    if [ -z "$TOOLS_NETWORK" ]; then
        if [ -f "$NETWORK_FILE" ]; then
            skip "plafond réseau des outils déjà en place ($NETWORK_FILE), conservé ; --clear-tools-network pour le retirer"
        else
            skip "réseau des outils : open (défaut, comportement historique) ; --tools-network allowlist|deny recommandé (docs/fr/contributing/security/threat-model-network-packages.md)"
        fi
        return 0
    fi
    local want_file want_dropin=""
    want_file=$(network_file_content)
    [ "$TOOLS_NETWORK" = open ] || want_dropin=$(network_dropin_content)
    if [ -f "$NETWORK_FILE" ] && [ "$(cat "$NETWORK_FILE")" = "$want_file" ] \
        && { { [ -z "$want_dropin" ] && [ ! -e "$NETWORK_DROPIN" ]; } || { [ -f "$NETWORK_DROPIN" ] && [ "$(cat "$NETWORK_DROPIN")" = "$want_dropin" ]; }; }; then
        skip "plafond réseau des outils déjà en place"
    elif [ "$DRY" = 1 ]; then
        plan "écrire $NETWORK_FILE (root, 0644) : mode $TOOLS_NETWORK ${TOOLS_NETWORK_ALLOW[*]:-}"
        if [ -n "$want_dropin" ]; then
            plan "écrire $NETWORK_DROPIN : RestrictNamespaces=user net"
        else
            plan "retirer $NETWORK_DROPIN s'il existe (open n'isole pas les commandes)"
        fi
        UNITS_CHANGED=1
    else
        run install -d -m 0755 -o root -g root "$ROOTS_DIR"
        refuse_unsafe_file "$NETWORK_FILE"
        write_dropin "$NETWORK_FILE" "$want_file" || die "écriture de $NETWORK_FILE impossible"
        if [ -n "$want_dropin" ]; then
            run install -d -m 0755 -o root -g root "$MAGICDNS_DROPIN_DIR"
            write_dropin "$NETWORK_DROPIN" "$want_dropin" || die "écriture de $NETWORK_DROPIN impossible"
        else
            run rm -f -- "$NETWORK_DROPIN"
        fi
        UNITS_CHANGED=1
        ok "plafond réseau des outils installé : $TOOLS_NETWORK ${TOOLS_NETWORK_ALLOW[*]:-}"
    fi
    info "À AJOUTER À LA MAIN dans config.yaml (clé du plancher : seul un humain la modifie ; le démon applique le plus strict des deux) :"
    network_yaml_fragment | sed 's/^/            /'
    if [ "$TOOLS_NETWORK" != open ]; then
        info "Isolation par espace de noms : vérifier avec scripts/verify-isolation.sh (critères 26 à 30) ; sans user namespaces, les commandes sont REFUSÉES (jamais lancées sans isolement)."
    fi
    info "Puis : sudo systemctl restart neo-tools neo (le démon lit son plafond au démarrage)."
}

namespaces_dropin_content() { # allow|deny
    printf '[Service]\n'
    printf '# Écrit par deploy/install.sh --tools-namespaces %s, gardé aux mises à jour.\n' "$1"
    if [ "$1" = allow ]; then
        printf '# neo lance son git local (mode Code, panneau Git) SANS réseau : il lui faut un espace de noms\n'
        printf '# utilisateur et réseau. Coût : les commandes de l'\''agent peuvent en créer aussi (surface noyau,\n'
        printf '# docs/fr/contributing/security/threat-model-network-packages.md) ; leur accès au réseau ne change pas.\n'
        printf 'RestrictNamespaces=user net\n'
    else
        printf '# Refusé : RestrictNamespaces=yes de l'\''unité s'\''applique. Le mode Code et le panneau Git sont\n'
        printf '# indisponibles. Pour revenir : install.sh update --tools-namespaces allow\n'
    fi
}

# Le mode Code marche dès l'installation : sans choix déjà fait, l'isolement est autorisé.
step_tools_namespaces() {
    local want choice=${TOOLS_NAMESPACES:-allow}
    if [ -z "$TOOLS_NAMESPACES" ] && [ -f "$NAMESPACES_DROPIN" ]; then
        skip "isolement des commandes de neo : choix en place conservé ($NAMESPACES_DROPIN)"
    else
        want=$(namespaces_dropin_content "$choice")
        if [ -f "$NAMESPACES_DROPIN" ] && [ "$(cat "$NAMESPACES_DROPIN")" = "$want" ]; then
            skip "isolement des commandes de neo : $choice, déjà en place"
        elif [ "$DRY" = 1 ]; then
            plan "écrire $NAMESPACES_DROPIN : isolement des commandes de neo, $choice"
            UNITS_CHANGED=1
        else
            run install -d -m 0755 -o root -g root "$MAGICDNS_DROPIN_DIR"
            write_dropin "$NAMESPACES_DROPIN" "$want" || die "écriture de $NAMESPACES_DROPIN impossible"
            UNITS_CHANGED=1
            ok "isolement des commandes de neo : $choice ($NAMESPACES_DROPIN)"
        fi
        if [ "$choice" = allow ]; then
            info "Le mode Code en a besoin. Coût : les commandes de l'agent peuvent aussi créer des espaces de noms (surface noyau) ; leur accès au réseau ne change pas. Pour refuser : --tools-namespaces deny"
        else
            info "Le mode Code et le panneau Git ne marcheront pas."
        fi
    fi
    if [ "$choice" = allow ] && userns_off; then
        warn "le noyau interdit les espaces de noms utilisateur : le mode Code ne marchera pas (user.max_user_namespaces ou kernel.unprivileged_userns_clone à 0 ; docs/troubleshooting.md)"
    fi
}

userns_off() {
    local f
    for f in "$PROC_SYS/user/max_user_namespaces" "$PROC_SYS/kernel/unprivileged_userns_clone"; do
        [ "$(cat "$f" 2>/dev/null)" != 0 ] || return 0
    done
    return 1
}

# ---------------------------------------------- emplacements du kit (bin, ...)
find_dir() { # NOM : deploy ou scripts, à côté du script ou un cran au-dessus
    if [ -d "$SELF_DIR/$1" ]; then
        printf '%s' "$SELF_DIR/$1"
    elif [ -d "$SELF_DIR/../$1" ]; then
        (cd "$SELF_DIR/../$1" && pwd)
    fi
}

locate_kit() {
    DEPLOY_DIR=$(find_dir deploy)
    SCRIPTS_DIR=$(find_dir scripts)
    if [ -z "$BIN_DIR" ]; then
        local c
        for c in "$SELF_DIR/bin" "$PWD/bin" "$SELF_DIR/../target/$(uname -m)-unknown-linux-gnu/release"; do
            if [ -d "$c" ]; then
                BIN_DIR=$c
                break
            fi
        done
    fi
    [ -n "$BIN_DIR" ] || BIN_DIR=$SELF_DIR/bin
    # install.sh hors de son kit (copié seul sur le VPS) avec --bin-dir : le deploy/ posé avec les binaires
    # (dossier de sortie de deploy/build-on-vps.sh, ou bin/ d'une archive extraite).
    if [ -z "$DEPLOY_DIR" ]; then
        local d
        for d in "$BIN_DIR/deploy" "$BIN_DIR/../deploy"; do
            if [ -d "$d" ]; then
                DEPLOY_DIR=$(cd "$d" && pwd)
                break
            fi
        done
    fi
}

# ------------------------------------------------------------------ préflight
kernel_ge() { # MAJ MIN
    local rel maj min
    rel=$(uname -r)
    maj=${rel%%.*}
    min=${rel#*.}
    min=${min%%[!0-9]*}
    [ "${maj:-0}" -gt "$1" ] || { [ "${maj:-0}" -eq "$1" ] && [ "${min:-0}" -ge "$2" ]; }
}

preflight() {
    step "Préflight"
    if [ "${NEO_INSTALL_SKIP_PREFLIGHT:-0}" = 1 ]; then
        [ "$DRY" = 1 ] || die "NEO_INSTALL_SKIP_PREFLIGHT=1 n'est accepté qu'avec --dry-run"
        skip "préflight ignoré (NEO_INSTALL_SKIP_PREFLIGHT=1, --dry-run) : le plan ci-dessous n'est pas validé pour cette machine"
        return 0
    fi
    [ "$(uname -s)" = Linux ] || die "système $(uname -s) : ce script installe sur Linux (VPS Debian/Ubuntu). Pour voir le plan : --dry-run avec NEO_INSTALL_SKIP_PREFLIGHT=1"
    case $(uname -m) in
        x86_64 | aarch64) ;;
        *) die "architecture $(uname -m) : x86_64 ou aarch64 requis" ;;
    esac
    ok "Linux $(uname -m)"
    [ "$(id -u)" = 0 ] || die "root requis"
    ok "root"
    if [ -d /run/systemd/system ] && have systemctl; then
        ok "systemd actif"
    else
        die "systemd absent (pas de /run/systemd/system) : les unités ne peuvent pas être installées"
    fi
    local fst
    fst=$(stat -f -c %T /sys/fs/cgroup 2>/dev/null || echo absent)
    [ "$fst" = cgroup2fs ] || die "cgroup v2 requis (/sys/fs/cgroup : $fst) ; shell_exec serait refusé"
    ok "cgroup v2"
    kernel_ge 5 14 || die "noyau $(uname -r) < 5.14 (cgroup.kill requis par shell_exec)"
    ok "noyau $(uname -r) >= 5.14"
    local c missing=""
    for c in fallocate mkfs.ext4 mountpoint findmnt runuser setsid install cmp awk grep timeout; do
        have "$c" || missing="$missing $c"
    done
    [ -z "$missing" ] || die "commandes absentes :$missing (Debian/Ubuntu : apt install util-linux e2fsprogs coreutils)"
    ok "commandes requises présentes"
    if have python3; then ok "python3 présent"; else warn "python3 absent : l'outil execute_code ne marchera pas, et config.yaml ne pourra pas être modifié automatiquement"; fi
    if [ "$CMD" = tools ]; then return 0; fi
    if have tailscale; then ok "tailscale présent"; else warn "tailscale absent : le serveur ne sera pas exposé au tailnet (tailscale serve) ; un navigateur ne pourra pas s'y connecter"; fi
    have curl || warn "curl absent : la vérification de /api/status sera sautée"
}

run_diagnose() {
    step "Diagnostic de la machine (scripts/diagnose-vps.sh)"
    if [ -z "${SCRIPTS_DIR:-}" ] || [ ! -f "$SCRIPTS_DIR/diagnose-vps.sh" ]; then
        skip "diagnose-vps.sh introuvable à côté du script"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "bash $SCRIPTS_DIR/diagnose-vps.sh ; abandon si [manque] noyau, systemd, cgroup, délégation ou loop"
        return 0
    fi
    local out rc=0 hard=0 line
    out=$(bash "$SCRIPTS_DIR/diagnose-vps.sh" 2>&1) || rc=$?
    if [ "$rc" = 0 ]; then
        ok "diagnose-vps.sh : aucun manque bloquant"
    fi
    while IFS= read -r line; do
        case $line in
            '[manque]'*)
                case $line in
                    *noyau* | *systemd* | *systemctl* | *cgroup* | *délégation* | *contrôleur* | *loop*)
                        bad "$line"
                        hard=1
                        ;;
                    *) warn "$line" ;;
                esac
                ;;
        esac
    done <<<"$out"
    if [ "$hard" = 1 ]; then
        printf '\nSortie complète du diagnostic :\n%s\n' "$out" >&2
        die "la machine ne remplit pas les prérequis (lignes [manque] ci-dessus)"
    fi
    if [ "$rc" != 0 ]; then
        info "autres [manque] signalés en [attention] : relire la sortie de scripts/diagnose-vps.sh"
    fi
}

# ------------------------------------------------------------- utilisateurs
step_users() {
    step "Utilisateurs statiques (sysusers)"
    local src=${DEPLOY_DIR:-}/sysusers.d/neo.conf dst=$SYSUSERS_DIR/neo.conf
    [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
    local changed=0
    if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
        skip "$dst déjà à jour"
    else
        run install -d -m 0755 -o root -g root "$SYSUSERS_DIR" # absent d'un Debian ou Ubuntu récent
        run install -m 0644 -o root -g root "$src" "$dst"
        changed=1
        okr "$dst installé"
    fi
    if [ "$changed" = 1 ] || ! id neo >/dev/null 2>&1 || ! id neo-tools >/dev/null 2>&1 || ! id neo-mcp >/dev/null 2>&1; then
        run systemd-sysusers "$dst"
        if [ "$DRY" != 1 ]; then
            if ! id neo >/dev/null 2>&1 || ! id neo-tools >/dev/null 2>&1 || ! id neo-mcp >/dev/null 2>&1; then die "utilisateurs neo / neo-tools / neo-mcp non créés"; fi
            ok "utilisateurs neo, neo-tools et neo-mcp présents"
        fi
    else
        skip "utilisateurs neo, neo-tools et neo-mcp déjà présents"
    fi
    if [ "$DRY" != 1 ]; then
        local a b
        # Aucun utilisateur dans le groupe d'un autre (outils T2, MCP T13/T14).
        for a in neo neo-tools neo-mcp neo-engine; do
            for b in neo neo-tools neo-mcp neo-engine; do
                [ "$a" = "$b" ] && continue
                id "$a" >/dev/null 2>&1 || continue
                if id -nG "$a" | tr ' ' '\n' | grep -qx "$b"; then
                    die "$a est membre du groupe $b : retirer (modèle de menace des outils, T2, MCP T13)"
                fi
            done
        done
    fi
}

# ----------------------------------------------------------------- binaires
elf_native() { # FICHIER : ELF 64 bits de l'architecture de cette machine (octets lus avec od, sans `file`)
    local b machine=3e # EM_X86_64
    [ "$(uname -m)" != aarch64 ] || machine=b7 # EM_AARCH64
    b=$(od -An -v -tx1 -N20 "$1" 2>/dev/null | tr -d '\n') || return 1
    # shellcheck disable=SC2086
    set -- $b
    [ "${1:-}" = 7f ] && [ "${2:-}" = 45 ] && [ "${3:-}" = 4c ] && [ "${4:-}" = 46 ] &&
        [ "${5:-}" = 02 ] && [ "${19:-}" = "$machine" ] && [ "${20:-}" = 00 ]
}

BINS_CHANGED=0
PREV_SAVED=""

verify_sums() {
    local sums=$SELF_DIR/SHA256SUMS
    if [ ! -f "$sums" ]; then
        skip "pas de SHA256SUMS à côté du script : binaires non vérifiés"
        return 0
    fi
    if ! have sha256sum; then
        warn "sha256sum absent : SHA256SUMS non vérifié"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "sha256sum -c SHA256SUMS (refus en cas de différence)"
        return 0
    fi
    # Ce script n'est pas toujours à côté de SHA256SUMS (copie lancée depuis un autre dossier, lien, kit
    # déplacé) : sa propre ligne ne peut alors pas être vérifiée, et c'est la seule. Les binaires, unités
    # et fichiers web restent contrôlés ; ce script, lui, n'est jamais installé depuis le kit.
    local list=$sums tmp=""
    if [ ! -f "$SELF_DIR/install.sh" ] && grep -q ' install\.sh$' "$sums"; then
        warn "install.sh n'est pas à côté de SHA256SUMS ($SELF_DIR) : sa somme n'est pas vérifiée (le script en cours est $SELF) ; le reste de l'archive l'est"
        tmp=$(mktemp)
        grep -v ' install\.sh$' "$sums" >"$tmp" || true
        list=$tmp
    fi
    if (cd "$SELF_DIR" && sha256sum -c --quiet "$list" >/dev/null 2>&1); then
        ok "SHA256SUMS : archive intègre"
        [ -z "$tmp" ] || rm -f "$tmp"
    else
        (cd "$SELF_DIR" && sha256sum -c "$list" 2>&1 | grep -v ': OK$' >&2) || true
        [ -z "$tmp" ] || rm -f "$tmp"
        die "SHA256SUMS ne correspond pas : archive corrompue ou modifiée, rien n'est installé"
    fi
    local bd
    bd=$(cd "$BIN_DIR" 2>/dev/null && pwd)
    if [ "$bd" != "$SELF_DIR/bin" ] && [ "$bd" != "$SELF_DIR" ]; then
        warn "--bin-dir ($BIN_DIR) est hors de l'archive : ces binaires ne sont pas couverts par SHA256SUMS"
    fi
}

# Installe un binaire de façon atomique (même système de fichiers, puis mv) et
# garde l'ancien en .prev pour le retour arrière.
install_binary() { # SOURCE DESTINATION
    local src=$1 dst=$2
    run install -m 0755 -o root -g root "$src" "$dst.new"
    if [ -f "$dst" ] && [ ! -L "$dst" ]; then
        run cp -p "$dst" "$dst.prev.new"
        run mv -f "$dst.prev.new" "$dst.prev"
        PREV_SAVED="$PREV_SAVED $(basename "$dst")"
    fi
    run mv -f "$dst.new" "$dst"
}

rollback_binaries() {
    local b
    for b in $PREV_SAVED; do
        if [ -f "$INST_BIN/$b.prev" ]; then
            mv -f "$INST_BIN/$b.prev" "$INST_BIN/$b"
            ok "$INST_BIN/$b : version précédente restaurée"
        fi
    done
}

step_binaries() {
    step "Binaires dans $INST_BIN"
    local b src dst
    verify_sums
    for b in $BINARIES; do
        src=$BIN_DIR/$b
        if [ ! -f "$src" ] && [ "$DRY" = 1 ]; then
            warn "binaire introuvable (plan seulement) : $src"
            continue
        fi
        if [ ! -f "$src" ]; then
            die "binaire introuvable : $src (--bin-dir ; archive de scripts/package-release.sh)"
        fi
        if [ "$DRY" != 1 ]; then
            elf_native "$src" || die "$src n'est pas un ELF $(uname -m) 64 bits (compiler pour $(uname -m)-unknown-linux-gnu)"
        fi
    done
    for b in $BINARIES; do
        src=$BIN_DIR/$b
        dst=$INST_BIN/$b
        if [ "$DRY" = 1 ] && [ ! -f "$src" ]; then
            plan "installer $src -> $dst (root:root 0755, atomique, ancienne version en .prev)"
            continue
        fi
        if [ -f "$dst" ] && cmp -s "$src" "$dst" &&
            [ "$(stat -c '%U:%G %a' "$dst" 2>/dev/null)" = "root:root 755" ]; then
            skip "$dst déjà à jour"
        else
            install_binary "$src" "$dst"
            BINS_CHANGED=1
            okr "$dst installé (root:root 0755)"
        fi
    done
    if [ "$DRY" != 1 ]; then
        # neo-toolprobe sans argument sort en 2 avec son usage : preuve que
        # le binaire se charge (glibc, architecture) sans rien lancer.
        local out rc=0
        out=$("$INST_BIN/neo-toolprobe" 2>&1) || rc=$?
        if [ "$rc" = 2 ] && printf '%s' "$out" | grep -q 'usage: neo-toolprobe'; then
            ok "neo-toolprobe s'exécute (binaires chargeables sur cette machine)"
        else
            rollback_binaries
            die "neo-toolprobe ne s'exécute pas comme attendu (code $rc) : $out"
        fi
    fi
}

# Installe la CLI et son enveloppeur. Jamais d'écrasement d'un autre programme nommé neo.
# L'enveloppeur de la CLI : dans deploy/ du kit, sinon à côté du script (install.sh copié avec lui), à côté
# du dossier des binaires (--bin-dir d'une archive ou d'un dépôt), ou dans ./deploy. Vide si introuvable.
find_cli_wrapper() {
    local c
    for c in ${DEPLOY_DIR:+"$DEPLOY_DIR/neo-cli-wrapper.sh"} "$SELF_DIR/neo-cli-wrapper.sh" \
        "$BIN_DIR/../deploy/neo-cli-wrapper.sh" "$PWD/deploy/neo-cli-wrapper.sh"; do
        if [ -f "$c" ] && grep -qxF "$CLI_WRAPPER_MARK" "$c" 2>/dev/null; then
            printf '%s' "$c"
            return 0
        fi
    done
}

step_cli() {
    step "CLI neo (enveloppeur vers l'utilisateur du service)"
    local src=$BIN_DIR/$CLI_SRC real=$INST_BIN/$CLI_REAL wrap=$INST_BIN/$CLI_WRAPPER wsrc
    if [ ! -f "$src" ]; then
        skip "pas de binaire $CLI_SRC dans $BIN_DIR (archive antérieure à la CLI) : CLI non installée"
        return 0
    fi
    if [ -e "$wrap" ] && ! grep -qxF "$CLI_WRAPPER_MARK" "$wrap" 2>/dev/null; then
        warn "$wrap existe et n'est pas l'enveloppeur de neo : CLI non installée (le déplacer, puis relancer)"
        return 0
    fi
    wsrc=$(find_cli_wrapper)
    if [ -z "$wsrc" ]; then
        # La CLI est facultative : un kit incomplet ne bloque pas l'installation du serveur. Un enveloppeur
        # déjà en place (marqueur) est gardé et le binaire réel mis à jour ; sinon la CLI n'est pas installée.
        if [ -f "$wrap" ]; then
            warn "neo-cli-wrapper.sh introuvable (cherché dans ${DEPLOY_DIR:-<pas de deploy/>}, $SELF_DIR, $BIN_DIR/../deploy, $PWD/deploy) : enveloppeur existant $wrap conservé"
        else
            warn "neo-cli-wrapper.sh introuvable (cherché dans ${DEPLOY_DIR:-<pas de deploy/>}, $SELF_DIR, $BIN_DIR/../deploy, $PWD/deploy) : CLI non installée. Lancer install.sh depuis l'archive extraite (ou deploy/install.sh d'un clone du dépôt), qui contient deploy/neo-cli-wrapper.sh"
            return 0
        fi
    fi
    if [ "$DRY" = 1 ]; then
        plan "installer $src -> $real (root:root 0755, atomique, ancienne version en .prev)${wsrc:+ ; $wsrc -> $wrap (root:root 0755)}"
        plan "contrôle : $real version"
        return 0
    fi
    elf_native "$src" || die "$src n'est pas un ELF $(uname -m) 64 bits (compiler pour $(uname -m)-unknown-linux-gnu)"
    if [ -f "$real" ] && cmp -s "$src" "$real" && [ "$(stat -c '%U:%G %a' "$real" 2>/dev/null)" = "root:root 755" ]; then
        skip "$real déjà à jour"
    else
        install_binary "$src" "$real"
        ok "$real installé (root:root 0755)"
    fi
    local out rc=0
    out=$("$real" version 2>&1) || rc=$?
    if [ "$rc" = 0 ] && printf '%s' "$out" | grep -q '^neo '; then
        ok "neo-cli s'exécute ($out)"
    else
        rollback_binaries
        die "neo-cli ne s'exécute pas comme attendu (code $rc) : $out"
    fi
    if [ -z "$wsrc" ]; then
        : # enveloppeur existant conservé (voir plus haut)
    elif [ -f "$wrap" ] && cmp -s "$wsrc" "$wrap" && [ "$(stat -c '%U:%G %a' "$wrap" 2>/dev/null)" = "root:root 755" ]; then
        skip "$wrap déjà à jour"
    else
        run install -m 0755 -o root -g root "$wsrc" "$wrap"
        okr "$wrap installé (root:root 0755) : lance la CLI sous l'utilisateur neo sur $STATE_DIR"
    fi
    info "usage : neo  |  neo -q \"…\" -Q  |  neo plugins list  (depuis root, ou un compte autorisé à passer à l'utilisateur du service par sudo)"
}

# Installe l'interface web (dossier web/ de l'archive), en root:root, remplacée d'un bloc.
step_web() {
    step "Interface web (WebApp)"
    local src=${WEB_SRC:-$SELF_DIR/web}
    # Copie du dépôt (build-on-vps.sh --then-update) : web/out, si quelqu'un l'a construit.
    if [ -z "${WEB_SRC:-}" ] && [ ! -f "$src/index.html" ] && [ -f "$SELF_DIR/../web/out/index.html" ]; then
        src=$SELF_DIR/../web/out
    fi
    if [ ! -f "$src/index.html" ]; then
        skip "pas d'interface web (archive construite sans npm, ni --web-dir) : non installée"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "copier $src -> $WEB_DST (root:root, dossiers 0755, fichiers 0644, remplacé d'un bloc)"
        return 0
    fi
    local parent new
    parent=$(dirname "$WEB_DST")
    new=$WEB_DST.new
    install -d -m 0755 -o root -g root "$parent"
    rm -rf -- "$new"
    cp -R -- "$src" "$new"
    find "$new" -type d -exec chmod 0755 {} +
    find "$new" -type f -exec chmod 0644 {} +
    chown -R root:root "$new"
    rm -rf -- "$WEB_DST.prev"
    [ ! -e "$WEB_DST" ] || mv -- "$WEB_DST" "$WEB_DST.prev"
    mv -- "$new" "$WEB_DST"
    rm -rf -- "$WEB_DST.prev"
    ok "interface web installée dans $WEB_DST (https://<nom du VPS>.<tailnet>.ts.net/ une fois tailscale serve actif)"
}

# Facultatif : sans lui, les sorties arrivent entières.
step_rtk() {
    local src=$SELF_DIR/rtk new=$RTK_DST.new f
    if [ ! -f "$src/rtk" ]; then
        skip "pas de rtk dans l'archive : les sorties des commandes ne seront pas raccourcies"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "copier $src -> $RTK_DST (root:root, remplacé d'un bloc)"
        return 0
    fi
    if cmp -s "$src/rtk" "$RTK_DST/rtk" && cmp -s "$src/config.toml" "$RTK_DST/config.toml"; then
        skip "$RTK_DST déjà à jour"
        return 0
    fi
    install -d -m 0755 -o root -g root "$(dirname "$RTK_DST")"
    rm -rf -- "$new" "$RTK_DST.prev"
    install -d -m 0755 -o root -g root "$new"
    for f in LICENSE config.toml; do install -m 0644 -o root -g root "$src/$f" "$new/$f"; done
    install -m 0755 -o root -g root "$src/rtk" "$new/rtk"
    [ ! -e "$RTK_DST" ] || mv -- "$RTK_DST" "$RTK_DST.prev"
    mv -- "$new" "$RTK_DST"
    rm -rf -- "$RTK_DST.prev"
    BINS_CHANGED=1 # le démon d'outils le cherche à son démarrage
    ok "$RTK_DST installé (sorties de commandes raccourcies ; réglage tools.shell.compact_output)"
}

# ------------------------------------------------------------ disque borné
to_bytes() { # 2G -> octets, vide si numfmt absent
    have numfmt || return 0
    local s=${1%iB}
    numfmt --from=iec "$s" 2>/dev/null || true
}

fstab_entry_for() { # POINT : affiche la source du fstab pour ce point de montage
    awk -v m="$1" '$0 !~ /^[[:space:]]*#/ && $2 == m { print $1; exit }' "$FSTAB" 2>/dev/null || true
}

# Contenu de FSTAB sans l'entrée (SOURCE, POINT) ; commentaires conservés.
fstab_without_entry() { # FSTAB SOURCE POINT
    awk -v s="$2" -v m="$3" '$0 ~ /^[[:space:]]*#/ || !($1 == s && $2 == m)' "$1"
}

# Contenu de FSTAB avec LIGNE ajoutée, un saut de ligne final garanti avant.
fstab_with_line() { # FSTAB LIGNE
    cat -- "$1"
    if [ -s "$1" ] && [ -n "$(tail -c 1 "$1")" ]; then printf '\n'; fi
    printf '%s\n' "$2"
}

fstab_errors() { # FICHIER : affiche le nombre d'erreurs (parse + erreurs) de findmnt --verify ; échec si illisible
    local out n
    out=$(LC_ALL=C findmnt --verify --tab-file "$1" 2>&1) || true
    if printf '%s\n' "$out" | grep -qiE 'no errors'; then
        printf '0'
        return 0
    fi
    n=$(printf '%s\n' "$out" | grep -oE '[0-9]+ (parse )?errors?' | grep -oE '^[0-9]+' | awk '{ s += $1; c++ } END { if (c > 0) print s }') || return 1
    [ -n "$n" ] || return 1
    printf '%s' "$n"
}

# Contrôles du candidat AVANT le remplacement : une écriture tronquée (disque
# plein) aurait moins de lignes, donc moins d'erreurs, et passerait la validation.
fstab_check_added() { # ORIGINAL CANDIDAT LIGNE
    local osz csz extra=1
    osz=$(wc -c <"$1") || return 1
    csz=$(wc -c <"$2") || return 1
    if [ "$osz" -eq 0 ] || [ -z "$(tail -c 1 "$1")" ]; then extra=0; fi
    [ "$csz" -eq $((osz + extra + ${#3} + 1)) ] || return 1
    head -c "$osz" "$2" | cmp -s - "$1" || return 1
    [ "$(tail -n 1 "$2")" = "$3" ]
}

fstab_check_removed() { # ORIGINAL CANDIDAT SOURCE POINT
    local n o c
    n=$(awk -v s="$3" -v m="$4" '$0 !~ /^[[:space:]]*#/ && $1 == s && $2 == m { n++ } END { print n + 0 }' "$1") || return 1
    o=$(awk 'END { print NR }' "$1") || return 1
    c=$(awk 'END { print NR }' "$2") || return 1
    [ "$c" -eq $((o - n)) ]
}

# Une entrée (SOURCE, POINT) qui change de source et de point : mêmes options, toutes les autres lignes intactes.
fstab_replaced() { # FSTAB SOURCE POINT NSOURCE NPOINT
    awk -v s="$2" -v m="$3" -v ns="$4" -v nm="$5" '
        $0 !~ /^[[:space:]]*#/ && $1 == s && $2 == m { $1 = ns; $2 = nm } { print }' "$1"
}

fstab_check_replaced() { # ORIGINAL CANDIDAT SOURCE POINT NSOURCE NPOINT
    [ "$(awk 'END { print NR }' "$1")" -eq "$(awk 'END { print NR }' "$2")" ] || return 1
    fstab_without_entry "$1" "$3" "$4" | cmp -s - <(fstab_without_entry "$2" "$5" "$6")
}

# Remplace FSTAB de façon atomique par CANDIDAT (déjà écrit dans le même
# dossier), après validation par findmnt --verify : refus si elle ajoute des
# erreurs ou si findmnt est illisible.
fstab_install_candidate() { # CANDIDAT
    local cand=$1 e0 e1
    if have findmnt && findmnt --help 2>&1 | grep -q -- '--verify'; then
        e0=$(fstab_errors "$FSTAB") || { rm -f -- "$cand"; return 1; }
        e1=$(fstab_errors "$cand") || { rm -f -- "$cand"; return 1; }
        if [ "$e1" -gt "$e0" ]; then
            rm -f -- "$cand"
            return 1
        fi
    fi
    sync || true
    mv -f -- "$cand" "$FSTAB" || { rm -f -- "$cand"; return 1; }
}

# Écrit FSTAB = ancien + LIGNE (ou sans l'entrée), avec sauvegarde vérifiée.
# Appelée dans un contexte `|| die` où set -e est inactif : chaque commande
# porte donc son propre `|| return 1`.
FSTAB_PRE=""
fstab_edit() { # add LIGNE | remove SOURCE POINT | replace SOURCE POINT NSOURCE NPOINT
    local cand pre
    pre=$FSTAB.neo.bak-$(date +%Y%m%d%H%M%S) || return 1
    cp -p "$FSTAB" "$pre" || return 1
    if ! cmp -s "$FSTAB" "$pre"; then
        rm -f -- "$pre"
        return 1
    fi
    cand=$(mktemp "$(dirname "$FSTAB")/.fstab.neo.XXXXXX") || return 1
    cp -p "$FSTAB" "$cand" || { rm -f -- "$cand"; return 1; }
    case $1 in
        add)
            fstab_with_line "$FSTAB" "$2" >"$cand" || { rm -f -- "$cand"; return 1; }
            fstab_check_added "$FSTAB" "$cand" "$2" || { rm -f -- "$cand"; return 1; }
            ;;
        remove)
            fstab_without_entry "$FSTAB" "$2" "$3" >"$cand" || { rm -f -- "$cand"; return 1; }
            fstab_check_removed "$FSTAB" "$cand" "$2" "$3" || { rm -f -- "$cand"; return 1; }
            ;;
        replace)
            fstab_replaced "$FSTAB" "$2" "$3" "$4" "$5" >"$cand" || { rm -f -- "$cand"; return 1; }
            fstab_check_replaced "$FSTAB" "$cand" "$2" "$3" "$4" "$5" || { rm -f -- "$cand"; return 1; }
            ;;
        *) rm -f -- "$cand"; return 1 ;;
    esac
    fstab_install_candidate "$cand" || return 1
    FSTAB_PRE=$pre
}

fstab_restore() {
    [ -n "$FSTAB_PRE" ] && [ -f "$FSTAB_PRE" ] || return 0
    cp -p "$FSTAB_PRE" "$FSTAB.neo.restore" || return 1
    if ! cmp -s "$FSTAB_PRE" "$FSTAB.neo.restore"; then
        rm -f -- "$FSTAB.neo.restore"
        return 1
    fi
    sync || true
    mv -f -- "$FSTAB.neo.restore" "$FSTAB" || return 1
    systemctl daemon-reload || true
    info "$FSTAB remis dans son état d'avant ($FSTAB_PRE)"
}

mount_help() {
    cat >&2 <<EOF
            Le montage de $TOOLS_MNT a échoué. Pistes :
              - périphérique loop absent : sudo modprobe loop ; ls /dev/loop-control
              - VPS en conteneur (LXC/OpenVZ) : pas de loop, utiliser une partition ou un
                volume dédié monté sur $TOOLS_MNT (même entrée fstab), voir docs/administration/isolated-tools.md § 2
              - détail : sudo dmesg | tail ; journalctl -b | grep -i loop
EOF
}

FSTAB_ADDED=0

step_disk() {
    step "Disque borné des outils ($TOOLS_MNT, image $DISK_PATH, $DISK_SIZE)"
    if [ "$DRY" != 1 ] && mountpoint -q "$TOOLS_MNT"; then
        local src
        src=$(findmnt -n -o SOURCE "$TOOLS_MNT" 2>/dev/null || true)
        ok "$TOOLS_MNT est déjà un point de montage (source : ${src:-?})"
        if [ -z "$(fstab_entry_for "$TOOLS_MNT")" ]; then
            warn "$TOOLS_MNT est monté mais absent de /etc/fstab : il ne survivra pas à un redémarrage"
        fi
        fix_tools_mnt_perms
        return 0
    fi

    # 1. image : créée une seule fois, jamais recréée ni reformatée.
    refuse_unsafe_file "$DISK_PATH"
    if [ -e "$DISK_PATH" ]; then
        skip "image $DISK_PATH déjà présente (ni recréée ni reformatée)"
        if [ "$DRY" != 1 ] && have blkid; then
            local t
            t=$(blkid -p -o value -s TYPE "$DISK_PATH" 2>/dev/null || true)
            [ "$t" = ext4 ] || die "$DISK_PATH n'est pas une image ext4 (type : '${t:-aucun}') ; je ne la touche pas : la déplacer ou la supprimer vous-même"
        fi
    else
        local dir need avail
        dir=$(dirname "$DISK_PATH")
        [ "$DRY" = 1 ] || [ -d "$dir" ] || die "dossier inexistant : $dir"
        need=$(to_bytes "$DISK_SIZE")
        if [ "$DRY" != 1 ] && [ -n "$need" ]; then
            avail=$(df -B1 --output=avail "$dir" 2>/dev/null | tail -n 1 | tr -d ' ' || true)
            if [ -n "$avail" ] && [ "$avail" -lt "$need" ] 2>/dev/null; then
                die "pas assez de place dans $dir ($avail octets libres pour $need) : --tools-disk-size plus petit ou --tools-disk-path ailleurs"
            fi
        fi
        local tmp=$DISK_PATH.partial
        if [ "$DRY" = 1 ]; then
            plan "créer $DISK_PATH ($DISK_SIZE) via $tmp : fallocate, chmod 0600, mkfs.ext4 -q -m 0, puis mv (une image existante n'est jamais reformatée)"
        else
            rm -f -- "$tmp"
            if ! fallocate -l "$DISK_SIZE" "$tmp"; then
                rm -f -- "$tmp"
                die "fallocate a échoué pour $DISK_SIZE dans $dir (espace ? système de fichiers sans fallocate ?)"
            fi
            chmod 0600 "$tmp"
            if ! mkfs.ext4 -q -m 0 "$tmp"; then
                rm -f -- "$tmp"
                die "mkfs.ext4 a échoué"
            fi
            mv -- "$tmp" "$DISK_PATH"
            ok "image $DISK_PATH créée ($DISK_SIZE, ext4, 0600)"
        fi
    fi
    run chmod 0600 "$DISK_PATH"

    # 2. point de montage.
    if [ -d "$TOOLS_MNT" ]; then
        skip "dossier $TOOLS_MNT présent"
    else
        run install -d -m 0700 "$TOOLS_MNT"
        okr "dossier $TOOLS_MNT créé"
    fi

    # 3. fstab : une seule ligne, sauvegarde unique de l'original.
    local cur
    cur=$(fstab_entry_for "$TOOLS_MNT")
    if [ -n "$cur" ]; then
        if [ "$cur" = "$DISK_PATH" ]; then
            skip "/etc/fstab contient déjà l'entrée de $TOOLS_MNT"
        else
            warn "/etc/fstab monte déjà $TOOLS_MNT depuis '$cur' (pas $DISK_PATH) : entrée conservée telle quelle"
        fi
    else
        if [ "$DRY" = 1 ]; then
            plan "sauvegarder /etc/fstab, y ajouter (saut de ligne final garanti, validé par findmnt --verify, remplacement atomique) : $DISK_PATH $TOOLS_MNT ext4 loop,nodev,nosuid,nofail 0 2"
        else
            fstab_edit add "$DISK_PATH $TOOLS_MNT ext4 loop,nodev,nosuid,nofail 0 2" ||
                die "l'entrée fstab ajouterait des erreurs selon findmnt --verify : /etc/fstab inchangé"
            FSTAB_ADDED=1
            ok "entrée ajoutée à /etc/fstab (nofail : un démarrage sans l'image ne bloque pas la machine ; le service refusera de démarrer)"
        fi
    fi
    run systemctl daemon-reload

    # 4. montage.
    if [ "$DRY" = 1 ]; then
        plan "mount $TOOLS_MNT, puis chown neo-tools: et chmod 0$(tools_mnt_mode) sur le point de montage"
        return 0
    fi
    if ! mount "$TOOLS_MNT"; then
        mount_help
        if [ "$FSTAB_ADDED" = 1 ]; then fstab_restore || warn "restauration de $FSTAB impossible : copie dans $FSTAB_PRE"; fi
        die "montage de $TOOLS_MNT impossible"
    fi
    mountpoint -q "$TOOLS_MNT" || die "$TOOLS_MNT n'est pas monté malgré mount"
    ok "$TOOLS_MNT monté ($(findmnt -n -o SOURCE,SIZE "$TOOLS_MNT" 2>/dev/null || echo '?'))"
    fix_tools_mnt_perms
}

# Mode du point de montage des outils : `neo-tools 0700` (le démon unique est seul à y entrer), ou
# `neo-tools 0711` dès que des démons PAR PROFIL existent (un profil provisionné dans $PROFILES_DIR) ou
# sont demandés par cette exécution (--per-profile-tools, --provision-profile, --auto-provision).
# Pourquoi : l'utilisateur d'un profil doit pouvoir TRAVERSER le point de montage pour atteindre son
# dossier ($TOOLS_MNT/profiles/<nom>, 0700 à lui), sans pouvoir le LISTER ni rien y lire d'autre : lost+found,
# shared, workspaces et .ssh restent 0700 neo-tools, profiles reste root 0711. Avec 0700,
# neo-tools@<nom>.service échoue au démarrage (WorkingDirectory : « Permission denied ») et redémarre en
# boucle. Sans option, un `update` ne doit pas refermer ce mode tant qu'un profil est provisionné.
tools_mnt_mode() {
    if [ "$PER_PROFILE" = 1 ]; then
        echo 711
    elif [ -d "$PROFILES_DIR" ] && [ -n "$(ls -A "$PROFILES_DIR" 2>/dev/null)" ]; then
        echo 711
    else
        echo 700
    fi
}

# `check` ne connaît pas les options de l'installation. Un compte par agent et aucun agent encore créé : le
# mode est 0711 et $PROFILES_DIR est vide ; le drop-in posé à l'installation dit que ce 0711 est voulu.
tools_mnt_mode_ok() { # « propriétaire mode » relevé
    [ "$1" = "neo-tools $(tools_mnt_mode)" ] || { [ "$1" = "neo-tools 711" ] && [ -f "$STATE_MODE_DROPIN" ]; }
}

fix_tools_mnt_perms() {
    [ "$DRY" != 1 ] || return 0
    refuse_unsafe_dir "$TOOLS_MNT"
    local mode
    mode=$(tools_mnt_mode)
    if [ "$(stat -c '%U %a' "$TOOLS_MNT")" = "neo-tools $mode" ]; then
        skip "$TOOLS_MNT déjà neo-tools 0$mode"
    else
        chown -h neo-tools: "$TOOLS_MNT"
        chmod "0$mode" "$TOOLS_MNT"
        ok "$TOOLS_MNT : neo-tools 0$mode"
    fi
}

# ------------------------------------------------------------------- unités
UNITS_CHANGED=0

install_units() { # UNITÉ...
    local u src dst
    for u in "$@"; do
        src=${DEPLOY_DIR:-}/$u
        dst=$UNIT_DIR/$u
        [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
        if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
            skip "$u déjà à jour"
        else
            run install -m 0644 -o root -g root "$src" "$dst"
            UNITS_CHANGED=1
            okr "$u installé"
        fi
    done
}

step_units() {
    step "Unités systemd"
    # shellcheck disable=SC2086
    install_units $UNITS
    if [ -e "$PERSON_DROPIN" ]; then
        run rm -f -- "$PERSON_DROPIN"
        run rmdir "$PERSON_DROPIN_DIR" 2>/dev/null || true
        UNITS_CHANGED=1
        warn "le démon d'outils servait au compte d'une personne : il sert maintenant au serveur (compte neo) ; la commande neo passe par lui"
    fi
    step_template_units
    step_ui_update_units
    step_resolvers
    step_mcp_resolvers
    step_mcp_launchers
    step_tools_roots
    step_tools_network
    step_tools_namespaces
    step_template_dropins
    step_tools_state_mode
    step_per_profile
    step_agent_homes
    if [ "$UNITS_CHANGED" = 1 ]; then
        run systemctl daemon-reload
        okr "systemctl daemon-reload"
    else
        skip "aucune unité modifiée : pas de daemon-reload"
    fi
    step_ui_update
    if [ "$DRY" != 1 ] && have systemd-analyze; then
        if systemd-analyze verify "$UNIT_DIR/neo-tools.service" "$UNIT_DIR/neo-mcp.service" "$UNIT_DIR/neo.service" >/dev/null 2>&1; then
            ok "systemd-analyze verify : aucune erreur"
        else
            warn "systemd-analyze verify signale des problèmes : sudo systemd-analyze verify $UNIT_DIR/neo-tools.service $UNIT_DIR/neo-mcp.service"
        fi
    fi
}

# ------------------------------------------- le démon d'outils d'un poste (commande `tools`)
# Le même démon, les mêmes unités et le même disque borné que sur un serveur ; seul le socket change de
# propriétaire. ProtectHome=yes de l'unité cache tous les dossiers personnels aux commandes de l'agent.
person_dropin_content() { # COMPTE GROUPE
    printf '[Socket]\n'
    printf '# Écrit par deploy/install.sh tools : seul ce compte peut parler au démon.\n'
    printf 'SocketUser=%s\nSocketGroup=%s\n' "$1" "$2"
}

check_person() {
    local kept
    if [ -f "$UNIT_DIR/neo.service" ]; then
        die "le service complet de neo est installé ici : il a déjà son démon d'outils, et la commande neo s'en sert. Rien n'a été changé"
    fi
    kept=$(person_of_dropin)
    [ -n "$FOR_USER" ] || FOR_USER=${kept:-${SUDO_USER:-}}
    [ -n "$FOR_USER" ] || die "quel compte se servira des outils ? --for-user COMPTE"
    [[ $FOR_USER =~ ^[a-z_][a-z0-9_-]{0,31}$ && $FOR_USER != neo && $FOR_USER != neo-* && $FOR_USER != root ]] ||
        die "--for-user invalide : $FOR_USER (le compte d'une personne, pas root ni un compte de neo)"
    # Un espace de travail est à une personne : il ne passe pas en silence à une autre.
    if [ -n "$kept" ] && [ "$kept" != "$FOR_USER" ]; then
        die "le démon d'outils sert déjà au compte $kept sur cette machine : un seul compte à la fois. Pour en changer : sudo ./install.sh uninstall --purge, puis recommencer"
    fi
    [ "$DRY" = 1 ] || id "$FOR_USER" >/dev/null 2>&1 || die "compte inconnu : $FOR_USER"
}

step_person_units() {
    step "Unités systemd du démon d'outils"
    local want group
    install_units neo-tools.socket neo-tools.service
    group=$(id -gn "$FOR_USER" 2>/dev/null || printf '%s' "$FOR_USER")
    want=$(person_dropin_content "$FOR_USER" "$group")
    if [ -f "$PERSON_DROPIN" ] && [ "$(cat "$PERSON_DROPIN")" = "$want" ]; then
        skip "$PERSON_DROPIN déjà en place"
    elif [ "$DRY" = 1 ]; then
        plan "écrire $PERSON_DROPIN : SocketUser=$FOR_USER"
        UNITS_CHANGED=1
    else
        install -d -m 0755 -o root -g root "$PERSON_DROPIN_DIR"
        write_dropin "$PERSON_DROPIN" "$want" || die "écriture de $PERSON_DROPIN impossible"
        UNITS_CHANGED=1
        ok "socket réservé au compte $FOR_USER ($PERSON_DROPIN)"
    fi
    step_resolvers
    step_tools_roots
    step_tools_network
    step_tools_namespaces
    if [ "$UNITS_CHANGED" = 1 ]; then
        run systemctl daemon-reload
        okr "systemctl daemon-reload"
    fi
}

restart_person() {
    systemctl restart neo-tools.socket && systemctl try-restart neo-tools.service
}

step_person_start() {
    step "Démarrage du démon d'outils"
    if [ "$DRY" != 1 ] && systemctl is-active --quiet neo-tools.socket && [ "$BINS_CHANGED$UNITS_CHANGED" != 00 ]; then
        restart_person || {
            rollback_binaries
            restart_person || true
            unit_report neo-tools.service
            die "le démon d'outils ne redémarre pas"
        }
        ok "démon redémarré sur les nouveaux fichiers"
    fi
    enable_unit neo-tools.socket
}

person_checks() {
    step "Vérifications finales"
    if [ "$DRY" = 1 ]; then
        plan "$SOCK en srw------- $FOR_USER ; $TOOLS_MNT monté ; appel réel du démon par neo-toolprobe (compte $FOR_USER)"
        return 0
    fi
    local out rc=0
    if mountpoint -q "$TOOLS_MNT"; then ok "$TOOLS_MNT monté"; else bad "$TOOLS_MNT n'est pas monté : sudo mount $TOOLS_MNT"; fi
    if [ "$(stat -c '%A %U' "$SOCK" 2>/dev/null)" = "srw------- $FOR_USER" ]; then
        ok "$SOCK : au compte $FOR_USER seulement"
    else
        bad "$SOCK absent, ou pas au seul compte $FOR_USER"
    fi
    # Un appel réel, par le compte qui s'en servira.
    out=$(as_person "$INST_BIN/neo-toolprobe" --socket "$SOCK" --session deploy-kit-check --command 'echo neo-probe-ok' --timeout 10 2>&1) || rc=$?
    if [ "$(classify_probe "$rc" "$out")" = ok ]; then
        ok "le démon d'outils répond (appel shell_exec réel)"
    else
        bad "le démon d'outils ne répond pas (code $rc) : $(printf '%s' "$out" | head -n 3 | tr '\n' ' ')"
        unit_report neo-tools.service
    fi
    as_person "$INST_BIN/neo-toolprobe" --socket "$SOCK" --session deploy-kit-check --drop >/dev/null 2>&1 || true
}

# ------------------------------------- un démon d'outils par profil
# Unités modèles et commande de provisionnement : toujours installées, inertes tant qu'aucun profil n'est
# provisionné. Le profil `default` garde le démon unique (neo-tools.service).
step_template_units() {
    local u src dst
    for u in $TEMPLATE_UNITS; do
        src=${DEPLOY_DIR:-}/$u
        dst=$UNIT_DIR/$u
        [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
        if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
            skip "$u déjà à jour"
        else
            run install -m 0644 -o root -g root "$src" "$dst"
            UNITS_CHANGED=1
            okr "$u installé (modèle : un démon par profil)"
        fi
    done
    step_provisioner_service
    src=${DEPLOY_DIR:-}/$PROVISION_SRC
    dst=$INST_BIN/$PROVISION_DST
    [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
    if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
        skip "$dst déjà à jour"
    else
        # Jamais par-dessus un autre programme du même nom.
        if [ -e "$dst" ] && ! grep -qxF "$PROVISION_MARK" "$dst" 2>/dev/null; then
            die "$dst existe et n'est pas la commande de neo : non remplacé"
        fi
        run install -m 0755 -o root -g root "$src" "$dst"
        okr "$dst installé"
    fi
    src=${DEPLOY_DIR:-}/$HOMES_SRC
    dst=$INST_BIN/$HOMES_DST
    [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
    if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
        skip "$dst déjà à jour"
    else
        if [ -e "$dst" ] && ! grep -qxF "$HOMES_MARK" "$dst" 2>/dev/null; then
            die "$dst existe et n'est pas la commande de neo : non remplacé"
        fi
        run install -m 0755 -o root -g root "$src" "$dst"
        okr "$dst installé"
    fi
}

# Chaque agent a son démon. Le serveur écrit `profile_socket: null` dans un config.yaml neuf : seul un chemin compte.
has_agent_accounts() {
    [ -f "$STATE_DIR/config.yaml" ] \
        && as_neo grep -qE "^[[:space:]]+profile_socket:[[:space:]]*[\"']?/" "$STATE_DIR/config.yaml"
}

# Le dossier de partage : binaire et script toujours installés, inertes sans --share-folder ; le réglage est
# gardé et rafraîchi aux mises à jour.
step_share_folder() {
    local user=$SHARE_USER src=${DEPLOY_DIR:-}/$SHARE_SRC bsrc=$BIN_DIR/$SHARE_BIN dst=$INST_BIN/$SHARE_DST
    if [ "$DRY" = 1 ]; then
        plan "installer $INST_BIN/$SHARE_BIN et $dst (inertes sans --share-folder)"
    else
        if [ -f "$bsrc" ] && ! cmp -s "$bsrc" "$INST_BIN/$SHARE_BIN"; then
            elf_native "$bsrc" || die "$bsrc n'est pas un ELF $(uname -m) 64 bits"
            install_binary "$bsrc" "$INST_BIN/$SHARE_BIN"
            okr "$INST_BIN/$SHARE_BIN installé (root:root 0755)"
        fi
        if [ -f "$src" ]; then
            [ ! -e "$dst" ] || grep -qxF "$SHARE_MARK" "$dst" 2>/dev/null || die "$dst existe et n'est pas le nôtre"
            install -m 0755 -o root -g root "$src" "$dst"
        fi
    fi
    if [ "$SHARE_OFF" = 1 ]; then
        [ -f "$SHARE_MARKER" ] || return 0
        step "Dossier de partage"
        run "$dst" disable || die "retrait du dossier de partage impossible"
        UNITS_CHANGED=1
        return 0
    fi
    if [ -z "$user" ] && [ -f "$SHARE_MARKER" ]; then
        user=$(head -n 1 "$SHARE_MARKER")
    fi
    [ -n "$user" ] || return 0
    step "Dossier de partage"
    if [ "$DRY" = 1 ]; then
        plan "$dst enable $user (~/neo-share, prêté aux agents depuis l'interface)"
        return 0
    fi
    [ -x "$INST_BIN/$SHARE_BIN" ] || die "--share-folder demande $INST_BIN/$SHARE_BIN (archive sans ce binaire)"
    id neo-tools >/dev/null 2>&1 || die "neo-tools absent"
    has_agent_accounts \
        || die "--share-folder demande un compte par agent (le démon d'outils est encore unique)"
    "$dst" enable "$user" || die "dossier de partage refusé"
    # Les démons prennent le groupe et le montage à leur démarrage.
    systemctl try-restart neo-tools.service 'neo-tools@*.service' || warn "redémarrage des démons d'outils impossible"
    CHANGED_CONFIG=1
}

# Un compte par agent : les dossiers que le démon unique tenait passent à chacun, et config.yaml dit au
# serveur où sont les sockets. Ne fait rien une fois fait ; un prérequis manquant laisse le démon unique.
step_agent_accounts() {
    if [ "$SINGLE_DAEMON" = 1 ]; then
        run install -d -m 0755 "$(dirname "$SINGLE_MARKER")"
        run touch "$SINGLE_MARKER"
        return 0
    fi
    [ "$PER_PROFILE" = 1 ] || return 0
    step "Un compte par agent"
    if [ "$DRY" = 1 ]; then
        plan "arrêter neo et neo-tools, donner à chaque agent son compte et ses dossiers, compléter tools: de config.yaml"
        return 0
    fi
    rm -f -- "$SINGLE_MARKER"
    local cfg=$STATE_DIR/config.yaml cli=$INST_BIN/$CLI_REAL folders was_running=0 rc=0
    if has_agent_accounts; then
        skip "chaque agent a déjà son démon d'outils"
        return 0
    fi
    if [ ! -x "$cli" ] || [ ! -f "${DEPLOY_DIR:-}/$ACCOUNTS_SRC" ]; then
        warn "archive sans la CLI ou sans $ACCOUNTS_SRC : le démon d'outils reste unique"
        return 0
    fi
    if systemctl is-active --quiet neo.service; then was_running=1; fi
    systemctl stop neo.service neo-tools.socket neo-tools.service || die "arrêt de neo impossible"
    if folders=$(as_neo env NEO_HOME="$STATE_DIR" "$cli" db agent-folders); then
        printf '%s\n' "$folders" | bash "$DEPLOY_DIR/$ACCOUNTS_SRC" apply || rc=$?
    else
        rc=3
    fi
    systemctl start neo-tools.socket || true
    case $rc in
        0) CHANGED_CONFIG=1 ;;
        3) warn "le démon d'outils reste unique (voir ci-dessus)" ;;
        *) warn "reprise des dossiers des agents en échec : remis en place, le démon d'outils reste unique" ;;
    esac
    if [ "$was_running" = 1 ]; then
        systemctl start neo.service || warn "neo.service n'a pas redémarré : journalctl -u neo"
    fi
}

# Les dossiers des agents sous /home, lisibles par une personne. Rejoué à chaque mise à jour : le
# drop-in reprend la ligne ExecStart= de l'unité qui vient d'être installée.
step_agent_homes() {
    local user=$AGENT_HOMES
    if [ "$AGENT_HOMES_OFF" = 1 ]; then
        [ -f "$HOMES_MARKER" ] || return 0
        run "$INST_BIN/$HOMES_DST" disable || die "retrait des dossiers des agents impossible"
        UNITS_CHANGED=1
        return 0
    fi
    if [ -z "$user" ] && [ -f "$HOMES_MARKER" ]; then
        user=$(head -n 1 "$HOMES_MARKER")
    fi
    [ -n "$user" ] || return 0
    if [ "$DRY" = 1 ]; then
        plan "$INST_BIN/$HOMES_DST enable $user (/home/neo, lisible par $user)"
        return 0
    fi
    have bindfs || die "--agent-homes demande bindfs : sudo apt-get install bindfs"
    "$INST_BIN/$HOMES_DST" enable "$user" || die "dossiers des agents sous /home refusés"
    UNITS_CHANGED=1
}

# Le bouton « Installer » de l'interface web : la commande et ses unités, inertes tant que --ui-update ne les active pas.
step_ui_update_units() {
    local u src dst
    src=${DEPLOY_DIR:-}/neo-update.sh
    if [ "$DRY" != 1 ] && [ ! -f "$src" ]; then
        skip "pas de neo-update.sh (archive antérieure) : pas de mise à jour depuis l'interface"
        return 0
    fi
    for u in $UPDATE_UNITS; do
        src=${DEPLOY_DIR:-}/$u
        dst=$UNIT_DIR/$u
        [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
        if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
            skip "$u déjà à jour"
        else
            run install -m 0644 -o root -g root "$src" "$dst"
            UNITS_CHANGED=1
            okr "$u installé (inactif sans --ui-update)"
        fi
    done
    src=${DEPLOY_DIR:-}/neo-update.sh
    if [ -f "$UPDATE_DST" ] && cmp -s "$src" "$UPDATE_DST"; then
        skip "$UPDATE_DST déjà à jour"
    else
        # Remplacé d'un bloc : c'est peut-être lui qui nous lance.
        run install -d -m 0755 -o root -g root "$(dirname "$UPDATE_DST")"
        run install -m 0755 -o root -g root "$src" "$UPDATE_DST.new"
        run mv -f "$UPDATE_DST.new" "$UPDATE_DST"
        okr "$UPDATE_DST installé"
    fi
}

# Après daemon-reload.
step_ui_update() {
    case $UI_UPDATE in
        1)
            if [ "$DRY" != 1 ] && [ ! -x "$UPDATE_DST" ]; then die "--ui-update demande $UPDATE_DST (archive antérieure)"; fi
            run systemctl enable --now "$UPDATE_SOCKET_UNIT" || die "activation de $UPDATE_SOCKET_UNIT impossible"
            okr "mise à jour depuis l'interface web activée"
            ;;
        0)
            run systemctl disable --now "$UPDATE_SOCKET_UNIT" || die "désactivation de $UPDATE_SOCKET_UNIT impossible"
            okr "mise à jour depuis l'interface web désactivée"
            ;;
    esac
}

# Le service de provisionnement automatique : binaire (s'il est dans l'archive) et unités, inertes tant que
# `--auto-provision` ne les active pas.
step_provisioner_service() {
    local u src dst bsrc=$BIN_DIR/$PROVISIONER_BIN
    for u in $PROVISIONER_UNITS; do
        src=${DEPLOY_DIR:-}/$u
        dst=$UNIT_DIR/$u
        [ -f "$src" ] || [ "$DRY" = 1 ] || die "introuvable : $src"
        if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
            skip "$u déjà à jour"
        else
            run install -m 0644 -o root -g root "$src" "$dst"
            UNITS_CHANGED=1
            okr "$u installé (inactif sans --auto-provision)"
        fi
    done
    if [ -f "$bsrc" ]; then
        if [ "$DRY" != 1 ]; then
            elf_native "$bsrc" || die "$bsrc n'est pas un ELF $(uname -m) 64 bits"
        fi
        if [ -f "$INST_BIN/$PROVISIONER_BIN" ] && cmp -s "$bsrc" "$INST_BIN/$PROVISIONER_BIN"; then
            skip "$INST_BIN/$PROVISIONER_BIN déjà à jour"
        else
            install_binary "$bsrc" "$INST_BIN/$PROVISIONER_BIN"
            okr "$INST_BIN/$PROVISIONER_BIN installé (root:root 0755)"
        fi
    elif [ "$DRY" = 1 ]; then
        plan "installer $bsrc -> $INST_BIN/$PROVISIONER_BIN (root:root 0755) si présent dans l'archive"
    else
        skip "pas de binaire $PROVISIONER_BIN dans $BIN_DIR (archive antérieure) : provisionnement automatique indisponible"
    fi
}

# Les drop-ins de neo-tools.service (résolveurs, racines, réseau) s'appliquent aussi aux démons de
# profil : copiés tels quels dans neo-tools@.service.d, retirés quand l'original l'est. Sans le
# drop-in réseau, un plafond `deny` ou `allowlist` ferait REFUSER les appels des profils
# (RestrictNamespaces).
step_template_dropins() {
    local f changed=0
    for f in resolver.conf roots.conf network.conf isolation.conf; do
        local src=$MAGICDNS_DROPIN_DIR/$f dst=$TEMPLATE_DROPIN_DIR/$f
        if [ -f "$src" ]; then
            if [ -f "$dst" ] && cmp -s "$src" "$dst"; then
                continue
            fi
            if [ "$DRY" = 1 ]; then
                plan "copier $src vers $dst (démons d'outils par profil)"
            else
                run install -d -m 0755 -o root -g root "$TEMPLATE_DROPIN_DIR"
                refuse_unsafe_file "$dst"
                write_dropin "$dst" "$(cat "$src")" || die "écriture de $dst impossible"
            fi
            changed=1
        elif [ -e "$dst" ]; then
            run rm -f -- "$dst"
            changed=1
        fi
    done
    if [ "$changed" = 1 ]; then
        UNITS_CHANGED=1
        okr "drop-ins des démons de profil alignés sur ceux de neo-tools.service"
        run rmdir "$TEMPLATE_DROPIN_DIR" 2>/dev/null || true
    else
        skip "drop-ins des démons de profil à jour"
    fi
}

# neo-tools.service a StateDirectory=neo-tools et StateDirectoryMode=0700 : systemd remet donc le
# point de montage en 0700 à CHAQUE démarrage du démon unique, ce qui referme la traversée dont les
# utilisateurs des démons par profil ont besoin (tools_mnt_mode). Avec des démons par profil, un drop-in
# demande 0711 ; sans, il est retiré et l'unité d'origine (0700) s'applique.
step_tools_state_mode() {
    local want
    want=$'[Service]\n# Posé par install.sh : des démons par profil doivent traverser le point de montage (sans le lister).\nStateDirectoryMode=0711'
    if [ "$(tools_mnt_mode)" = 711 ]; then
        if [ -f "$STATE_MODE_DROPIN" ] && [ "$(cat "$STATE_MODE_DROPIN")" = "$want" ]; then
            skip "drop-in StateDirectoryMode=0711 à jour"
        elif [ "$DRY" = 1 ]; then
            plan "écrire $STATE_MODE_DROPIN (StateDirectoryMode=0711 : systemd ne referme plus $TOOLS_MNT en 0700 au démarrage de neo-tools.service)"
        else
            run install -d -m 0755 -o root -g root "$MAGICDNS_DROPIN_DIR"
            write_dropin "$STATE_MODE_DROPIN" "$want" || die "écriture de $STATE_MODE_DROPIN impossible"
            UNITS_CHANGED=1
            okr "$STATE_MODE_DROPIN : StateDirectoryMode=0711"
        fi
    elif [ -e "$STATE_MODE_DROPIN" ]; then
        run rm -f -- "$STATE_MODE_DROPIN"
        run rmdir "$MAGICDNS_DROPIN_DIR" 2>/dev/null || true
        UNITS_CHANGED=1
        okr "plus de démon par profil : $STATE_MODE_DROPIN retiré (0700)"
    else
        skip "StateDirectoryMode 0700 (unité d'origine)"
    fi
}

step_per_profile() {
    if [ "$PER_PROFILE" != 1 ]; then
        if [ -d "$PROFILES_DIR" ] && [ -n "$(ls -A "$PROFILES_DIR" 2>/dev/null)" ]; then
            skip "démons d'outils par profil déjà en place ($PROFILES_DIR), conservés"
        else
            skip "un seul démon d'outils pour tous les agents (--single-tools-daemon)"
        fi
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "créer $PROFILES_DIR (root, 0711), sur le disque borné $TOOLS_MNT"
    else
        mountpoint -q "$TOOLS_MNT" || die "$TOOLS_MNT n'est pas monté (disque borné des outils) : démons par profil refusés"
        refuse_unsafe_dir "$PROFILES_DIR"
        run install -d -m 0711 -o root -g root "$PROFILES_DIR"
        ok "$PROFILES_DIR prêt (root, 0711)"
    fi
    local p
    for p in "${PROVISION_PROFILES[@]}"; do
        if [ "$DRY" = 1 ]; then
            plan "$INST_BIN/$PROVISION_DST $p (utilisateur $PROFILE_USER_PREFIX$p, $PROFILES_DIR/$p, socket /run/neo-tools/$p.sock)"
        else
            # La commande vient d'être installée ci-dessus ; sinon l'archive est incomplète.
            [ -x "$INST_BIN/$PROVISION_DST" ] || die "$INST_BIN/$PROVISION_DST absent"
            "$INST_BIN/$PROVISION_DST" "$p" || die "provisionnement du profil $p refusé"
            ok "profil $p : démon d'outils provisionné"
        fi
    done
    if [ "$AUTO_PROVISION" = 1 ]; then
        if [ "$DRY" = 1 ]; then
            plan "systemctl enable --now $PROVISIONER_SOCKET_UNIT (service de provisionnement, root, socket 0600 neo)"
        else
            [ -x "$INST_BIN/$PROVISIONER_BIN" ] || die "--auto-provision demande $INST_BIN/$PROVISIONER_BIN (archive sans ce binaire)"
            run systemctl enable --now "$PROVISIONER_SOCKET_UNIT" || die "activation de $PROVISIONER_SOCKET_UNIT impossible"
            ok "service de provisionnement actif : $PROVISIONER_SOCK"
        fi
    fi
    info "Les dossiers de l'hôte (--tools-root) et leurs ACL restent ceux de l'utilisateur neo-tools : à étendre aux utilisateurs $PROFILE_USER_PREFIX* si un profil en a besoin."
}

# Plage refusée aux outils par IPAddressDeny= de deploy/neo-tools.service
# (copie de denied_range de scripts/diagnose-vps.sh : scripts/test-diagnose-dns.sh
# vérifie qu'elles répondent pareil, et que la liste correspond à l'unité).
denied_range() { # ADRESSE : nom de la plage, vide si aucune
    local a
    a=$(printf '%s' "${1%%%*}" | tr 'A-F' 'a-f')
    case $a in
        127.* | ::1) echo "127.0.0.0/8 ::1" ;;
        10.*) echo "10.0.0.0/8" ;;
        172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) echo "172.16.0.0/12" ;;
        192.168.*) echo "192.168.0.0/16" ;;
        169.254.*) echo "169.254.0.0/16" ;;
        100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].*) echo "100.64.0.0/10" ;;
        fd7a:115c:a1e0:*) echo "fd7a:115c:a1e0::/48 (tailnet)" ;;
        f[cd]*:*) echo "fc00::/7" ;;
        fe[89ab]*:*) echo "fe80::/10" ;;
    esac
}

# Un jeton de resolv.conf n'est utilisable que s'il est une adresse IPv4 en
# quatre octets décimaux ou une adresse IPv6 littérale : ni plage (« / »), ni
# nom, ni identifiant de zone (« % »), ni espace.
valid_ip() { # ADRESSE
    local a=$1 o
    case $a in */* | *%* | *" "* | "") return 1 ;; esac
    if [[ $a =~ ^([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})\.([0-9]{1,3})$ ]]; then
        for o in "${BASH_REMATCH[@]:1}"; do
            [[ $o =~ ^(0|[1-9][0-9]{0,2})$ ]] && [ "$o" -le 255 ] || return 1
        done
        return 0
    fi
    [[ $a =~ ^[0-9a-fA-F:]+(\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3})?$ ]] && [[ $a == *:*:* ]]
}

# Que faire d'un résolveur de resolv.conf (une classe) :
#   invalid   pas une adresse littérale : ignoré, jamais écrit dans un drop-in ;
#   loopback  127.0.0.0/8 (hors les deux stubs de systemd-resolved), ::1, adresses
#             IPv4 mappées, 0.0.0.0 : JAMAIS admis (une entrée IPAddressAllow= l'emporte
#             sur IPAddressDeny= : 127.0.0.1 donnerait aux outils le port du serveur,
#             outils T1) ; faire passer le DNS par le stub de systemd-resolved ;
#   stub      127.0.0.53 et 127.0.0.54, déjà admis par l'unité ;
#   auto      100.100.100.100 (MagicDNS), RFC 1918, fc00::/7 hors tailnet : peut
#             être admis par --allow-resolvers ;
#   confirm   tout autre adresse du tailnet (100.64.0.0/10, fd7a:115c:a1e0::/48 :
#             un autre nœud, jamais l'adresse Tailscale du VPS), 169.254.0.0/16
#             (métadonnées du cloud), fe80::/10 : confirmation interactive seulement ;
#   none      hors des plages refusées : rien à faire.
resolver_class() { # ADRESSE
    local a
    valid_ip "$1" || { echo invalid; return 0; }
    a=$(printf '%s' "$1" | tr 'A-F' 'a-f')
    case $a in
        127.0.0.53 | 127.0.0.54) echo stub ;;
        127.* | 0.* | ::1 | :: | 0:0:0:0:0:0:0:1 | ::ffff:* | 0:0:0:0:0:0:ffff:* | ::127.*) echo loopback ;;
        100.100.100.100) echo auto ;;
        10.* | 192.168.* | 172.1[6-9].* | 172.2[0-9].* | 172.3[01].*) echo auto ;;
        fd7a:115c:a1e0:*) echo confirm ;;
        f[cd]*:*) echo auto ;;
        100.6[4-9].* | 100.[7-9][0-9].* | 100.1[01][0-9].* | 100.12[0-7].*) echo confirm ;;
        169.254.* | fe[89ab]*:*) echo confirm ;;
        *) echo none ;;
    esac
}

# Résolveurs de FICHIER (resolv.conf) qui exigent une entrée IPAddressAllow= :
# dans une plage refusée, hors des stubs 127.0.0.53/.54 que l'unité admet.
resolvers_needing_allow() { # FICHIER
    local ns
    while read -r ns; do
        case $(resolver_class "$ns") in auto | confirm) printf '%s\n' "$ns" ;; esac
    done < <(awk '$1 == "nameserver" {print $2}' "$1" 2>/dev/null)
    return 0
}

# Contenu du drop-in pour ces résolveurs (un /32, ou /128, chacun).
resolver_dropin_content() { # ADRESSE...
    local ns
    printf '[Service]\n'
    for ns in "$@"; do
        case $ns in *:*) printf 'IPAddressAllow=%s/128\n' "${ns%%%*}" ;; *) printf 'IPAddressAllow=%s/32\n' "$ns" ;; esac
    done
}

# DNS des outils : le résolveur de /etc/resolv.conf doit être joignable, or
# l'unité refuse le tailnet (MagicDNS 100.100.100.100) et les plages privées
# (résolveur du fournisseur). Ouvrir un /32 est un CHOIX explicite (docs/administration/isolated-tools.md § 3).
step_resolvers() {
    local rc=${RESOLV_CONF:-/etc/resolv.conf} ns c
    local autos=() confirms=() allow=() refused=0
    while read -r ns; do
        [ -n "$ns" ] || continue
        c=$(resolver_class "$ns")
        case $c in
            invalid) warn "$rc : « $ns » n'est pas une adresse IP littérale : ignoré (jamais écrit dans un drop-in)" ;;
            loopback)
                warn "$rc : résolveur $ns, adresse de bouclage (ou ambiguë) autre que les stubs de systemd-resolved : JAMAIS admis aux outils (IPAddressAllow= l'emporterait sur IPAddressDeny= et leur donnerait le port du serveur, outils T1). Faire passer le DNS par systemd-resolved (stub 127.0.0.53)"
                refused=1
                ;;
            auto) autos+=("$ns") ;;
            confirm) confirms+=("$ns") ;;
        esac
    done < <(awk '$1 == "nameserver" {print $2}' "$rc" 2>/dev/null)
    if [ ${#autos[@]} -eq 0 ] && [ ${#confirms[@]} -eq 0 ]; then
        if [ -f "$RESOLVER_DROPIN" ] || [ -f "$MAGICDNS_DROPIN" ]; then
            skip "drop-in de résolveur présent ($RESOLVER_DROPIN) alors que $rc n'a plus de résolveur à ouvrir"
        elif [ "$refused" = 0 ]; then
            skip "résolveurs de $rc : aucun dans une plage refusée aux outils, rien à ouvrir"
        fi
        return 0
    fi
    for ns in ${autos[@]+"${autos[@]}"} ${confirms[@]+"${confirms[@]}"}; do
        info "$rc : résolveur $ns dans $(denied_range "$ns"), refusé aux outils : sans DNS pour eux."
    done
    # Résolveurs « auto » (MagicDNS, RFC 1918, ULA) : l'option ou une confirmation.
    if [ ${#autos[@]} -gt 0 ]; then
        if [ "$ALLOW_MAGICDNS" = 1 ] || ask_strict "Ouvrir ${autos[*]} aux outils (un /32 chacun) ?"; then
            allow+=("${autos[@]}")
        fi
    fi
    # Autre nœud du tailnet, lien local, métadonnées : jamais par l'option.
    for ns in ${confirms[@]+"${confirms[@]}"}; do
        case $ns in
            169.254.*) warn "169.254.0.0/16 contient le service de métadonnées du cloud (169.254.169.254) : l'ouvrir donne aux outils les identifiants de l'instance ; préférer un résolveur public ou le stub systemd-resolved" ;;
        esac
        if [ "$YES" = 1 ] || [ ! -t 0 ]; then
            warn "résolveur $ns : refusé en mode non interactif (--yes, --allow-resolvers ou sans terminal) : un autre nœud du tailnet, le lien local et les métadonnées exigent une confirmation interactive. Faire passer le DNS par systemd-resolved"
        elif ask_strict "Ouvrir quand même $ns aux outils (/32) ?"; then
            allow+=("$ns")
        fi
    done
    if [ ${#allow[@]} -eq 0 ]; then
        warn "DNS des outils non ouvert : ils ne résoudront aucun nom. Relancer avec --allow-resolvers (MagicDNS, réseaux privés), ou faire passer le DNS par systemd-resolved / un résolveur public (docs/administration/isolated-tools.md § 3)"
        return 0
    fi
    local want
    want=$(resolver_dropin_content "${allow[@]}")
    RESOLVER_WANT=$want
    if [ -f "$RESOLVER_DROPIN" ] && [ "$(cat "$RESOLVER_DROPIN")" = "$want" ] && [ ! -f "$MAGICDNS_DROPIN" ]; then
        skip "drop-in $RESOLVER_DROPIN déjà en place"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "écrire $RESOLVER_DROPIN : $(printf '%s' "$want" | tail -n +2 | tr '\n' ' ')"
    else
        install -d -m 0755 "$MAGICDNS_DROPIN_DIR"
        printf '%s\n' "$want" >"$RESOLVER_DROPIN"
        chmod 0644 "$RESOLVER_DROPIN"
        rm -f -- "$MAGICDNS_DROPIN" # remplacé par resolver.conf (même contenu, plus général)
        UNITS_CHANGED=1
        ok "drop-in $RESOLVER_DROPIN installé (${allow[*]} ouvert aux outils)"
    fi
}

# Écrit CONTENU dans FICHIER (dossier de root) de façon atomique : fichier
# temporaire du même dossier, 0644, puis mv. Une interruption ne laisse jamais
# un drop-in tronqué.
write_dropin() { # FICHIER CONTENU
    local tmp
    refuse_unsafe_file "$1"
    tmp=$(mktemp "$(dirname "$1")/.neo-dropin.XXXXXX") || return 1
    if printf '%s\n' "$2" >"$tmp" && chmod 0644 "$tmp" && mv -f -- "$tmp" "$1"; then
        return 0
    fi
    rm -f -- "$tmp"
    return 1
}

# Contenu d'un drop-in de résolveurs, s'il n'a QUE des lignes `[Service]` et
# `IPAddressAllow=<adresse>/32|/128` d'un résolveur admissible (ni bouclage, ni
# adresse invalide, ni plage) ; code 1 sinon (fichier retouché à la main).
resolver_dropin_valid() { # CONTENU
    local line a
    while IFS= read -r line; do
        case $line in
            '' | '[Service]') continue ;;
            IPAddressAllow=*/32 | IPAddressAllow=*/128)
                a=${line#IPAddressAllow=}
                a=${a%/*}
                case $(resolver_class "$a") in auto | confirm) ;; *) return 1 ;; esac
                ;;
            *) return 1 ;;
        esac
    done <<<"$1"
    return 0
}

# L'unité MCP reprend les IPAddressAllow= de résolveurs de l'unité des
# outils (même IPAddressDeny=, mêmes résolveurs admis). Le drop-in
# MCP est le MIROIR de celui des outils : copié s'il existe (ou vient d'être
# planifié), retiré s'il n'existe plus. Un réglage fait à la main par
# `systemctl edit neo-tools` (override.conf) n'est pas reporté : signalé.
step_mcp_resolvers() {
    local src="" want=""
    if [ -n "$RESOLVER_WANT" ]; then
        want=$RESOLVER_WANT
        src="drop-in planifié des outils"
    elif [ -f "$RESOLVER_DROPIN" ]; then
        refuse_unsafe_file "$RESOLVER_DROPIN"
        want=$(cat "$RESOLVER_DROPIN")
        src=$RESOLVER_DROPIN
    elif [ -f "$MAGICDNS_DROPIN" ]; then
        refuse_unsafe_file "$MAGICDNS_DROPIN"
        want=$(cat "$MAGICDNS_DROPIN")
        src=$MAGICDNS_DROPIN
    fi
    if [ -f "$MAGICDNS_DROPIN_DIR/override.conf" ] && grep -q '^IPAddressAllow=' "$MAGICDNS_DROPIN_DIR/override.conf" 2>/dev/null; then
        warn "$MAGICDNS_DROPIN_DIR/override.conf (systemctl edit neo-tools) admet des adresses : NON reporté à l'unité MCP ; si c'est un résolveur, le reporter à la main (sudo systemctl edit neo-mcp) ou passer par --allow-resolvers"
    fi
    if [ -z "$src" ]; then
        if [ -f "$MCP_RESOLVER_DROPIN" ]; then
            run rm -f -- "$MCP_RESOLVER_DROPIN"
            UNITS_CHANGED=1
            okr "drop-in $MCP_RESOLVER_DROPIN retiré (plus de drop-in de résolveur pour les outils)"
        else
            skip "unité MCP : aucun résolveur à reporter (pas de drop-in de résolveur des outils)"
        fi
        return 0
    fi
    if ! resolver_dropin_valid "$want"; then
        warn "$src contient autre chose que des IPAddressAllow= /32 de résolveurs : NON reporté à l'unité MCP (vérifier ce fichier, puis sudo systemctl edit neo-mcp)"
        return 0
    fi
    if [ -f "$MCP_RESOLVER_DROPIN" ] && [ "$(cat "$MCP_RESOLVER_DROPIN")" = "$want" ]; then
        skip "drop-in $MCP_RESOLVER_DROPIN déjà identique à celui des outils"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "écrire $MCP_RESOLVER_DROPIN (copie de $src) : $(printf '%s' "$want" | tail -n +2 | tr '\n' ' ')"
        return 0
    fi
    [ ! -L "$MCP_DROPIN_DIR" ] || die "$MCP_DROPIN_DIR est un lien symbolique : refus"
    install -d -m 0755 "$MCP_DROPIN_DIR"
    write_dropin "$MCP_RESOLVER_DROPIN" "$want" || die "écriture de $MCP_RESOLVER_DROPIN impossible"
    UNITS_CHANGED=1
    ok "drop-in $MCP_RESOLVER_DROPIN installé (mêmes résolveurs que les outils)"
}

# La ligne ExecStart= de deploy/neo-mcp.service suivie de --allow-launchers.
mcp_launchers_dropin_content() {
    local line
    line=$(sed -n 's/^ExecStart=//p' "${DEPLOY_DIR:-}/neo-mcp.service" 2>/dev/null | head -n 1)
    [ -n "$line" ] || line="/usr/local/bin/neo-toolrunner --mcp --socket $MCP_SOCK --mcp-state $MCP_DIR --max-live 2"
    printf '[Service]\nExecStart=\nExecStart=%s --allow-launchers\n' "$line"
}

# Lanceurs de paquets : refusés par défaut ; permis seulement par
# --mcp-allow-launchers. Sans l'option, un drop-in d'une installation
# précédente est gardé et signalé (jamais retiré sans le dire).
step_mcp_launchers() {
    local want f
    # Plusieurs drop-ins qui remettent ExecStart= à zéro : le dernier dans
    # l'ordre lexical gagne (override.conf après launchers.conf), l'autre est
    # perdu en silence (--allow-launchers ou --max-live).
    for f in "$MCP_DROPIN_DIR"/*.conf; do
        [ -f "$f" ] && [ "$f" != "$MCP_LAUNCHERS_DROPIN" ] || continue
        if grep -q '^ExecStart=' "$f" 2>/dev/null && { [ -f "$MCP_LAUNCHERS_DROPIN" ] || [ "$MCP_LAUNCHERS" = 1 ]; }; then
            warn "$f redéfinit aussi ExecStart= : avec $MCP_LAUNCHERS_DROPIN, un seul des deux s'applique (le dernier dans l'ordre lexical) ; réunir --max-live et --allow-launchers dans un seul drop-in"
        fi
    done
    if [ "$MCP_LAUNCHERS" != 1 ]; then
        if [ -f "$MCP_LAUNCHERS_DROPIN" ]; then
            warn "lanceurs MCP (npx, uvx, ...) PERMIS par $MCP_LAUNCHERS_DROPIN (installation précédente avec --mcp-allow-launchers) : sudo rm $MCP_LAUNCHERS_DROPIN && sudo systemctl daemon-reload && sudo systemctl restart neo-mcp.socket pour revenir au refus"
        else
            skip "lanceurs MCP refusés (défaut)"
        fi
        return 0
    fi
    want=$(mcp_launchers_dropin_content)
    warn "--mcp-allow-launchers : le démon MCP acceptera npx, uvx, pipx, bunx, pnpm, pnpx, qui téléchargent du code à chaque démarrage (chaîne d'approvisionnement, mémoire, délai) ; il faut aussi mcp.allow_launchers: true dans config.yaml (non modifié par ce script)"
    if [ -f "$MCP_LAUNCHERS_DROPIN" ] && [ "$(cat "$MCP_LAUNCHERS_DROPIN")" = "$want" ]; then
        skip "drop-in $MCP_LAUNCHERS_DROPIN déjà en place"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "écrire $MCP_LAUNCHERS_DROPIN : $(printf '%s' "$want" | tail -n +2 | tr '\n' ' ')"
        return 0
    fi
    [ ! -L "$MCP_DROPIN_DIR" ] || die "$MCP_DROPIN_DIR est un lien symbolique : refus"
    install -d -m 0755 "$MCP_DROPIN_DIR"
    write_dropin "$MCP_LAUNCHERS_DROPIN" "$want" || die "écriture de $MCP_LAUNCHERS_DROPIN impossible"
    UNITS_CHANGED=1
    ok "drop-in $MCP_LAUNCHERS_DROPIN installé (--allow-launchers)"
}

enable_unit() { # UNIT...
    local u
    for u in "$@"; do
        if [ "$DRY" = 1 ]; then
            plan "systemctl enable --now $u"
            continue
        fi
        if ! systemctl enable --now "$u"; then
            bad "démarrage de $u impossible"
            unit_report "$u"
            exit 1
        fi
        if ! systemctl is-active --quiet "$u"; then
            sleep 2
        fi
        if systemctl is-active --quiet "$u"; then
            ok "$u actif et activé au démarrage"
        else
            bad "$u n'est pas actif après enable --now"
            unit_report "$u"
            exit 1
        fi
    done
}

unit_report() { # UNIT : état et journal, vers la sortie d'erreur
    {
        printf '\n--- systemctl status %s ---\n' "$1"
        systemctl status --no-pager -n 0 "$1" || true
        printf '\n--- journalctl -u %s -n 20 ---\n' "$1"
        journalctl -u "$1" -n 20 --no-pager || true
        printf '\n'
    } >&2
}

# Redémarre les services dans l'ordre sûr : socket des outils (qui arrête le
# démon), démon s'il tournait, puis serveur. Renvoie 1 au premier échec.
restart_all() {
    if [ "$DRY" = 1 ]; then
        plan "systemctl enable ; restart neo-tools.socket ; try-restart neo-tools.service ; try-restart neo-tools@*.service ; restart neo-mcp.socket ; try-restart neo-mcp.service ; restart neo.service"
        return 0
    fi
    systemctl enable neo-tools.socket neo-mcp.socket neo.service >/dev/null 2>&1 || true
    systemctl restart neo-tools.socket || return 1
    systemctl try-restart neo-tools.service || return 1
    # Démons de profil : redémarrés seulement s'il y en a de chargés.
    systemctl try-restart 'neo-tools@*.service' >/dev/null 2>&1 || true
    systemctl restart neo-mcp.socket || return 1
    systemctl try-restart neo-mcp.service || return 1
    systemctl restart neo.service || return 1
    service_stable neo.service 3 2
}

# Un redémarrage ou une vérification a échoué après un remplacement de binaires :
# remet les anciens, relance, signale, et sort en erreur.
rollback_and_exit() { # MESSAGE
    bad "$1"
    if [ -n "$PREV_SAVED" ]; then
        info "retour arrière : binaires précédents restaurés"
        rollback_binaries
        if restart_all; then
            ok "services relancés sur les binaires précédents"
        else
            bad "les services ne repartent pas non plus avec les binaires précédents"
            unit_report neo.service
        fi
    fi
    unit_report neo-tools.service
    unit_report neo-mcp.service
    [ "${MIGRATED:-0}" = 0 ] || info "l'installation d'avant est intacte : sudo ./install.sh revert-migration la remet en service"
    exit 1
}

# Redémarrage du serveur après un changement de config.yaml ou de .env ; si le
# serveur ne tient pas, config.yaml est restauré.
restart_server_checked() {
    if systemctl restart neo.service && service_stable neo.service 3 2; then
        ok "neo redémarré et stable"
        return 0
    fi
    bad "neo ne démarre pas (ou plante en boucle) après le changement de configuration"
    unit_report neo.service
    if [ -n "$CONFIG_BACKUP" ] && restore_config; then
        if systemctl restart neo.service && service_stable neo.service 3 2; then
            ok "neo repart avec l'ancienne configuration"
        else
            bad "neo ne repart pas non plus avec l'ancienne configuration"
        fi
    fi
    exit 1
}

step_start() {
    step "Démarrage des services"
    # Le disque est monté avant le socket : un socket activé sans disque reste
    # connectable alors que le service refuse de démarrer (ExecStartPre).
    if [ "$DRY" != 1 ] && ! mountpoint -q "$TOOLS_MNT"; then
        die "$TOOLS_MNT n'est pas monté : neo-tools.service refuserait de démarrer (le socket resterait pourtant joignable). Voir l'étape disque."
    fi
    local was_running=0
    if [ "$DRY" != 1 ] && systemctl is-active --quiet neo.service; then was_running=1; fi
    enable_unit neo-tools.socket
    enable_unit neo-mcp.socket
    if [ "$ENGINE" = 1 ]; then
        enable_unit neo-engine.socket
    elif [ "$DRY" != 1 ] && systemctl is-enabled --quiet neo-engine.socket 2>/dev/null; then
        # Already on (an earlier --engine): kept, and restarted onto the new binary.
        systemctl try-restart neo-engine.socket neo-engine.service >/dev/null 2>&1 || true
    fi
    enable_unit neo.service
    # Réinstallation sur une machine déjà en service : appliquer les nouveaux
    # binaires et unités, sinon les vérifications valideraient les anciens processus.
    if [ "$was_running" = 1 ] && { [ "$BINS_CHANGED" = 1 ] || [ "$UNITS_CHANGED" = 1 ]; }; then
        info "binaires ou unités modifiés sur un service déjà actif : redémarrage"
        restart_all || rollback_and_exit "redémarrage impossible après le remplacement des binaires ou des unités"
        ok "services redémarrés sur les nouveaux fichiers"
    fi
}

# ------------------------------------------------------------ lecture config
# Valeur d'une clé imbriquée de config.yaml (ex. llm.api_key_env), indentation
# de 2 espaces telle que l'écrit le serveur. Vide si absente.
cfg_get() { # FICHIER CLE.POINTÉE
    local content
    content=$(neo_cat "$1") || return 0
    [ -n "$content" ] || return 0
    printf '%s\n' "$content" | awk -v keys="$2" '
        BEGIN { n = split(keys, K, ".") }
        /^[[:space:]]*(#|$)/ { next }
        {
            match($0, /^ */); ind = RLENGTH
            line = substr($0, ind + 1)
            if (line !~ /^[A-Za-z0-9_-]+:/) next
            key = line; sub(/:.*/, "", key)
            val = line; sub(/^[^:]*:[[:space:]]*/, "", val)
            sub(/[[:space:]]+#.*$/, "", val)
            d = int(ind / 2) + 1
            path[d] = key
            if (d == n) {
                good = 1
                for (i = 1; i <= n; i++) if (path[i] != K[i]) good = 0
                if (good) { gsub(/^["\047]|["\047]$/, "", val); print val; exit }
            }
        }'
}

env_name_or() { # NOM_LU DEFAUT
    case $1 in
        '' | [!A-Za-z_]* | *[!A-Za-z0-9_]*) printf '%s' "$2" ;;
        *) printf '%s' "$1" ;;
    esac
}

# --------------------------------------------------------- premier lancement
wait_config() {
    local i
    for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
        [ -f "$STATE_DIR/config.yaml" ] && return 0
        sleep 1
    done
    return 1
}

step_first_launch() {
    step "Premier lancement : config.yaml par défaut"
    if [ "$DRY" = 1 ]; then
        plan "attendre jusqu'à 15 s que neo-server écrive $STATE_DIR/config.yaml"
        return 0
    fi
    if [ -f "$STATE_DIR/config.yaml" ]; then
        skip "$STATE_DIR/config.yaml existe déjà"
        return 0
    fi
    if wait_config; then
        ok "config.yaml écrit par le serveur"
    else
        bad "$STATE_DIR/config.yaml n'est pas apparu : le serveur ne s'est pas lancé correctement"
        unit_report neo.service
        exit 1
    fi
}

# --------------------------------------------------------------------- .env
ENV_FILE=$STATE_DIR/.env

env_has() { # NOM : valeur non vide présente dans .env (lu par neo)
    local c
    c=$(neo_cat "$ENV_FILE") || true
    grep -q "^$1=." <<<"$c"
}

env_get() { # NOM : valeur (à n'utiliser que dans une substitution, jamais affichée)
    local c
    c=$(neo_cat "$ENV_FILE") || true
    sed -n "s/^$1=//p" <<<"$c" | tail -n 1
}

# Remplace NOM dans .env. La valeur est passée par la variable VALUE, jamais en
# argument d'une commande ; printf est un builtin.
# Programme exécuté PAR neo (sh) : le fichier est recréé dans son dossier puis
# renommé (le rename remplace un éventuel lien au lieu de le suivre). La valeur
# arrive sur l'entrée standard : jamais sur une ligne de commande.
ENV_SET_SH='umask 077
dir=$1; name=$2
IFS= read -r value || exit 1
tmp=$(mktemp "$dir/.env.XXXXXX") || exit 1
if [ -f "$dir/.env" ] && [ ! -L "$dir/.env" ]; then grep -v "^$name=" "$dir/.env" >"$tmp" || true; fi
printf "%s=%s\n" "$name" "$value" >>"$tmp" || { rm -f "$tmp"; exit 1; }
chmod 0600 "$tmp" && mv -f "$tmp" "$dir/.env" || { rm -f "$tmp"; exit 1; }'

env_set() { # NOM  (valeur dans $SECRET_VALUE)
    local name=$1
    case $SECRET_VALUE in
        *[[:space:]\"\'\#\\]* | '') die "la valeur de $name contient des espaces, des guillemets, # ou \\ : refusée (le serveur la lirait de travers)" ;;
    esac
    refuse_unsafe_file "$ENV_FILE"
    printf '%s\n' "$SECRET_VALUE" | as_neo sh -c "$ENV_SET_SH" sh "$STATE_DIR" "$name" ||
        die "écriture de $name dans .env impossible"
}

SECRET_VALUE=""
SECRETS_CHANGED=0

# acquire_secret NOM_VARIABLE_ENV_SERVEUR VARIABLE_ENV_INSTALL LIBELLE OPTIONNEL
acquire_secret() {
    local name=$1 src=$2 label=$3 optional=$4 given=""
    SECRET_VALUE=""
    local holder=_VAL_$src
    given=${!holder:-}
    unset "$holder" 2>/dev/null || true
    if [ -n "$given" ]; then
        SECRET_VALUE=$given
        given=""
        if env_has "$name" && [ "$(env_get "$name")" = "$SECRET_VALUE" ]; then
            skip "$name : valeur de $src identique à celle de .env"
            SECRET_VALUE=""
            return 0
        fi
        env_set "$name"
        SECRET_VALUE=""
        SECRETS_CHANGED=1
        ok "$name enregistré dans .env (depuis $src)"
        return 0
    fi
    if env_has "$name"; then
        if interactive && ask_strict "$label ($name) existe déjà dans .env. Le remplacer ?"; then
            :
        else
            skip "$name déjà présent dans .env : conservé"
            return 0
        fi
    elif ! interactive; then
        if [ "$optional" = 1 ]; then
            skip "$name absent de .env (optionnel ; $src non fourni)"
        else
            warn "$name absent de .env et $src non fourni : le serveur ne pourra pas appeler le LLM. Relancer avec $src dans l'environnement, ou renseigner .env"
        fi
        return 0
    fi
    local v=""
    if [ "$optional" = 1 ]; then
        read -r -s -p "$label ($name), Entrée pour passer : " v </dev/tty || v=""
    else
        read -r -s -p "$label ($name) : " v </dev/tty || v=""
    fi
    printf '\n'
    if [ -z "$v" ]; then
        if env_has "$name"; then
            skip "$name conservé"
        elif [ "$optional" = 1 ]; then
            skip "$name non renseigné (optionnel)"
        else
            warn "$name non renseigné : le serveur ne pourra pas appeler le LLM"
        fi
        return 0
    fi
    SECRET_VALUE=$v
    v=""
    env_set "$name"
    SECRET_VALUE=""
    SECRETS_CHANGED=1
    ok "$name enregistré dans .env"
}

step_secrets() {
    step "Secrets ($ENV_FILE, neo, 0600)"
    if [ "$DRY" = 1 ]; then
        local who="variables NEO_LLM_KEY / NEO_TAVILY_KEY, ou saisie sans écho"
        plan "créer $ENV_FILE (neo:neo, 0600, par l'utilisateur neo) si absent ; clé LLM (variable llm.api_key_env, défaut OPEN_ROUTER_KEY) et clé Tavily (TAVILY_API_KEY, optionnelle) : $who ; valeurs existantes conservées"
        return 0
    fi
    refuse_unsafe_dir "$STATE_DIR"
    refuse_unsafe_file "$ENV_FILE"
    local cfg=$STATE_DIR/config.yaml llm_name tavily_name
    refuse_unsafe_file "$cfg"
    llm_name=$(env_name_or "$(cfg_get "$cfg" llm.api_key_env)" OPEN_ROUTER_KEY)
    tavily_name=$(env_name_or "$(cfg_get "$cfg" web.search.api_key_env)" TAVILY_API_KEY)
    if [ ! -e "$ENV_FILE" ]; then
        as_neo sh -c 'umask 077; : >"$1"' sh "$ENV_FILE" || die "création de $ENV_FILE impossible"
        ok "$ENV_FILE créé (par neo)"
    fi
    as_neo chmod 0600 "$ENV_FILE"
    acquire_secret "$llm_name" NEO_LLM_KEY "Clé API du LLM" 0
    acquire_secret "$tavily_name" NEO_TAVILY_KEY "Clé API Tavily (recherche web)" 1
    refuse_unsafe_file "$ENV_FILE"
    if [ "$(stat -c '%U:%G %a' "$ENV_FILE")" = "neo:neo 600" ]; then
        ok "$ENV_FILE : neo:neo 0600"
    else
        bad "$ENV_FILE : propriétaire ou mode inattendu"
    fi
}

# ------------------------------------------------------------ config.yaml
# Modifie seulement auth.allowed_logins et tools.enabled. Codes de sortie du
# programme Python : 0 modifié, 10 déjà bon, 20 forme non reconnue (rien écrit).
patch_config_py() {
    (cd / && as_neo python3 -I - "$@" <<'PY'
import json, os, re, stat, sys

path, login, backup = sys.argv[1], sys.argv[2], sys.argv[3]


def manual(why):
    sys.stderr.write(why + "\n")
    return 20


def stop(why):
    raise SystemExit(manual(why))


def indent(s):
    return len(s) - len(s.lstrip(" "))


def blank(s):
    t = s.strip()
    return t == "" or t.startswith("#")


def read_regular(p):
    try:
        fd = os.open(p, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError as e:
        stop("lecture impossible (%s)" % e.strerror)
    with os.fdopen(fd, "rb") as f:
        if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
            stop("pas un fichier ordinaire")
        return f.read()


TOKEN = re.compile(
    r"""\s*("(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[^,\[\]{}"'#]+?)\s*(?=,|$)"""
)


def parse_flow(val):
    """Jetons bruts d'une liste en ligne `[a, "b,c"]`, ou None si non reconnue."""
    inner = val[1:-1]
    if inner.strip() == "":
        return []
    toks, pos = [], 0
    while pos < len(inner):
        m = TOKEN.match(inner, pos)
        if not m:
            return None
        toks.append(m.group(1))
        pos = m.end()
        if pos < len(inner):
            if inner[pos] != ",":
                return None
            pos += 1
    return toks


def unquote(tok):
    tok = tok.strip()
    if tok.startswith('"'):
        try:
            return json.loads(tok)
        except ValueError:
            stop("jeton illisible : " + tok)
    if tok.startswith("'"):
        return tok[1:-1].replace("''", "'")
    return tok


QUOTED = re.compile(r"""^("(?:[^"\\]|\\.)*"|'(?:[^']|'')*')\s*(#.*)?$""")


def item_value(line):
    rest = re.sub(r"^\s*-\s*", "", line)
    if rest[:1] in "\"'":
        m = QUOTED.match(rest)
        if not m:
            stop("élément de liste illisible : " + line.strip())
        return unquote(m.group(1))
    return re.sub(r"\s+#.*$", "", rest).strip()


def quote(v):
    if re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.@+-]*", v) and not re.fullmatch(
        r"(?i)(true|false|null|yes|no|on|off|y|n|[0-9.+-]+)", v
    ):
        return v
    return json.dumps(v)


def block(lines, name):
    """(ligne `name:`, fin exclue, indentation des enfants) ou None."""
    found = [i for i, s in enumerate(lines) if re.match(r"^" + re.escape(name) + r":", s)]
    if len(found) > 1:
        stop("clé de premier niveau en double : " + name)
    if not found:
        return None
    i = found[0]
    rest = lines[i].split(":", 1)[1].strip()
    if rest and not rest.startswith("#"):
        stop("`%s:` n'est pas un bloc (forme en ligne)" % name)
    end = len(lines)
    for j in range(i + 1, len(lines)):
        if not blank(lines[j]) and indent(lines[j]) == 0:
            end = j
            break
    while end > i + 1 and blank(lines[end - 1]):
        end -= 1
    child = 2
    for j in range(i + 1, end):
        if not blank(lines[j]):
            child = indent(lines[j])
            break
    return i, end, child


def child_key(lines, i, end, child, key):
    hits = [
        j
        for j in range(i + 1, end)
        if indent(lines[j]) == child and re.match(re.escape(key) + r":", lines[j].strip())
    ]
    if len(hits) > 1:
        stop("clé en double : " + key)
    return hits[0] if hits else None


def logins_of(lines):
    """Logins actuels (liste) ou None si le bloc est absent."""
    b = block(lines, "auth")
    if b is None:
        return None
    i, end, child = b
    key = child_key(lines, i, end, child, "allowed_logins")
    if key is None:
        return []
    val = lines[key].split(":", 1)[1].strip()
    if val.startswith("#"):
        val = ""
    if val == "":
        out, k = [], key + 1
        while k < end and re.match(r"^\s*-(\s|$)", lines[k]):
            out.append(item_value(lines[k]))
            k += 1
        return out
    if val.startswith("[") and val.endswith("]"):
        toks = parse_flow(val)
        if toks is None:
            stop("auth.allowed_logins : liste en ligne non reconnue")
        return [unquote(t) for t in toks]
    stop("auth.allowed_logins : forme non reconnue")


def enabled_of(lines):
    b = block(lines, "tools")
    if b is None:
        return None
    i, end, child = b
    key = child_key(lines, i, end, child, "enabled")
    if key is None:
        return None
    m = re.match(r"^\s*enabled:\s*([^\s#]+)", lines[key])
    return m.group(1) if m else stop("tools.enabled : forme non reconnue")


def append_lines(lines, new):
    while lines and lines[-1] == "":
        lines.pop()
    lines.extend(new)
    lines.append("")


def patch(lines):
    changed = False
    if login:
        b = block(lines, "auth")
        if b is None:
            append_lines(lines, ["auth:", "  allowed_logins:", "  - " + quote(login)])
            changed = True
        else:
            i, end, child = b
            key = child_key(lines, i, end, child, "allowed_logins")
            present = logins_of(lines) or []
            if login in present:
                pass
            elif key is None:
                lines.insert(i + 1, " " * child + "allowed_logins: [" + quote(login) + "]")
                changed = True
            else:
                val = lines[key].split(":", 1)[1].strip()
                if val.startswith("#") or val == "":
                    last = key
                    while last + 1 < end and re.match(r"^\s*-(\s|$)", lines[last + 1]):
                        last += 1
                    ind = indent(lines[last]) if last != key else child
                    lines.insert(last + 1, " " * ind + "- " + quote(login))
                else:  # liste en ligne : texte existant conservé tel quel
                    head = lines[key].rstrip()
                    sep = ", " if parse_flow(val) else ""
                    lines[key] = head[:-1].rstrip() + sep + quote(login) + "]"
                changed = True
    b = block(lines, "tools")
    if b is None:
        append_lines(lines, ["tools:", "  enabled: true"])
        changed = True
    else:
        i, end, child = b
        key = child_key(lines, i, end, child, "enabled")
        if key is None:
            lines.insert(i + 1, " " * child + "enabled: true")
            changed = True
        else:
            m = re.match(r"^(\s*enabled:\s*)([^\s#]+)(.*)$", lines[key])
            if not m:
                stop("tools.enabled : forme non reconnue")
            if m.group(2) != "true":
                lines[key] = m.group(1) + "true" + m.group(3)
                changed = True
    return changed


raw = read_regular(path)
try:
    text = raw.decode("utf-8")
except UnicodeDecodeError:
    stop("config.yaml n'est pas de l'UTF-8")
if "\r" in text:
    stop("fins de ligne CRLF : fichier non modifié")
if re.search(r"^ *\t", text, re.M):
    stop("indentation par tabulations : fichier non modifié")

lines = text.split("\n")
# Rejette les doublons de clés de premier niveau avant de conclure « conforme ».
tops = [m.group(1) for m in (re.match(r"^([^\s#][^:]*):", s) for s in lines) if m]
dups = sorted({k for k in tops if tops.count(k) > 1})
if dups:
    stop("clé de premier niveau en double : " + ", ".join(dups))
before_logins = logins_of(lines) or []

new = list(lines)
if not patch(new):
    sys.exit(10)

# Validation de forme du résultat.
after = logins_of(new)
if enabled_of(new) != "true" or (login and (after is None or login not in after)):
    stop("validation : résultat inattendu, fichier non modifié")
if any(x not in (after or []) for x in before_logins):
    stop("validation : un login existant a changé, fichier non modifié")
newtext = "\n".join(new)
try:
    import yaml
except ImportError:
    yaml = None
if yaml is not None:
    try:
        old_doc = yaml.safe_load(text) or {}
        new_doc = yaml.safe_load(newtext) or {}
    except Exception as e:  # noqa: BLE001
        stop("validation YAML : %s" % e)
    for k, v in old_doc.items():
        if k in ("auth", "tools"):
            continue
        if new_doc.get(k) != v:
            stop("validation YAML : la clé %s a changé" % k)
    if new_doc.get("tools", {}).get("enabled") is not True:
        stop("validation YAML : tools.enabled n'est pas vrai")
    olds = [str(x) for x in ((old_doc.get("auth") or {}).get("allowed_logins") or [])]
    news = [str(x) for x in ((new_doc.get("auth") or {}).get("allowed_logins") or [])]
    if any(x not in news for x in olds) or (login and login not in news):
        stop("validation YAML : allowed_logins inattendu")

# Écritures : fichiers neufs (O_EXCL, O_NOFOLLOW), puis remplacement atomique.
flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
tmp = os.path.join(os.path.dirname(os.path.abspath(path)), ".config.yaml.new-%d" % os.getpid())
try:
    for target, data in ((backup, raw), (tmp, newtext.encode("utf-8"))):
        fd = os.open(target, flags, 0o600)
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
    os.replace(tmp, path)
except OSError as e:
    try:
        os.unlink(tmp)
    except OSError:
        pass
    stop("écriture impossible : %s" % e)
sys.exit(0)
PY
    )
}

manual_config_help() {
    cat <<EOF
            À ajouter à la main dans $STATE_DIR/config.yaml (puis : sudo systemctl restart neo) :
                auth:
                  allowed_logins: [${TS_LOGIN:-votre-login-tailscale}]
                tools:
                  enabled: true
EOF
}

# Vrai si auth.allowed_logins contient au moins un login.
logins_present() { # FICHIER
    local v c
    v=$(cfg_get "$1" auth.allowed_logins)
    case $v in
        '[]') return 1 ;;
        '')
            c=$(neo_cat "$1") || return 1
            printf '%s\n' "$c" | awk '/^auth:/ { f = 1; next } f && /^[^ #]/ { f = 0 } f && /^[[:space:]]*-/ { n++ } END { exit (n > 0 ? 0 : 1) }'
            ;;
        *) return 0 ;;
    esac
}

CONFIG_BACKUP=""

step_config() {
    step "Configuration ($STATE_DIR/config.yaml)"
    if [ -z "$TS_LOGIN" ] && interactive; then
        read -r -p "Login Tailscale à autoriser (ex. prenom@example.com), Entrée pour passer : " TS_LOGIN </dev/tty || TS_LOGIN=""
        case $TS_LOGIN in
            *[[:space:]\'\"\#\\]*)
                warn "login refusé (caractères interdits) : ignoré"
                TS_LOGIN=""
                ;;
        esac
    fi
    if [ "$DRY" = 1 ]; then
        plan "sauvegarder config.yaml (config.yaml.bak-DATE, par neo) puis ajouter, sans rien reformater : auth.allowed_logins += '${TS_LOGIN:-<--tailscale-login>}' ; tools.enabled: true ; validation, remplacement atomique par neo, retour arrière si le serveur ne démarre plus"
        return 0
    fi
    local cfg=$STATE_DIR/config.yaml
    refuse_unsafe_dir "$STATE_DIR"
    refuse_unsafe_file "$cfg"
    [ -f "$cfg" ] || die "$cfg absent"
    if [ -z "$TS_LOGIN" ]; then
        if logins_present "$cfg"; then
            skip "auth.allowed_logins contient déjà un login (--tailscale-login pour en ajouter un)"
        else
            warn "auth.allowed_logins est vide ou non vérifié : tout le monde est refusé tant qu'aucun login n'est ajouté (--tailscale-login NOM)"
        fi
    fi
    if ! have python3; then
        warn "python3 absent : config.yaml non modifié"
        manual_config_help
        return 0
    fi
    local backup rc=0
    backup=$cfg.bak-$(date +%Y%m%d%H%M%S)-$$
    refuse_unsafe_file "$backup"
    patch_config_py "$cfg" "${TS_LOGIN:-}" "$backup" || rc=$?
    case $rc in
        0)
            CHANGED_CONFIG=1
            CONFIG_BACKUP=$backup
            ok "config.yaml mis à jour (sauvegarde : $backup)"
            ;;
        10) skip "config.yaml déjà conforme (auth.allowed_logins, tools.enabled: true)" ;;
        *)
            warn "config.yaml n'a pas été modifié (forme non reconnue ou échec, voir ci-dessus)"
            manual_config_help
            ;;
    esac
}

# ------------------------------------------------- tools.credentials (cli_run)
# Insère deploy/cli-credentials.yaml sous `tools:` quand `credentials` est absent. Codes de sortie :
# 0 modifié, 10 déjà déclaré (rien écrit), 20 forme non reconnue (rien écrit).
patch_credentials_py() { # CONFIG FRAGMENT SAUVEGARDE
    (cd / && as_neo python3 -I - "$@" <<'PY'
import os, re, stat, sys

path, fragment, backup = sys.argv[1], sys.argv[2], sys.argv[3]


def stop(why):
    sys.stderr.write(why + "\n")
    raise SystemExit(20)


def indent(s):
    return len(s) - len(s.lstrip(" "))


def blank(s):
    t = s.strip()
    return t == "" or t.startswith("#")


try:
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
except OSError as e:
    stop("lecture impossible (%s)" % e.strerror)
with os.fdopen(fd, "rb") as f:
    if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
        stop("pas un fichier ordinaire")
    raw = f.read()
try:
    text = raw.decode("utf-8")
except UnicodeDecodeError:
    stop("config.yaml n'est pas de l'UTF-8")
if "\r" in text or re.search(r"^ *\t", text, re.M):
    stop("CRLF ou tabulations : fichier non modifié")

lines = text.split("\n")
tops = [m.group(1) for m in (re.match(r"^([^\s#][^:]*):", s) for s in lines) if m]
if len(tops) != len(set(tops)):
    stop("clé de premier niveau en double")
frag = [l for l in fragment.split("\n") if l.strip() != "" and not l.startswith("#")]
if not frag or not frag[0].startswith("credentials:"):
    stop("fragment inattendu")

found = [i for i, s in enumerate(lines) if re.match(r"^tools:", s)]
if not found:
    while lines and lines[-1] == "":
        lines.pop()
    lines += ["tools:"] + ["  " + l for l in frag] + [""]
else:
    i = found[0]
    rest = lines[i].split(":", 1)[1].strip()
    if rest and not rest.startswith("#"):
        stop("`tools:` n'est pas un bloc (forme en ligne)")
    end = len(lines)
    for j in range(i + 1, len(lines)):
        if not blank(lines[j]) and indent(lines[j]) == 0:
            end = j
            break
    child = 2
    for j in range(i + 1, end):
        if not blank(lines[j]):
            child = indent(lines[j])
            break
    for j in range(i + 1, end):
        if indent(lines[j]) == child and re.match(r"credentials\s*:", lines[j].strip()):
            sys.exit(10)
    pad = " " * child
    lines[i + 1:i + 1] = [pad + l for l in frag]
newtext = "\n".join(lines)
try:
    import yaml
except ImportError:
    yaml = None
if yaml is not None:
    try:
        old, new = yaml.safe_load(text) or {}, yaml.safe_load(newtext) or {}
    except Exception as e:  # noqa: BLE001
        stop("validation YAML : %s" % e)
    cred = (new.get("tools") or {}).get("credentials")
    if not isinstance(cred, dict) or sorted(cred) != ["git", "github"]:
        stop("validation YAML : tools.credentials inattendu")
    for k, v in old.items():
        if k != "tools" and new.get(k) != v:
            stop("validation YAML : la clé %s a changé" % k)
    ot = dict(old.get("tools") or {})
    nt = dict(new.get("tools") or {})
    nt.pop("credentials", None)
    if ot != nt:
        stop("validation YAML : le reste de tools a changé")

flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
tmp = os.path.join(os.path.dirname(os.path.abspath(path)), ".config.yaml.new-%d" % os.getpid())
try:
    for target, data in ((backup, raw), (tmp, newtext.encode("utf-8"))):
        fd = os.open(target, flags, 0o600)
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
    os.replace(tmp, path)
except OSError as e:
    try:
        os.unlink(tmp)
    except OSError:
        pass
    stop("écriture impossible : %s" % e)
sys.exit(0)
PY
    )
}

step_cli_credentials() {
    step "Commandes à identifiants de cli_run (tools.credentials : gh, git)"
    if [ "$CLI_CRED" != 1 ]; then
        skip "--no-cli-credentials : config.yaml non touché"
        return 0
    fi
    local frag_file=${DEPLOY_DIR:+$DEPLOY_DIR/cli-credentials.yaml}
    if [ -z "$frag_file" ] || [ ! -f "$frag_file" ]; then
        warn "deploy/cli-credentials.yaml introuvable : tools.credentials non injecté"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "si tools.credentials est absent de config.yaml : sauvegarde, insertion de deploy/cli-credentials.yaml (GH_REPO=$CLI_REPO), retour arrière si le serveur ne démarre plus ; sinon rien"
        return 0
    fi
    local cfg=$STATE_DIR/config.yaml
    refuse_unsafe_dir "$STATE_DIR"
    refuse_unsafe_file "$cfg"
    [ -f "$cfg" ] || { warn "$cfg absent : tools.credentials non injecté"; return 0; }
    have python3 || { warn "python3 absent : tools.credentials non injecté (voir $frag_file)"; return 0; }
    local fragment backup rc=0
    fragment=$(sed "s#OWNER/REPO#$CLI_REPO#" "$frag_file")
    backup=$cfg.bak-$(date +%Y%m%d%H%M%S)-$$-cli
    refuse_unsafe_file "$backup"
    patch_credentials_py "$cfg" "$fragment" "$backup" || rc=$?
    case $rc in
        0)
            CHANGED_CONFIG=1
            CONFIG_BACKUP=$backup
            ok "tools.credentials injecté (gh, git ; GH_REPO=$CLI_REPO) ; sauvegarde : $backup"
            ;;
        10) skip "tools.credentials déjà déclaré : inchangé" ;;
        *) warn "config.yaml n'a pas été modifié (forme non reconnue) : ajouter à la main le contenu de $frag_file sous tools:" ;;
    esac
    local env_file=$STATE_DIR/.env
    if ! neo_cat "$env_file" | grep -q '^GITHUB_TOKEN=.'; then
        warn "GITHUB_TOKEN absent de $env_file : cli_run refusera tout appel gh/git (jeton à granularité fine, limité à $CLI_REPO ; voir docs/administration/credential-commands.md)"
    fi
    local p
    for p in gh git; do
        [ -x /usr/local/bin/$p ] || [ -x /usr/bin/$p ] || [ -x /bin/$p ] || warn "$p absent de /usr/local/bin, /usr/bin, /bin : le démon d'outils ne le voit pas"
    done
}

# Remet la sauvegarde de config.yaml (copie puis rename, par neo).
restore_config() {
    [ -n "$CONFIG_BACKUP" ] || return 0
    refuse_unsafe_file "$CONFIG_BACKUP"
    as_neo sh -c 'umask 077; cp -- "$1" "$2.restore" && mv -f "$2.restore" "$2"' sh "$CONFIG_BACKUP" "$STATE_DIR/config.yaml" ||
        { bad "restauration de config.yaml impossible : copier $CONFIG_BACKUP à la main"; return 1; }
    ok "config.yaml restauré depuis $CONFIG_BACKUP"
}

# Variante sans login : on ne modifie que tools.enabled.
patch_tools_only() {
    patch_config_py "$1" "" "$2"
}

# ----------------------------------------------------------------- tailscale
step_tailscale() {
    step "Tailscale Serve (port $SERVER_PORT, jamais Funnel)"
    if ! have tailscale; then
        skip "tailscale absent : serveur non exposé au tailnet"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "refuser si Funnel est actif ; sinon tailscale serve --bg $SERVER_PORT (sauf s'il sert déjà ce port)"
        return 0
    fi
    local fun serve
    fun=$(tailscale funnel status 2>&1 || true)
    serve=$(tailscale serve status 2>&1 || true)
    if printf '%s\n%s' "$fun" "$serve" | grep -qi 'funnel on'; then
        die "Tailscale Funnel est actif : il publierait le serveur sur Internet. Le couper (tailscale funnel reset) puis relancer. Je ne touche pas à Funnel."
    fi
    ok "Funnel inactif"
    if printf '%s' "$serve" | grep -Eq "(127\.0\.0\.1|localhost):$SERVER_PORT"; then
        skip "tailscale serve sert déjà le port $SERVER_PORT"
        return 0
    fi
    local out
    if out=$(timeout 30 tailscale serve --bg "$SERVER_PORT" 2>&1); then
        ok "tailscale serve --bg $SERVER_PORT"
        printf '%s\n' "$out" | sed 's/^/            /'
    else
        warn "tailscale serve --bg $SERVER_PORT a échoué (Tailscale connecté ? HTTPS activé sur le tailnet ?) : $out"
    fi
}

# ------------------------------------------------------------ vérifications
# Classe le résultat de neo-toolprobe : ok | unreachable | infra | toolfail.
# `infra` = une erreur du client d'outils (ToolError de crates/tools/src/client.rs :
# démon indisponible, occupé, connexion perdue, « did not answer in time »...) :
# c'est l'incident « le démon d'outils n'a pas répondu à temps ». `toolfail` =
# le démon a répondu mais l'outil a échoué (shell_exec refusé : délégation cgroup).
classify_probe() { # CODE SORTIE
    local rc=$1 out=$2
    if [ "$rc" = 0 ]; then
        case $out in
            *neo-probe-ok*) echo ok ;;
            *) echo toolfail ;;
        esac
        return 0
    fi
    case $rc in
        2 | 124 | 137) echo unreachable; return 0 ;;
    esac
    case $out in
        *"the tool daemon is unavailable"* | *"the tool daemon is busy"* | \
            *"connection to the tool daemon was lost"* | *"did not answer in time"* | \
            *"the tool call was cancelled"* | *"too large to send to the tool daemon"* | \
            *"tool daemon error:"*) echo infra ;;
        *) echo toolfail ;;
    esac
}

# Service stable : actif à N relevés consécutifs espacés de GAP secondes, sans
# redémarrage de systemd entre-temps (détecte une boucle de plantage,
# Restart=on-failure RestartSec=3).
service_stable() { # UNITÉ [RELEVÉS=3] [ÉCART=2]
    local u=$1 n=${2:-3} gap=${3:-2} i r0 r1
    r0=$(systemctl show -p NRestarts --value "$u" 2>/dev/null || true)
    for ((i = 0; i < n; i++)); do
        systemctl is-active --quiet "$u" || return 1
        if [ "$i" -lt $((n - 1)) ]; then sleep "$gap"; fi
    done
    r1=$(systemctl show -p NRestarts --value "$u" 2>/dev/null || true)
    [ "${r0:-0}" = "${r1:-0}" ]
}

postchecks() {
    step "Vérifications finales"
    if [ "$DRY" = 1 ]; then
        plan "unités actives ; $SOCK et $MCP_SOCK en srw------- neo ; findmnt $TOOLS_MNT ; appel réel du démon par neo-toolprobe (utilisateur neo) ; neo-tools.service actif ensuite ; neo-mcp.service démarré, stable, sans mcp_cgroup_failed ; $MCP_DIR neo-mcp 0700 ; /api/status ; modes de .env et config.yaml"
        return 0
    fi
    local u
    for u in neo-tools.socket neo-mcp.socket neo.service; do
        if systemctl is-active --quiet "$u"; then ok "$u actif"; else
            bad "$u inactif"
            unit_report "$u"
        fi
    done
    if systemctl is-enabled --quiet neo-tools.socket 2>/dev/null && systemctl is-enabled --quiet neo-mcp.socket 2>/dev/null && systemctl is-enabled --quiet neo.service 2>/dev/null; then
        ok "sockets (outils, MCP) et serveur activés au démarrage"
    else
        bad "un socket (neo-tools, neo-mcp) ou le serveur n'est pas activé au démarrage (systemctl enable)"
    fi

    # Disque : la cause du « le démon d'outils n'a pas répondu à temps ».
    local mounted=0
    if mountpoint -q "$TOOLS_MNT"; then
        mounted=1
        ok "$TOOLS_MNT monté : $(findmnt -n -o SOURCE,FSTYPE,SIZE,AVAIL "$TOOLS_MNT" 2>/dev/null || echo '?')"
    else
        bad "$TOOLS_MNT n'est PAS monté : neo-tools.service refuse de démarrer (ExecStartPre=mountpoint) alors que le socket reste joignable, d'où « the tool daemon did not answer in time ». Voir : findmnt $TOOLS_MNT ; grep neo-tools /etc/fstab ; sudo mount $TOOLS_MNT"
    fi
    local want_mode found
    want_mode=$(tools_mnt_mode)
    found=$(stat -c '%U %a' "$TOOLS_MNT" 2>/dev/null)
    if tools_mnt_mode_ok "$found"; then
        ok "$TOOLS_MNT : neo-tools 0${found##* }"
    else
        bad "$TOOLS_MNT : propriétaire ou mode inattendu (attendu neo-tools 0$want_mode$([ "$want_mode" = 711 ] && echo ' : des démons par profil existent, leurs utilisateurs doivent traverser ce dossier'))"
    fi

    # Socket.
    if [ -S "$SOCK" ]; then
        local sinfo
        sinfo=$(stat -c '%A %U %G' "$SOCK")
        ls -l "$SOCK"
        if [ "$sinfo" = "srw------- neo neo" ]; then
            ok "$SOCK : srw------- neo neo"
        else
            bad "$SOCK : '$sinfo' au lieu de 'srw------- neo neo'"
        fi
    else
        bad "$SOCK absent"
    fi

    # Le démon répond-il vraiment ? Un appel réel passe par le socket, qui
    # démarre neo-tools.service ; le sondage tourne sous l'utilisateur du
    # serveur, seul admis sur le socket. Tout échec est un ÉCHEC : le socket
    # reste joignable quand le service ne démarre pas.
    if [ "$mounted" = 1 ] && [ -x "$INST_BIN/neo-toolprobe" ]; then
        local out rc=0 cls
        # Le démon n'accepte qu'une connexion à la fois et neo garde la
        # sienne : la sonde serait refusée (« injoignable »). On libère le
        # démon le temps de la sonde, puis on relance le serveur.
        systemctl stop neo.service >/dev/null 2>&1 || true
        out=$(cd / && timeout 40 "${NEO_EXEC[@]}" "$INST_BIN/neo-toolprobe" --socket "$SOCK" --session deploy-kit-check --command 'echo neo-probe-ok' --timeout 10 </dev/null 2>&1) || rc=$?
        cls=$(classify_probe "$rc" "$out")
        case $cls in
            ok) ok "le démon d'outils répond (appel shell_exec réel)" ;;
            unreachable) bad "le démon d'outils est injoignable (code $rc) : $(printf '%s' "$out" | head -n 3 | tr '\n' ' ')" ;;
            infra) bad "le démon d'outils n'a pas répondu correctement (« $(printf '%s' "$out" | sed -n 2p) ») : neo-tools.service ne tourne pas ou plante (disque non monté ? voir journalctl -u neo-tools)" ;;
            *) bad "le démon répond mais shell_exec échoue (délégation de cgroup ou cgroup.kill, noyau >= 5.14 ?) : $(printf '%s' "$out" | head -n 3 | tr '\n' ' ')" ;;
        esac
        (cd / && timeout 20 "${NEO_EXEC[@]}" "$INST_BIN/neo-toolprobe" --socket "$SOCK" --session deploy-kit-check --drop </dev/null >/dev/null 2>&1) || true
        systemctl start neo.service >/dev/null 2>&1 || bad "neo.service ne redémarre pas après la sonde"
    else
        bad "appel du démon impossible (disque non monté ou neo-toolprobe absent)"
    fi
    if systemctl is-active --quiet neo-tools.service; then
        if service_stable neo-tools.service 3 2; then
            ok "neo-tools.service actif et stable (3 relevés sur 4 s, pas de redémarrage)"
        else
            bad "neo-tools.service instable : boucle de plantage (Restart=on-failure) ou arrêt"
            unit_report neo-tools.service
        fi
    else
        bad "neo-tools.service inactif après l'appel (le socket est joignable mais le service ne démarre pas)"
        unit_report neo-tools.service
    fi
    if systemctl is-active --quiet neo.service && ! service_stable neo.service 3 2; then
        bad "neo.service instable : boucle de plantage ou arrêt"
        unit_report neo.service
    fi

    postchecks_mcp

    # État du serveur.
    if have curl; then
        local st
        st=$(curl -s --max-time 5 "http://127.0.0.1:$SERVER_PORT/api/status" 2>/dev/null || true)
        if [ -n "$st" ]; then
            ok "/api/status répond : $(printf '%s' "$st" | grep -o '"tools"[^}]*}' | head -n 1)"
        else
            warn "/api/status ne répond pas sur 127.0.0.1:$SERVER_PORT : journalctl -u neo -n 20"
        fi
    fi

    # Fichiers sensibles.
    local f exp
    for f in "$STATE_DIR:neo:neo 700" "$ENV_FILE:neo:neo 600" "$STATE_DIR/config.yaml:neo:neo 600"; do
        exp=${f#*:}
        f=${f%%:*}
        [ -e "$f" ] || continue
        if [ "$(stat -c '%U:%G %a' "$f")" = "$exp" ]; then ok "$f : $exp"; else bad "$f : $(stat -c '%U:%G %a' "$f") (attendu $exp)"; fi
    done
    local b
    for b in $BINARIES; do
        if [ "$(stat -c '%U:%G %a' "$INST_BIN/$b" 2>/dev/null)" = "root:root 755" ]; then ok "$INST_BIN/$b : root:root 755"; else bad "$INST_BIN/$b absent ou droits inattendus"; fi
    done
    # La CLI est facultative : absente, ce n'est pas un échec ; présente, ses droits comptent.
    for b in $CLI_REAL $CLI_WRAPPER; do
        if [ ! -e "$INST_BIN/$b" ]; then
            info "$INST_BIN/$b absent (CLI non installée)"
        elif [ "$(stat -c '%U:%G %a' "$INST_BIN/$b" 2>/dev/null)" = "root:root 755" ]; then
            ok "$INST_BIN/$b : root:root 755"
        else
            bad "$INST_BIN/$b : droits inattendus (attendu root:root 755)"
        fi
    done

    # Tailscale : Funnel ne doit jamais être actif.
    if have tailscale; then
        if { tailscale funnel status 2>&1 || true; tailscale serve status 2>&1 || true; } | grep -qi 'funnel on'; then
            bad "Tailscale Funnel est actif : couper tout de suite (tailscale funnel reset)"
        else
            ok "Tailscale Funnel inactif"
        fi
    fi

    if [ "$FAILS" -gt 0 ]; then
        printf '\n--- journalctl -u neo-tools -n 20 ---\n'
        journalctl -u neo-tools -n 20 --no-pager 2>&1 || true
        printf '\n--- journalctl -u neo-mcp -n 20 ---\n'
        journalctl -u neo-mcp -n 20 --no-pager 2>&1 || true
    fi
}

# Démon MCP. Pas d'appel par le client de test ici : le démon ne sert
# qu'UNE connexion, celle du serveur quand mcp.enabled est vrai (un sondage
# serait refusé). Le démon est démarré directement (sans attendre le serveur),
# doit tenir, et ne doit pas avoir renoncé aux cgroups (aucun serveur MCP ne
# démarrerait). Les critères 16 à 21 de verify-isolation.sh font le reste.
postchecks_mcp() {
    local sinfo
    if [ -S "$MCP_SOCK" ]; then
        sinfo=$(stat -c '%A %U %G' "$MCP_SOCK")
        if [ "$sinfo" = "srw------- neo neo" ]; then
            ok "$MCP_SOCK : srw------- neo neo"
        else
            bad "$MCP_SOCK : '$sinfo' au lieu de 'srw------- neo neo' (le démon MCP ne vérifie pas son pair : le mode du socket est la seule barrière)"
        fi
    else
        bad "$MCP_SOCK absent (neo-mcp.socket inactif ?)"
    fi
    if ! systemctl start neo-mcp.service; then
        bad "neo-mcp.service ne démarre pas"
        unit_report neo-mcp.service
        return 0
    fi
    if service_stable neo-mcp.service 3 2; then
        ok "neo-mcp.service actif et stable (3 relevés sur 4 s, pas de redémarrage)"
    else
        bad "neo-mcp.service instable : boucle de plantage (Restart=on-failure) ou arrêt"
        unit_report neo-mcp.service
        return 0
    fi
    local inv
    inv=$(systemctl show -p InvocationID --value neo-mcp.service 2>/dev/null || true)
    local jl="" jrc=1
    if [ -n "$inv" ]; then
        jrc=0
        jl=$(journalctl "_SYSTEMD_INVOCATION_ID=$inv" --no-pager -o cat 2>/dev/null) || jrc=$?
    fi
    if [ "$jrc" != 0 ]; then
        warn "journal de neo-mcp illisible pour l'invocation courante : délégation de cgroup NON confirmée (journalctl -u neo-mcp ; verify-isolation.sh critère 16)"
    elif printf '%s\n' "$jl" | grep -q 'mcp_cgroup_failed'; then
        bad "neo-mcp : pas de cgroup délégué utilisable (mcp_cgroup_failed) : aucun serveur MCP stdio ne démarrera (Delegate=yes, noyau >= 5.14 ; journalctl -u neo-mcp)"
    else
        ok "neo-mcp : délégation de cgroup acceptée (pas de mcp_cgroup_failed au journal)"
    fi
    if [ "$(stat -c '%U %a' "$MCP_DIR" 2>/dev/null)" = "neo-mcp 700" ]; then
        ok "$MCP_DIR : neo-mcp 0700"
    else
        bad "$MCP_DIR : $(stat -c '%U %a' "$MCP_DIR" 2>/dev/null || echo absent) (attendu neo-mcp 700, créé par StateDirectory=)"
    fi
    local u
    u=$(systemctl show -p MainPID --value neo-mcp.service 2>/dev/null || echo 0)
    if [ -n "$u" ] && [ "$u" != 0 ] && [ "$(stat -c %U "/proc/$u" 2>/dev/null)" = neo-mcp ]; then
        ok "démon MCP (pid $u) sous neo-mcp"
    else
        bad "démon MCP introuvable ou pas sous neo-mcp (MainPID $u)"
    fi
    if [ -f "$MCP_LAUNCHERS_DROPIN" ]; then
        warn "lanceurs MCP permis ($MCP_LAUNCHERS_DROPIN) : risque accepté (modèle de menace de MCP)"
    fi
}

summary() {
    printf '\n== Résumé ==\n'
    if [ "$DRY" = 1 ]; then
        printf 'Mode --dry-run : rien n'"'"'a été modifié.\n'
        return 0
    fi
    if [ "$FAILS" -gt 0 ]; then
        printf '%d échec(s), %d avertissement(s). Corriger puis relancer : sudo %s %s\n' "$FAILS" "$WARNS" "$SELF" "$CMD"
        return 0
    fi
    printf 'Terminé : 0 échec, %d avertissement(s).\n' "$WARNS"
    [ "$CMD" = check ] && return 0
    if [ "$CMD" = tools ]; then
        printf 'Pour que la CLI s'"'"'en serve : neo config set tools.enabled true\n'
        return 0
    fi
    cat <<EOF

Suite :
  1. Isolation (33 critères, à passer pour valider l'installation ;
     voir docs/administration/verify-isolation.md) :
       sudo ${SCRIPTS_DIR:-scripts}/verify-isolation.sh
  2. Interface web : ouvrir dans un navigateur du tailnet l'adresse MagicDNS
     de ce VPS (tailscale serve status l'affiche), avec le login Tailscale
     autorisé (auth.allowed_logins).
  3. Journaux :
       journalctl -u neo -f
       journalctl -u neo-tools -f
       journalctl -u neo-mcp -f
  4. Mise à jour : sudo ./install.sh update --bin-dir <nouveaux binaires>
     Contrôle à tout moment : sudo ./install.sh check
EOF
}

# --------------------------------------------------------------- uninstall
step_uninstall() {
    step "Désinstallation"
    if [ "$PURGE" = 1 ]; then
        info "--purge : supprimera AUSSI l'état $STATE_DIR (config, .env, base de sessions), l'image $DISK_PATH, $TOOLS_MNT, $MCP_DIR et les utilisateurs neo / neo-tools / neo-mcp."
        if [ "$DRY" = 1 ]; then
            plan "confirmation explicite : écrire PURGER au terminal (ou NEO_CONFIRM_PURGE=oui sans terminal ; --yes ne suffit pas)"
        else
            local a=""
            if [ "${NEO_CONFIRM_PURGE:-}" = oui ]; then
                a=PURGER
            elif [ -t 0 ]; then
                read -r -p "Écrire PURGER en toutes lettres pour confirmer : " a || a=""
            else
                die "--purge demande une confirmation : terminal, ou NEO_CONFIRM_PURGE=oui (--yes ne suffit pas)"
            fi
            [ "$a" = PURGER ] || die "purge non confirmée : rien n'a été supprimé"
        fi
    else
        [ "$DRY" = 1 ] || ask "Arrêter et retirer les services et les binaires (état et image conservés) ?" || die "annulé"
    fi
    local u
    for u in neo.service neo-engine.socket neo-engine.service neo-mcp.socket neo-mcp.service neo-tools.socket neo-tools.service; do
        if [ "$DRY" != 1 ] && ! systemctl list-unit-files "$u" >/dev/null 2>&1; then
            skip "$u inconnu de systemd"
            continue
        fi
        run systemctl disable --now "$u" || true
    done
    # Démons de profil : arrêtés et désactivés ; l'utilisateur et le dossier de chacun ne sont
    # supprimés qu'avec --purge (leurs fichiers sont à eux).
    local pdir
    for pdir in "$PROFILES_DIR"/*; do
        [ -d "$pdir" ] || continue
        local pname=${pdir##*/}
        valid_profile_name "$pname" || continue
        run systemctl disable --now "neo-tools@$pname.socket" || true
        run systemctl stop "neo-tools@$pname.service" || true
        if [ "$PURGE" = 1 ]; then
            if [ "$DRY" = 1 ] || id "$PROFILE_USER_PREFIX$pname" >/dev/null 2>&1; then
                run userdel "$PROFILE_USER_PREFIX$pname" || true
            fi
        fi
    done
    # Service de provisionnement : arrêté avant tout le reste (plus aucune création d'utilisateur possible).
    run systemctl disable --now "$PROVISIONER_SOCKET_UNIT" 2>/dev/null || true
    run systemctl stop 'neo-provisioner@*.service' 2>/dev/null || true
    run systemctl disable --now "$UPDATE_SOCKET_UNIT" 2>/dev/null || true
    if [ -e "$INST_BIN/$SHARE_DST" ] && grep -qxF "$SHARE_MARK" "$INST_BIN/$SHARE_DST" 2>/dev/null; then
        run "$INST_BIN/$SHARE_DST" disable || warn "dossier de partage non retiré"
        run rm -f -- "$INST_BIN/$SHARE_DST" "$INST_BIN/$SHARE_BIN"
        okr "$INST_BIN/$SHARE_DST retiré"
    fi
    if [ -e "$INST_BIN/$HOMES_DST" ] && grep -qxF "$HOMES_MARK" "$INST_BIN/$HOMES_DST" 2>/dev/null; then
        # Avant les unités : les vues sous /home sont démontées, aucun fichier n'est supprimé.
        run "$INST_BIN/$HOMES_DST" disable || warn "dossiers des agents sous /home non retirés"
        run rm -f -- "$INST_BIN/$HOMES_DST"
        okr "$INST_BIN/$HOMES_DST retiré"
    fi
    for u in $UNITS $TEMPLATE_UNITS $PROVISIONER_UNITS $UPDATE_UNITS; do
        if [ -e "$UNIT_DIR/$u" ]; then
            run rm -f -- "$UNIT_DIR/$u"
            okr "$u retiré"
        fi
    done
    if [ -e "$INST_BIN/$PROVISION_DST" ] && grep -qxF "$PROVISION_MARK" "$INST_BIN/$PROVISION_DST" 2>/dev/null; then
        run rm -f -- "$INST_BIN/$PROVISION_DST"
        okr "$INST_BIN/$PROVISION_DST retiré"
    fi
    if [ -e "$UPDATE_DST" ]; then
        run rm -f -- "$UPDATE_DST" "$UPDATE_DST.new"
        okr "$UPDATE_DST retiré"
    fi
    if [ -e "$INST_BIN/$PROVISIONER_BIN" ]; then
        run rm -f -- "$INST_BIN/$PROVISIONER_BIN" "$INST_BIN/$PROVISIONER_BIN.prev" "$INST_BIN/$PROVISIONER_BIN.new"
        okr "$INST_BIN/$PROVISIONER_BIN retiré"
    fi
    if [ -d "$TEMPLATE_DROPIN_DIR" ]; then
        run rm -f -- "$TEMPLATE_DROPIN_DIR/resolver.conf" "$TEMPLATE_DROPIN_DIR/roots.conf" "$TEMPLATE_DROPIN_DIR/network.conf" "$TEMPLATE_DROPIN_DIR/isolation.conf"
        run rmdir "$TEMPLATE_DROPIN_DIR" 2>/dev/null || true
    fi
    if [ -e "$MAGICDNS_DROPIN" ] || [ -e "$RESOLVER_DROPIN" ]; then
        run rm -f -- "$MAGICDNS_DROPIN" "$RESOLVER_DROPIN"
        run rmdir "$MAGICDNS_DROPIN_DIR" 2>/dev/null || true
        okr "drop-in de résolveur retiré"
    fi
    if [ -e "$PERSON_DROPIN" ]; then
        info "la CLI de $(person_of_dropin) n'a plus d'outils isolés ; dans son compte : neo config set tools.enabled false"
        run rm -f -- "$PERSON_DROPIN"
        run rmdir "$PERSON_DROPIN_DIR" 2>/dev/null || true
    fi
    if [ -e "$NAMESPACES_DROPIN" ]; then
        run rm -f -- "$NAMESPACES_DROPIN"
        run rmdir "$MAGICDNS_DROPIN_DIR" 2>/dev/null || true
    fi
    if [ -e "$STATE_MODE_DROPIN" ]; then
        run rm -f -- "$STATE_MODE_DROPIN"
        run rmdir "$MAGICDNS_DROPIN_DIR" 2>/dev/null || true
    fi
    if [ -e "$ROOTS_DROPIN" ] || [ -e "$ROOTS_FILE" ]; then
        run rm -f -- "$ROOTS_DROPIN" "$ROOTS_FILE"
        run rmdir "$MAGICDNS_DROPIN_DIR" 2>/dev/null || true
        run rmdir "$ROOTS_DIR" 2>/dev/null || true
        okr "racines de l'hôte des outils retirées"
    fi
    if [ -e "$MCP_RESOLVER_DROPIN" ] || [ -e "$MCP_LAUNCHERS_DROPIN" ]; then
        run rm -f -- "$MCP_RESOLVER_DROPIN" "$MCP_LAUNCHERS_DROPIN"
        run rmdir "$MCP_DROPIN_DIR" 2>/dev/null || true
        okr "drop-ins de neo-mcp.service retirés"
    fi
    local b
    for b in $BINARIES; do
        if [ -e "$INST_BIN/$b" ]; then
            run rm -f -- "$INST_BIN/$b" "$INST_BIN/$b.prev" "$INST_BIN/$b.new"
            okr "$INST_BIN/$b retiré"
        fi
    done
    if [ -e "$INST_BIN/$CLI_REAL" ] || [ -e "$INST_BIN/$CLI_REAL.prev" ]; then
        run rm -f -- "$INST_BIN/$CLI_REAL" "$INST_BIN/$CLI_REAL.prev" "$INST_BIN/$CLI_REAL.new"
        okr "$INST_BIN/$CLI_REAL retiré"
    fi
    # L'enveloppeur seulement s'il est le nôtre (jamais un autre programme nommé neo).
    if [ -e "$INST_BIN/$CLI_WRAPPER" ] && grep -qxF "$CLI_WRAPPER_MARK" "$INST_BIN/$CLI_WRAPPER" 2>/dev/null; then
        run rm -f -- "$INST_BIN/$CLI_WRAPPER"
        okr "$INST_BIN/$CLI_WRAPPER (enveloppeur) retiré"
    fi
    # Lien laissé par la reprise d'une installation Hermes-rust.
    if [ "$(readlink "$INST_BIN/hermes" 2>/dev/null)" = neo ]; then run rm -f -- "$INST_BIN/hermes"; fi
    if [ -e "$WEB_DST" ]; then
        run rm -rf -- "$WEB_DST" "$WEB_DST.new" "$WEB_DST.prev"
        run rmdir --ignore-fail-on-non-empty "$(dirname "$WEB_DST")"
        okr "$WEB_DST retiré (interface web)"
    fi
    if [ -e "$RTK_DST" ]; then
        run rm -rf -- "$RTK_DST" "$RTK_DST.new" "$RTK_DST.prev"
        run rmdir --ignore-fail-on-non-empty "$(dirname "$RTK_DST")"
        okr "$RTK_DST retiré"
    fi
    run systemctl daemon-reload
    if [ "$PURGE" != 1 ]; then
        ok "conservés : $STATE_DIR, $MCP_DIR, l'image du disque des outils, entrée fstab, utilisateurs, $SYSUSERS_DIR/neo.conf"
        info "--purge pour tout supprimer ; tailscale serve reste à retirer à la main (tailscale serve reset)"
        return 0
    fi
    # Image et ligne fstab : seulement celles ENREGISTRÉES dans /etc/fstab pour
    # ce point de montage (jamais un chemin donné sur la ligne de commande).
    local rec
    rec=$(fstab_entry_for "$TOOLS_MNT")
    if [ "$DRY" != 1 ] && mountpoint -q "$TOOLS_MNT"; then
        run umount "$TOOLS_MNT"
    fi
    if [ -n "$rec" ]; then
        if [ "$DRY" = 1 ]; then
            plan "retirer de /etc/fstab la ligne $rec -> $TOOLS_MNT (sauvegarde horodatée, validation findmnt --verify, remplacement atomique)"
        else
            fstab_edit remove "$rec" "$TOOLS_MNT" || die "modification de /etc/fstab refusée par findmnt --verify : inchangé"
            okr "entrée de $TOOLS_MNT retirée de /etc/fstab (sauvegarde : $FSTAB_PRE)"
        fi
        case $rec in
            /dev/* | /proc/* | /sys/* | /run/* | /var/lib/neo/* | /var/lib/neo-tools/* | '')
                info "source fstab $rec : pas une image ordinaire, non supprimée" ;;
            *)
                if [ "$DRY" = 1 ]; then
                    plan "rm -f $rec (image enregistrée dans fstab, si fichier ordinaire)"
                elif [ -f "$rec" ] && [ ! -L "$rec" ]; then
                    rm -f -- "$rec"
                    ok "image $rec supprimée"
                else
                    info "$rec n'est pas un fichier ordinaire : non supprimé"
                fi
                ;;
        esac
    else
        info "aucune entrée fstab pour $TOOLS_MNT : image non supprimée (à retirer à la main)"
    fi
    # Chemins constants et non vides : jamais de rm -rf sur une variable libre.
    run rm -rf --one-file-system -- /var/lib/neo
    run rm -rf --one-file-system -- /var/lib/neo-mcp
    run rm -rf --one-file-system -- /var/lib/neo-engine
    run rmdir "$TOOLS_MNT" 2>/dev/null || true
    # Anciens chemins laissés en liens par la reprise, et la copie de l'installation d'avant.
    local l
    for l in hermes-rust hermes-mcp hermes-engine hermes-tools hermes-tools-root; do
        if [ -L "/var/lib/$l" ]; then run rm -f -- "/var/lib/$l"; fi
    done
    if [ -d /var/lib/neo-migration ]; then run rm -rf --one-file-system -- /var/lib/neo-migration; fi
    run rm -f -- "$SYSUSERS_DIR/neo.conf"
    for u in neo neo-tools neo-mcp neo-engine; do
        if [ "$DRY" = 1 ] || id "$u" >/dev/null 2>&1; then run userdel "$u" || true; fi
    done
    okr "purge terminée"
}

confirm_start() {
    [ "$DRY" = 1 ] && return 0
    printf '\nneo : %s sur cette machine\n' "$CMD"
    printf '  binaires : %s\n  disque outils : %s (%s) -> %s\n' "$BIN_DIR" "$DISK_PATH" "$DISK_SIZE" "$TOOLS_MNT"
    ask "Continuer ?" || die "annulé"
}

# Reprise d'une installation Hermes-rust. Absente du kit (archive incomplète), on ne pose rien à côté d'une
# ancienne installation : deux serveurs se disputeraient le port et le disque des outils.
load_migration() {
    local f=${DEPLOY_DIR:-}/migrate-from-hermes.sh
    [ -f "$f" ] || f=$SELF_DIR/migrate-from-hermes.sh
    if [ -f "$f" ]; then
        # shellcheck source=deploy/migrate-from-hermes.sh
        . "$f"
        return 0
    fi
    [ ! -e "$UNIT_DIR/hermes-rust.service" ] || die "installation Hermes-rust présente, mais deploy/migrate-from-hermes.sh est introuvable : lancer install.sh depuis l'archive extraite"
    guard_service_users() { :; }
    step_migrate() { :; }
    step_migrate_enable() { :; }
    step_revert_migration() { die "deploy/migrate-from-hermes.sh introuvable"; }
}

# --------------------------------------------------------------------- main
main() {
    parse_args "$@"
    locate_kit
    load_migration

    if [ "$(id -u)" != 0 ] && [ "$DRY" != 1 ]; then
        if have sudo; then
            printf 'Root requis : relance avec sudo.\n' >&2
            # sudo -E : la clé éventuelle est ré-exportée pour cet exec seulement.
            [ -z "$_VAL_NEO_LLM_KEY" ] || export NEO_LLM_KEY=$_VAL_NEO_LLM_KEY
            [ -z "$_VAL_NEO_TAVILY_KEY" ] || export NEO_TAVILY_KEY=$_VAL_NEO_TAVILY_KEY
            exec sudo -E bash "$SELF" "$@"
        fi
        die "root requis : sudo $SELF $*"
    fi
    [ "$DRY" != 1 ] || printf '[plan]      mode --dry-run : rien ne sera modifié\n'

    case $CMD in
        install)
            preflight
            [ "$DRY" = 1 ] || confirm_start
            guard_service_users
            run_diagnose
            step_migrate
            step_users
            step_binaries
            step_cli
            step_rtk
            step_web
            step_disk
            step_units
            step_migrate_enable
            step_start
            step_first_launch
            step_secrets
            step_config
            step_agent_accounts
            step_share_folder
            step_cli_credentials
            if [ "$DRY" = 1 ]; then
                plan "systemctl restart neo si config.yaml ou .env ont changé (retour arrière de config.yaml si le serveur ne tient pas)"
            elif [ "$CHANGED_CONFIG" = 1 ] || [ "$SECRETS_CHANGED" = 1 ]; then
                step "Redémarrage de neo (configuration ou secrets modifiés)"
                restart_server_checked
            fi
            step_tailscale
            postchecks
            if [ "$FAILS" -gt 0 ] && [ "$BINS_CHANGED" = 1 ] && [ -n "$PREV_SAVED" ] && [ "$DRY" != 1 ]; then
                rollback_and_exit "vérifications finales en échec après le remplacement des binaires"
            fi
            ;;
        update)
            preflight
            [ "$DRY" = 1 ] || confirm_start
            guard_service_users
            step_migrate
            # Les comptes sont déjà là, sous leur nouveau nom : reste la déclaration sysusers.
            [ "${MIGRATED:-0}" = 0 ] || step_users
            step_binaries
            step_cli
            step_rtk
            step_web
            step_disk
            step_units
            step_migrate_enable
            step_agent_accounts
            step_share_folder
            step_cli_credentials
            if [ "$DRY" = 1 ]; then
                plan "redémarrage ordonné si binaires, unités ou config.yaml changés ; retour arrière automatique sur les .prev (et config.yaml) si le redémarrage ou les vérifications échouent"
            elif [ "$BINS_CHANGED" = 1 ] || [ "$UNITS_CHANGED" = 1 ]; then
                step "Redémarrage des services"
                restart_all || { restore_config || true; rollback_and_exit "redémarrage impossible avec les nouveaux fichiers"; }
                ok "services redémarrés"
            elif [ "$CHANGED_CONFIG" = 1 ]; then
                step "Redémarrage de neo (configuration modifiée)"
                restart_server_checked
            else
                step "Redémarrage des services"
                skip "binaires et unités inchangés : rien à redémarrer"
            fi
            postchecks
            if [ "$FAILS" -gt 0 ] && [ "$BINS_CHANGED" = 1 ] && [ -n "$PREV_SAVED" ] && [ "$DRY" != 1 ]; then
                rollback_and_exit "vérifications finales en échec après la mise à jour"
            fi
            ;;
        tools)
            check_person
            BINARIES="neo-toolrunner neo-toolprobe" # ni serveur, ni CLI : elle est dans le compte de la personne
            preflight
            guard_service_users
            step_users
            step_binaries
            step_rtk
            step_disk
            step_person_units
            step_person_start
            person_checks
            ;;
        check)
            if workstation; then
                FOR_USER=$(person_of_dropin)
                person_checks
                summary
                [ "$FAILS" -eq 0 ] || exit 1
                exit 0
            fi
            preflight
            if [ -n "${SCRIPTS_DIR:-}" ] && [ -f "$SCRIPTS_DIR/diagnose-vps.sh" ] && [ "$DRY" != 1 ]; then
                run_diagnose || true
            fi
            postchecks
            ;;
        uninstall)
            [ "$DRY" = 1 ] || [ "$(id -u)" = 0 ] || die "root requis"
            step_uninstall
            ;;
        revert-migration)
            step_revert_migration
            ;;
    esac
    summary
    [ "$FAILS" -eq 0 ] || exit 1
}

main "$@"
