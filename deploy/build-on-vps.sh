#!/usr/bin/env bash
# Compile neo (release) DIRECTEMENT sur le VPS, puis range les binaires,
# avec l'install.sh et le deploy/ du même commit (unités, enveloppeur de la CLI),
# dans un dossier prêt pour `install.sh update --bin-dir` (ou `OUT/install.sh update --bin-dir OUT`).
# Debian/Ubuntu x86_64, systemd cgroup v2, root. Tout s'exécute avec le compte
# qui lance le script (root ou sudo) : pas d'utilisateur dédié. Relançable : le
# source récupéré et le cache target/ sont réutilisés après un échec.
#
# Usage (root, de préférence dans tmux/screen ou avec nohup) :
#   sudo ./build-on-vps.sh [options]
#
# Options :
#   --ref REF            branche, tag ou commit à compiler (défaut : la dernière version publiée)
#   --repo URL           dépôt (défaut : https://github.com/NikkoAKstd/neo.git)
#   --src-dir DIR        source (défaut : /var/lib/neo-build/src, 0700 root)
#   --out-dir DIR        binaires + install.sh + deploy/ + SHA256SUMS + VERSION (défaut : /var/lib/neo-build/out) ;
#                        dossier dédié, remplacé en bloc à chaque build
#   --jobs N             parallélisme de cargo (défaut : 1, la RAM est la contrainte)
#   --swap-size 3G       swap total visé : seul le manque est créé en fichier temporaire
#   --keep-target        garde le cache de compilation (plusieurs Go) après succès
#   --no-stop            ne pas arrêter le service neo pendant la compilation
#   --no-scope           SANS limites systemd (cgroup v2 absent) : risque de saturer la machine
#   --then-update        après succès, lance install.sh update --bin-dir OUT
#   --allow-other-arch   n'exige pas x86_64
#   --allow-acl-on-home  autorise une ACL de traversée pour `neo` sur /root ou /home/X
#   --dry-run            affiche le plan, ne change rien
#   --yes                non interactif
#
# Authentification git (dépôt privé) : par défaut, git est lancé avec le compte
# courant ; si `gh auth status` réussit, gh sert de credential helper à chaque
# commande git réseau. Replis seulement si le fetch échoue :
#   --ssh-key FILE       clé de déploiement SSH (BatchMode, sans phrase secrète)
#   GITHUB_TOKEN=...     jeton lu dans l'environnement, jamais en argument, ni dans
#                        l'URL, ni dans un journal ; transmis à git via GIT_ASKPASS.
#                        (utiliser : sudo --preserve-env=GITHUB_TOKEN ...)
#
# Sécurité (ce que fait l'isolation, et ce qu'elle ne fait pas) :
# - La compilation (build.rs compris) tourne dans un service systemd transitoire
#   qui : borne mémoire/CPU ; rend le système en lecture seule (le source n'est
#   jamais modifiable) ; cache /root et /home ; rend INACCESSIBLES les secrets du
#   serveur et de la machine (/var/lib/neo, /var/lib/neo-tools,
#   /etc/shadow, /etc/gshadow, /etc/ssh, /etc/sudoers*), les identifiants git
#   (/root/.ssh, gh, .git-credentials, .netrc, la clé --ssh-key) et les sockets
#   de systemd/D-Bus (pas de demande à PID 1 d'un service non confiné) ; retire
#   TOUTES les capacités (CapabilityBoundingSet= vide : ni ptrace, ni admin
#   système) ; interdit les nouveaux privilèges et durcit le noyau (selon la
#   version de systemd) ; ne lui passe qu'un environnement réduit.
#   rustup/cargo vivent donc sous /var/lib/neo-build (.rustup, .cargo).
# - RÉSIDUEL ACCEPTÉ : le build garde l'uid 0 (pas d'utilisateur dédié, choix de
#   l'exploitant). Il peut lire tout fichier root non listé ci-dessus. Si
#   GITHUB_TOKEN est passé par `sudo --preserve-env`, le jeton reste lisible
#   dans l'environnement des processus parents (sudo, shell) par un processus de
#   même uid, même sans capacité : préférer l'authentification déjà en place
#   (gh, clé) et n'utiliser le jeton qu'en dernier recours. Durcissement
#   possible plus tard, non fait ici : DynamicUser= dans l'unité transitoire.
# - Le jeton est retiré de l'environnement du script par un re-exec (plus dans
#   /proc/PID/environ du script) et ne vit ensuite qu'en mémoire.
# - Le compte `neo` (uid réseau du serveur) reçoit seulement lecture/exécution
#   des binaires (ACL r-x sur OUT_DIR, --x sur ses parents), jamais d'écriture :
#   il ne doit pas pouvoir modifier ce que root installera. OUT_DIR et le
#   source doivent être à root, sans lien symbolique ni écriture groupe/autres ;
#   rien n'est jamais exécuté depuis OUT_DIR.
# NEO_BUILD_SKIP_PREFLIGHT=1 : n'est accepté qu'avec --dry-run, pour afficher
# tout le plan sur une machine qui n'est pas la cible.
set -euo pipefail

umask 022
export PATH="$PATH:/usr/local/sbin:/usr/sbin:/sbin"

SELF=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")
SELF_DIR=$(dirname "$SELF")

# ---------------------------------------------------------------- constantes
SVC_USER=neo # compte du serveur : lecture/exécution des binaires seulement
BUILD_HOME=/var/lib/neo-build # dossier de travail, 0700 root
TARGET_DIR=$BUILD_HOME/target    # cache de compilation (CARGO_TARGET_DIR)
CARGO_HOME_B=$BUILD_HOME/.cargo
RUSTUP_HOME_B=$BUILD_HOME/.rustup
HOME_B=$BUILD_HOME/home # HOME du build
LOG=$BUILD_HOME/build.log
LOCK=$BUILD_HOME/.lock
SWAP_FILE=/var/swap.neo-build # seul fichier de swap créé/supprimé
SERVICE=neo
# Installation d'avant le changement de nom, pas encore reprise par install.sh update : c'est elle qui occupe la RAM.
if [ -e /etc/systemd/system/hermes-rust.service ] && [ ! -e /etc/systemd/system/neo.service ]; then
    SERVICE=hermes-rust
    SVC_USER=hermes
fi
BINARIES="neo-server neo-toolrunner neo-toolprobe neo neo-provisioner neo-share"
REPO_DEFAULT=https://github.com/NikkoAKstd/neo.git
MIN_DISK_KB=8388608 # 8 GiB
MARKER_SRC=.git/.neo-build-managed
MARKER_OUT=.neo-build-out

# ------------------------------------------------------------------- options
REF=main # sans --ref : remplacé par la dernière version stable (fetch_source)
REF_GIVEN=0
REPO=$REPO_DEFAULT
SRC_DIR=$BUILD_HOME/src
OUT_DIR=$BUILD_HOME/out
JOBS=1
SWAP_SIZE=3G
KEEP_TARGET=0
NO_STOP=0
NO_SCOPE=0
THEN_UPDATE=0
ALLOW_ARCH=0
ALLOW_ACL_HOME=0
SSH_KEY=""
DRY=0
YES=0

GIT_TOKEN=""
GITX=()          # variables d'environnement ajoutées aux commandes git
FETCH_URL=origin # "origin" ou une URL de repli (https/ssh dérivée)
BUILD_PRE=()     # préfixe optionnel de la commande lancée par as_build
TMPD=""
STAGE=""
HB_PID=""
BUILD_PID=""
BUILD_UNIT=""
SWAP_CREATED=0
STOPPED_SVC=0
RAM_KB=0
SWAP_KB=0
NCPU=1
SHA=""
CHANNEL=1.94.1
STEP=0

# --------------------------------------------------------------- affichage
step() {
    STEP=$((STEP + 1))
    printf '\n== %d. %s ==\n' "$STEP" "$*"
}
ok() { printf '[ok]        %s\n' "$*"; }
okr() { [ "$DRY" = 1 ] || ok "$@"; }
skip() { printf '[saut]      %s\n' "$*"; }
info() { printf '            %s\n' "$*"; }
plan() { printf '[plan]      %s\n' "$*"; }
warn() { printf '[attention] %s\n' "$*"; }
die() {
    printf '[ÉCHEC]     %s\n' "$*" >&2
    exit 1
}
# Message du nettoyage : ne doit jamais faire échouer le trap (terminal coupé).
say() { printf '[nettoyage] %s\n' "$*" 2>/dev/null || true; }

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

ask() {
    [ "$YES" = 1 ] && return 0
    if [ ! -t 0 ]; then
        die "confirmation nécessaire mais pas de terminal : relancer avec --yes"
    fi
    local a
    read -r -p "$1 [o/N] " a || a=""
    case $a in o | O | oui | OUI | y | Y | yes) return 0 ;; *) return 1 ;; esac
}

# stat portable (GNU sur le VPS, BSD pour l'auto-test sur macOS)
file_uid() { stat -c %u "$1" 2>/dev/null || stat -f %u "$1"; }
file_mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }

# ------------------------------------------------- aides pures (testables)
# Chemin absolu sûr : sans espace ni caractère shell, sans « .. », pas « / »,
# et strictement sous l'un des préfixes donnés.
path_ok() { # CHEMIN PRÉFIXE...
    local p=$1 pre
    shift
    case $p in /*) ;; *) return 1 ;; esac
    case $p in
        *[[:space:]]* | *..* | *//* | *[\'\"\\\$\`\;\&\|\<\>\*\?]*) return 1 ;;
    esac
    p=${p%/}
    { [ -n "$p" ] && [ "$p" != / ]; } || return 1
    for pre in "$@"; do
        case $p in "$pre"/?*) return 0 ;; esac
    done
    return 1
}

valid_ref() {
    case $1 in
        '' | -* | *..* | *//* | */ | *.lock) return 1 ;;
    esac
    [[ $1 =~ ^[A-Za-z0-9._/+@-]+$ ]]
}

is_sha() { [[ $1 =~ ^[0-9a-fA-F]{7,40}$ ]]; }

size_to_mib() { # 3G -> 3072 ; 512M -> 512 (vide si invalide)
    local n
    case $1 in
        [1-9]*[0-9]G | [1-9]G) n=${1%G}; printf '%d' $((n * 1024)) ;;
        [1-9]*[0-9]M | [1-9]M) printf '%d' "${1%M}" ;;
        *) return 1 ;;
    esac
}

mem_cap_mib() { # RAM_KB -> MemoryMax en Mio (85 %, plancher 256)
    local v=$(($1 * 85 / 100 / 1024))
    [ "$v" -ge 256 ] || v=256
    printf '%d' "$v"
}
mem_high_mib() { # RAM_KB -> MemoryHigh en Mio (75 %, plancher 192)
    local v=$(($1 * 75 / 100 / 1024))
    [ "$v" -ge 192 ] || v=192
    printf '%d' "$v"
}
cpu_quota_pct() { # NCPU -> 90 % de la machine (au moins 90)
    printf '%d' $(($1 * 90))
}

to_https() { # git@h:o/r.git ou ssh://git@h/o/r.git -> https://h/o/r.git
    case $1 in
        git@*:*) printf 'https://%s/%s' "$(printf '%s' "${1#git@}" | cut -d: -f1)" "${1#*:}" ;;
        ssh://git@*) printf 'https://%s' "${1#ssh://git@}" ;;
        *) printf '%s' "$1" ;;
    esac
}
to_ssh() { # https://h/o/r.git -> git@h:o/r.git
    case $1 in
        https://*/*)
            local rest=${1#https://}
            printf 'git@%s:%s' "${rest%%/*}" "${rest#*/}"
            ;;
        *) printf '%s' "$1" ;;
    esac
}

toolchain_channel() { # FICHIER -> canal épinglé (ex. 1.94.1)
    sed -n 's/^channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$1" | head -n 1
}

elf_is_x86_64() { # FICHIER : magique ELF + e_machine = 0x3e
    local h
    h=$(od -An -tx1 -N20 "$1" 2>/dev/null | tr -d ' \n') || return 1
    [[ $h == 7f454c46* ]] && [ "${h:36:4}" = 3e00 ]
}
elf_is_elf() {
    local h
    h=$(od -An -tx1 -N4 "$1" 2>/dev/null | tr -d ' \n') || return 1
    [ "$h" = 7f454c46 ]
}

meminfo_kb() { # CLÉ -> valeur en Kio (0 si /proc/meminfo absent)
    local v=""
    [ -r /proc/meminfo ] && v=$(awk -v k="$1:" '$1 == k { print $2; exit }' /proc/meminfo)
    printf '%s' "${v:-0}"
}

disk_free_kb() { # CHEMIN (ou son plus proche ancêtre existant)
    local d=$1
    while [ ! -d "$d" ] && [ "$d" != / ]; do d=$(dirname "$d"); done
    df -Pk "$d" 2>/dev/null | awk 'NR == 2 { print $4 }'
}

fs_dev() { # CHEMIN -> périphérique du système de fichiers (ancêtre existant)
    local d=$1
    while [ ! -d "$d" ] && [ "$d" != / ]; do d=$(dirname "$d"); done
    df -Pk "$d" | awk 'NR == 2 { print $1 }'
}

swap_need_mib() { # SWAP_KB SWAP_SIZE -> Mio à créer (0 si suffisant ; mini 512)
    local want have_mib need
    want=$(size_to_mib "$2")
    have_mib=$(($1 / 1024))
    need=$((want - have_mib))
    [ "$need" -gt 0 ] || { printf '0'; return 0; }
    [ "$need" -ge 512 ] || need=512
    printf '%d' "$need"
}

# ---------------------------------------------------------------- arguments
parse_args() {
    while [ $# -gt 0 ]; do
        case $1 in
            --dry-run) DRY=1 ;;
            --yes | -y) YES=1 ;;
            --keep-target) KEEP_TARGET=1 ;;
            --no-stop) NO_STOP=1 ;;
            --no-scope) NO_SCOPE=1 ;;
            --then-update) THEN_UPDATE=1 ;;
            --allow-other-arch) ALLOW_ARCH=1 ;;
            --allow-acl-on-home) ALLOW_ACL_HOME=1 ;;
            --ref | --repo | --src-dir | --out-dir | --jobs | --swap-size | --ssh-key)
                [ $# -ge 2 ] || die "$1 demande une valeur"
                case $1 in
                    --ref) REF=$2 REF_GIVEN=1 ;;
                    --repo) REPO=$2 ;;
                    --src-dir) SRC_DIR=$2 ;;
                    --out-dir) OUT_DIR=$2 ;;
                    --jobs) JOBS=$2 ;;
                    --swap-size) SWAP_SIZE=$2 ;;
                    --ssh-key) SSH_KEY=$2 ;;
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
    SRC_DIR=${SRC_DIR%/}
    OUT_DIR=${OUT_DIR%/}
    valid_ref "$REF" || die "--ref invalide : $REF"
    case $REPO in
        '' | -* | *[[:space:]]*) die "--repo invalide" ;;
    esac
    if [[ $REPO =~ ^[a-z+]+://[^/]*@ ]] && [[ ! $REPO =~ ^ssh://git@ ]]; then
        die "--repo ne doit contenir aucun identifiant (utiliser --ssh-key ou GITHUB_TOKEN)"
    fi
    [[ $JOBS =~ ^[1-9][0-9]*$ ]] || die "--jobs invalide : $JOBS"
    size_to_mib "$SWAP_SIZE" >/dev/null || die "--swap-size invalide : $SWAP_SIZE (ex. 3G, 2048M)"
    # Le source est sous /var/lib/neo-build, /opt ou /srv : ProtectHome du
    # service de compilation cache /root et /home.
    path_ok "$SRC_DIR" "$BUILD_HOME" /opt /srv ||
        die "--src-dir invalide : chemin absolu sûr sous $BUILD_HOME, /opt ou /srv"
    case $SRC_DIR in "$TARGET_DIR" | "$TARGET_DIR"/* | "$CARGO_HOME_B"* | "$RUSTUP_HOME_B"* | "$HOME_B"* | "$BUILD_HOME/out" | "$BUILD_HOME/out"/*)
        die "--src-dir ne doit pas être dans target, .cargo, .rustup, home ou out" ;;
    esac
    path_ok "$OUT_DIR" /root /opt /srv /home /var/lib ||
        die "--out-dir invalide : chemin absolu sûr sous /root, /opt, /srv, /home ou /var/lib"
    case $OUT_DIR in
        "$BUILD_HOME" | "$TARGET_DIR" | "$TARGET_DIR"/* | "$SRC_DIR" | "$SRC_DIR"/* | "$CARGO_HOME_B"* | "$RUSTUP_HOME_B"* | "$HOME_B"* | "$BUILD_HOME/src"* | \
            /var/lib/neo | /var/lib/neo/* | /var/lib/neo-tools | /var/lib/neo-tools/*)
            die "--out-dir ne doit pas être l'état du service, le dossier de travail, target, rustup/cargo ni le source"
            ;;
    esac
    case $SRC_DIR/ in "$OUT_DIR"/*) die "--src-dir ne doit pas être dans --out-dir" ;; esac
    case $BUILD_HOME/ in "$OUT_DIR"/*) die "--out-dir contient le dossier de travail : refus" ;; esac
    if [ -n "$SSH_KEY" ]; then
        case $SSH_KEY in /*) ;; *) die "--ssh-key doit être un chemin absolu" ;; esac
        case $SSH_KEY in *[[:space:]\'\"\\\$\`\;\&\|\<\>\*\?\(\)]*) die "--ssh-key : caractères interdits dans le chemin" ;; esac
    fi
}

# ---------------------------------------------------- nettoyage (traps)
stop_heartbeat() {
    if [ -n "$HB_PID" ]; then
        kill "$HB_PID" 2>/dev/null || true
        wait "$HB_PID" 2>/dev/null || true
        HB_PID=""
    fi
}

# Arrête la compilation en cours (service transitoire ou processus de repli).
stop_build() {
    if [ -n "$BUILD_UNIT" ]; then
        systemctl stop "$BUILD_UNIT" >/dev/null 2>&1 || true
        BUILD_UNIT=""
    fi
    if [ -n "$BUILD_PID" ]; then
        pkill -TERM -P "$BUILD_PID" 2>/dev/null || true
        kill "$BUILD_PID" 2>/dev/null || true
        BUILD_PID=""
    fi
}

release_swap() {
    [ "$SWAP_CREATED" = 1 ] || return 0
    SWAP_CREATED=0
    if swapoff "$SWAP_FILE" 2>/dev/null || ! grep -q "^$SWAP_FILE " /proc/swaps 2>/dev/null; then
        rm -f -- "$SWAP_FILE"
        say "swap temporaire $SWAP_FILE retiré"
    else
        say "swapoff a échoué ; à la main : swapoff $SWAP_FILE && rm -f $SWAP_FILE"
    fi
}

restore_service() {
    [ "$STOPPED_SVC" = 1 ] || return 0
    STOPPED_SVC=0
    if systemctl start "$SERVICE" 2>/dev/null; then
        say "service $SERVICE redémarré"
    else
        say "impossible de redémarrer $SERVICE : systemctl start $SERVICE"
    fi
}

remove_tmpd() {
    if [ -n "$TMPD" ]; then
        case $TMPD in
            /tmp/neo-build.* | /var/tmp/neo-build.*) rm -rf -- "$TMPD" ;;
        esac
        TMPD=""
    fi
}

remove_stage() {
    if [ -n "$STAGE" ]; then
        case $STAGE in "$OUT_DIR".neo-new) rm -rf -- "$STAGE" ;; esac
        STAGE=""
    fi
}

# Le trap EXIT s'exécute avec set -e hérité : on le coupe d'abord, on ignore
# SIGPIPE/SIGHUP (session SSH tombée), et les actions passent avant tout message.
cleanup() {
    local rc=$?
    set +e
    trap '' PIPE HUP INT TERM # un second signal ne doit pas interrompre la restauration
    trap - EXIT
    stop_heartbeat
    stop_build
    restore_service
    release_swap
    remove_tmpd
    remove_stage
    exit "$rc"
}

# ------------------------------------------------ exécution à environnement réduit
# Efface tout ce qui est exporté, sauf PATH, TERM et les variables de proxy.
clean_env() {
    local v
    while IFS= read -r v; do
        case $v in
            PATH | TERM | _ | http_proxy | https_proxy | no_proxy | HTTP_PROXY | HTTPS_PROXY | NO_PROXY | ALL_PROXY) ;;
            *) unset -v "$v" 2>/dev/null || true ;;
        esac
    done < <(compgen -e)
}

# as_build DIR [VAR=val ...] -- COMMANDE... (BUILD_PRE : préfixe optionnel)
as_build() {
    local dir=$1 kv
    shift
    local -a ev=()
    while [ $# -gt 0 ] && [ "$1" != -- ]; do
        ev+=("$1")
        shift
    done
    [ $# -gt 0 ] || die "as_build : « -- » manquant"
    shift
    if [ "$DRY" = 1 ]; then
        printf '[plan]      + (dans %s)' "$dir"
        printf ' %q' ${ev[@]+"${ev[@]}"} ${BUILD_PRE[@]+"${BUILD_PRE[@]}"} "$@"
        printf '\n'
        return 0
    fi
    (
        clean_env
        export HOME="$HOME_B" LC_ALL=C RUSTUP_HOME="$RUSTUP_HOME_B" CARGO_HOME="$CARGO_HOME_B"
        export PATH="$CARGO_HOME_B/bin:/usr/local/bin:/usr/bin:/bin"
        for kv in ${ev[@]+"${ev[@]}"}; do export "$kv"; done
        cd "$dir"
        exec ${BUILD_PRE[@]+"${BUILD_PRE[@]}"} "$@"
    )
}

# git sur l'arbre source, avec le compte courant.
git_root() {
    if [ "$DRY" = 1 ]; then
        printf '[plan]      + git -C %q' "$SRC_DIR"
        printf ' %q' "$@"
        printf '\n'
        return 0
    fi
    (
        local kv
        export GIT_TERMINAL_PROMPT=0
        for kv in ${GITX[@]+"${GITX[@]}"}; do export "$kv"; done
        exec git -C "$SRC_DIR" "$@"
    )
}

# ---------------------------------------------------------------- préflight
detect_machine() {
    RAM_KB=$(meminfo_kb MemTotal)
    SWAP_KB=$(meminfo_kb SwapTotal)
    NCPU=$(nproc 2>/dev/null || echo 2)
    if [ "$RAM_KB" -eq 0 ]; then
        RAM_KB=1048576
        info "RAM inconnue : hypothèse d'un VPS de 1 Gio pour le plan"
    fi
    [ "$NCPU" -ge 1 ] || NCPU=2
}

install_missing_tools() {
    local missing=() t
    for t in git curl cc make tar od df awk sha256sum install systemd-run systemctl ionice swapon mkswap runuser flock; do
        have "$t" || missing+=("$t")
    done
    [ "${#missing[@]}" -eq 0 ] && {
        ok "outils requis présents (git curl cc make tar systemd-run ...)"
        return 0
    }
    warn "outils manquants : ${missing[*]}"
    local id_like=""
    [ -r /etc/os-release ] && id_like=$(. /etc/os-release && printf '%s %s' "${ID:-}" "${ID_LIKE:-}")
    case $id_like in
        *debian* | *ubuntu*) ;;
        *) die "installer à la main : ${missing[*]} (installation automatique : Debian/Ubuntu seulement)" ;;
    esac
    have apt-get || die "apt-get introuvable : installer à la main ${missing[*]}"
    ask "Installer build-essential git curl ca-certificates pkg-config (apt-get) ?" ||
        die "outils manquants, refusé"
    run apt-get update -q
    run env DEBIAN_FRONTEND=noninteractive apt-get install -y build-essential git curl ca-certificates pkg-config
    if [ "$DRY" != 1 ]; then
        for t in "${missing[@]}"; do
            have "$t" || die "outil toujours absent après apt-get : $t"
        done
    fi
}

check_cgroup() {
    if [ "$NO_SCOPE" = 1 ]; then
        warn "--no-scope : compilation SANS limite de mémoire ni de CPU ni isolation ; la machine peut saturer"
        return 0
    fi
    [ "$(stat -fc %T /sys/fs/cgroup 2>/dev/null)" = cgroup2fs ] ||
        die "cgroup v2 requis pour borner la compilation (/sys/fs/cgroup n'est pas cgroup2fs) ; --no-scope pour passer outre, à vos risques"
    grep -qw memory /sys/fs/cgroup/cgroup.controllers 2>/dev/null ||
        die "le contrôleur mémoire n'est pas actif dans cgroup v2 ; --no-scope pour passer outre, à vos risques"
    ok "cgroup v2 avec contrôleur mémoire"
}

preflight() {
    step "Préflight"
    if [ "${NEO_BUILD_SKIP_PREFLIGHT:-0}" = 1 ]; then
        [ "$DRY" = 1 ] || die "NEO_BUILD_SKIP_PREFLIGHT=1 n'est accepté qu'avec --dry-run"
        skip "contrôles root/Linux/x86_64/systemd/cgroup v2/disque ignorés (plan seulement)"
        detect_machine
        info "à vérifier sur le VPS : root, x86_64, systemd, cgroup v2 + mémoire, >= 8 Gio libres, outils git curl cc make tar"
        return 0
    fi
    [ "$(id -u)" = 0 ] || die "à lancer en root (sudo ./build-on-vps.sh)"
    [ "$(uname -s)" = Linux ] || die "Linux requis (ici : $(uname -s))"
    local arch
    arch=$(uname -m)
    if [ "$arch" != x86_64 ] && [ "$ALLOW_ARCH" != 1 ]; then
        die "architecture $arch : x86_64 attendu (--allow-other-arch pour passer outre)"
    fi
    [ -d /run/systemd/system ] || die "systemd n'est pas le gestionnaire d'init de cette machine"
    ok "root, Linux $arch, systemd"
    check_cgroup
    install_missing_tools
    detect_machine
    local free_kb need_kb swap_mib
    free_kb=$(disk_free_kb "$BUILD_HOME")
    [[ $free_kb =~ ^[0-9]+$ ]] || die "lecture de l'espace libre impossible sous $BUILD_HOME (df)"
    need_kb=$MIN_DISK_KB
    swap_mib=$(swap_need_mib "$SWAP_KB" "$SWAP_SIZE")
    if [ "$swap_mib" -gt 0 ] && [ ! -e "$SWAP_FILE" ] && [ "$(fs_dev "$BUILD_HOME")" = "$(fs_dev "$(dirname "$SWAP_FILE")")" ]; then
        need_kb=$((need_kb + swap_mib * 1024))
        info "le fichier de swap (${swap_mib} Mio) est sur le même système de fichiers : compté dans l'espace requis"
    fi
    if [ "$free_kb" -lt "$need_kb" ]; then
        die "disque insuffisant sous $BUILD_HOME : $((free_kb / 1024)) Mio libres, $((need_kb / 1024)) Mio requis"
    fi
    ok "disque : $((free_kb / 1024)) Mio libres (>= $((need_kb / 1024)) Mio requis)"
    info "RAM : $((RAM_KB / 1024)) Mio ; swap existant : $((SWAP_KB / 1024)) Mio ; CPU : $NCPU"
}

# -------------------------------------------------------- dossier de travail
# Refuse un chemin dont un composant est un lien symbolique, ou dont un
# composant existant n'est pas à root ou est inscriptible par le groupe/autres.
secure_path() { # CHEMIN ÉTIQUETTE
    local p=$1 label=$2 cur="" part mode owner
    local IFS=/
    # shellcheck disable=SC2086
    set -- $p
    unset IFS
    for part in "$@"; do
        [ -n "$part" ] || continue
        cur=$cur/$part
        [ -e "$cur" ] || continue
        [ ! -L "$cur" ] || die "$label : $cur est un lien symbolique (refus)"
        owner=$(file_uid "$cur")
        mode=$(file_mode "$cur")
        [ "$owner" = 0 ] || die "$label : $cur n'appartient pas à root (uid $owner)"
        case ${mode: -2:1} in 2 | 3 | 6 | 7) die "$label : $cur est inscriptible par le groupe (mode $mode)" ;; esac
        case ${mode: -1} in 2 | 3 | 6 | 7) die "$label : $cur est inscriptible par les autres (mode $mode)" ;; esac
    done
}

setup_workdir() {
    step "Dossier de travail ($BUILD_HOME, compte $(id -un))"
    run install -d -m 0700 "$BUILD_HOME" "$TARGET_DIR" "$HOME_B"
    if [ "$DRY" != 1 ]; then
        chmod 0700 "$BUILD_HOME"
        secure_path "$BUILD_HOME" "dossier de travail"
        secure_path "$SRC_DIR" "--src-dir"
        secure_path "$OUT_DIR" "--out-dir"
        exec 9>"$LOCK"
        flock -n 9 || die "une autre compilation est en cours (verrou $LOCK)"
    else
        plan "verrou flock sur $LOCK (une seule compilation à la fois)"
    fi
    info "rustup : $RUSTUP_HOME_B ; cargo : $CARGO_HOME_B ; cache de compilation : $TARGET_DIR"
}

# ------------------------------------------------------------------- source
# Authentification par défaut : si gh est connecté, il sert de credential
# helper à CHAQUE commande git réseau (le helper de `gh repo clone` ne dure
# que le temps du clone).
default_git_env() {
    GITX=()
    if have gh && gh auth status >/dev/null 2>&1; then
        GITX=("GIT_CONFIG_COUNT=2"
            "GIT_CONFIG_KEY_0=credential.https://github.com.helper" "GIT_CONFIG_VALUE_0="
            "GIT_CONFIG_KEY_1=credential.https://github.com.helper" "GIT_CONFIG_VALUE_1=!gh auth git-credential")
        info "gh est connecté : utilisé comme credential helper pour git"
    fi
}

activate_fallback() { # renvoie 1 s'il n'y a aucun repli configuré
    if [ -n "$SSH_KEY" ]; then
        [ -r "$SSH_KEY" ] || die "--ssh-key illisible : $SSH_KEY"
        GITX=("GIT_SSH_COMMAND=ssh -i $(printf '%q' "$SSH_KEY") -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new -o BatchMode=yes")
        FETCH_URL=$(to_ssh "$(to_https "$REPO")")
        info "repli : clé SSH $SSH_KEY"
        return 0
    fi
    if [ -n "$GIT_TOKEN" ]; then
        # Le jeton ne vit que dans l'environnement du processus git (jamais en
        # argument ni dans l'URL ni sur disque) ; le script askpass n'en contient
        # pas la valeur et est supprimé par le trap de sortie. Les credential
        # helpers (globaux et propres à github.com) sont neutralisés.
        TMPD=$(mktemp -d /tmp/neo-build.XXXXXX)
        chmod 700 "$TMPD"
        {
            printf '%s\n' '#!/bin/sh'
            # shellcheck disable=SC2016
            printf '%s\n' 'case "$1" in Username*) printf "%s\n" x-access-token ;; *) printf "%s\n" "$NEO_GIT_TOKEN" ;; esac'
        } >"$TMPD/askpass"
        chmod 700 "$TMPD/askpass"
        GITX=("GIT_ASKPASS=$TMPD/askpass" "NEO_GIT_TOKEN=$GIT_TOKEN"
            "GIT_CONFIG_COUNT=2"
            "GIT_CONFIG_KEY_0=credential.helper" "GIT_CONFIG_VALUE_0="
            "GIT_CONFIG_KEY_1=credential.https://github.com.helper" "GIT_CONFIG_VALUE_1=")
        FETCH_URL=$(to_https "$REPO")
        info "repli : jeton GITHUB_TOKEN via GIT_ASKPASS transitoire (valeur jamais affichée)"
        return 0
    fi
    return 1
}

fetch_once() {
    if is_sha "$REF"; then
        local -a un=()
        [ -f "$SRC_DIR/.git/shallow" ] && un=(--unshallow)
        git_root fetch -q ${un[@]+"${un[@]}"} "$FETCH_URL" '+refs/heads/*:refs/remotes/origin/*' '+refs/tags/*:refs/tags/*'
    else
        git_root fetch -q --depth 1 "$FETCH_URL" "$REF"
    fi
}

die_auth() {
    die "récupération impossible. Dépôt privé : vérifier l'authentification du compte courant (gh auth login, credential helper, clé SSH), ou relancer avec --ssh-key FILE (clé de déploiement) ou GITHUB_TOKEN=... (sudo --preserve-env=GITHUB_TOKEN) ; sinon vérifier --repo et --ref"
}

fetch_source() {
    step "Source ($REF)"
    if [ "$DRY" = 1 ]; then
        plan "dossier $SRC_DIR (root, 0700) ; git init + remote add (URL simple, sans identifiants) ; marqueur $MARKER_SRC"
        plan "authentification : gh comme credential helper de chaque commande git si gh est connecté, sinon git tel quel"
    else
        if [ -e "$SRC_DIR" ] && [ "$(file_uid "$SRC_DIR")" != "$(id -u)" ]; then
            die "$SRC_DIR n'appartient pas au compte courant : refus"
        fi
        install -d -m 0700 "$SRC_DIR"
        chmod 0700 "$SRC_DIR"
        if [ -f "$SRC_DIR/$MARKER_SRC" ]; then
            :
        elif [ -n "$(ls -A "$SRC_DIR")" ]; then
            die "$SRC_DIR n'est pas vide et n'a pas été créé par ce script (marqueur $MARKER_SRC absent) : refus, pour ne rien détruire (checkout -f, reset --hard, clean). Choisir un autre --src-dir"
        fi
        default_git_env
    fi
    if [ "$DRY" = 1 ] || [ ! -f "$SRC_DIR/$MARKER_SRC" ]; then
        git_root init -q
        git_root remote add origin "$REPO"
        [ "$DRY" = 1 ] || : >"$SRC_DIR/$MARKER_SRC"
    fi
    # l'URL enregistrée ne doit contenir aucun identifiant
    if [ "$DRY" != 1 ]; then
        local cur
        cur=$(git_root remote get-url origin)
        if [[ $cur =~ ^[a-z]+://[^/]*@ ]] && [[ ! $cur =~ ^ssh://git@ ]]; then
            cur=$(printf '%s' "$cur" | sed 's#^\([a-z]*://\)[^/@]*@#\1#')
            git_root remote set-url origin "$cur"
            warn "identifiants retirés de l'URL du remote origin"
        fi
        REPO=$cur
    fi
    # Le numéro de version n'est écrit que sous les tags : une branche se croirait plus ancienne qu'elle n'est.
    if [ "$REF_GIVEN" = 0 ]; then
        if [ "$DRY" = 1 ]; then
            plan "sans --ref : dernière version stable (git ls-remote --tags), sinon main"
        else
            local last
            last=$(git_root ls-remote --tags "$REPO" 2>/dev/null | sed -n 's#.*refs/tags/\(v[0-9]*\.[0-9]*\.[0-9]*\)$#\1#p' | sort -V | tail -n1 || true)
            if [ -n "$last" ] && valid_ref "$last"; then REF=$last; info "version $REF"; fi
        fi
    fi
    if ! fetch_once; then
        warn "git fetch a échoué avec l'authentification en place"
        if activate_fallback; then
            fetch_once || die_auth
        else
            die_auth
        fi
    fi
    if is_sha "$REF"; then
        git_root checkout -q -f --detach "$REF^{commit}"
    else
        git_root checkout -q -f --detach FETCH_HEAD
    fi
    git_root reset -q --hard
    git_root clean -q -ffdx
    GIT_TOKEN="" # plus aucun besoin réseau authentifié après le fetch
    GITX=()
    if [ "$DRY" = 1 ]; then
        SHA="(commit connu après la récupération)"
        plan "lecture de rust-toolchain.toml (hypothèse : $CHANNEL)"
    else
        SHA=$(git_root rev-parse HEAD)
        [ -f "$SRC_DIR/Cargo.toml" ] || die "Cargo.toml absent de $SRC_DIR : mauvais dépôt ou ref ?"
        local ch
        ch=$(toolchain_channel "$SRC_DIR/rust-toolchain.toml" 2>/dev/null || true)
        [ -z "$ch" ] || CHANNEL=$ch
        [[ $CHANNEL =~ ^[0-9]+\.[0-9]+(\.[0-9]+)?$ ]] || die "canal Rust non épinglé numériquement : $CHANNEL"
    fi
    okr "commit $SHA ; chaîne Rust $CHANNEL"
    info "dépôt : $REPO (sans identifiants)"
}

# -------------------------------------------------------------------- rustup
setup_rust() {
    step "Chaîne Rust $CHANNEL (rustup, profil minimal, sous $BUILD_HOME)"
    local init=$BUILD_HOME/rustup-init.sh
    if [ "$DRY" != 1 ] && [ -x "$CARGO_HOME_B/bin/rustup" ]; then
        skip "rustup déjà installé ($CARGO_HOME_B)"
    else
        as_build "$BUILD_HOME" -- curl --proto '=https' --tlsv1.2 -sSf -o "$init" https://sh.rustup.rs
        if [ "$DRY" != 1 ]; then
            [ -s "$init" ] && [ "$(head -c 2 "$init")" = '#!' ] || die "script rustup inattendu : $init"
        fi
        as_build "$BUILD_HOME" -- sh "$init" -y --profile minimal --default-toolchain none --no-modify-path
        run rm -f -- "$init"
    fi
    # Pas de clippy ni rustfmt : le build ne les utilise pas (RUSTUP_TOOLCHAIN
    # prend le pas sur rust-toolchain.toml, qui les demanderait).
    as_build "$BUILD_HOME" -- "$CARGO_HOME_B/bin/rustup" toolchain install "$CHANNEL" --profile minimal --no-self-update
    okr "toolchain $CHANNEL prête"
}

# --------------------------------------------------------------------- swap
swap_in_use() { grep -q "^$SWAP_FILE " /proc/swaps 2>/dev/null; }

make_swapfile() { # MIO alloc|dd
    local mib=$1 mode=$2
    rm -f -- "$SWAP_FILE"
    if [ "$mode" = alloc ]; then
        (umask 077 && fallocate -l "${mib}M" "$SWAP_FILE")
    else
        (umask 077 && : >"$SWAP_FILE")
        chattr +C "$SWAP_FILE" 2>/dev/null || true # btrfs : pas de COW
        dd if=/dev/zero of="$SWAP_FILE" bs=1M count="$mib" status=none
    fi
    chmod 600 "$SWAP_FILE"
    mkswap -q "$SWAP_FILE" >/dev/null
}

setup_swap() {
    step "Swap temporaire (total visé : $SWAP_SIZE)"
    if [ "$DRY" = 1 ]; then
        plan "si le swap total < $SWAP_SIZE et $SWAP_FILE absent : fichier du seul manque (>= 512 Mio) : fallocate (repli dd, btrfs/xfs), chmod 600, mkswap, swapon"
        plan "refus d'un fichier de swap sur tmpfs ; le swap existant n'est jamais touché"
        plan "suppression en fin de script (swapoff + rm), aussi sur erreur, Ctrl-C, SIGTERM ou coupure SSH (SIGKILL : swapoff $SWAP_FILE && rm $SWAP_FILE à la main)"
        return 0
    fi
    if [ -e "$SWAP_FILE" ]; then
        if swap_in_use; then
            SWAP_CREATED=1
            skip "$SWAP_FILE déjà actif (reste d'un lancement interrompu) : repris, supprimé en fin de script"
            SWAP_KB=$(meminfo_kb SwapTotal)
            return 0
        fi
        rm -f -- "$SWAP_FILE"
    fi
    local mib
    mib=$(swap_need_mib "$SWAP_KB" "$SWAP_SIZE")
    if [ "$mib" -eq 0 ]; then
        skip "swap existant suffisant ($((SWAP_KB / 1024)) Mio)"
        return 0
    fi
    local fstype free_kb
    fstype=$(stat -f -c %T "$(dirname "$SWAP_FILE")")
    case $fstype in tmpfs | ramfs) die "$(dirname "$SWAP_FILE") est sur $fstype : swap impossible" ;; esac
    free_kb=$(disk_free_kb "$(dirname "$SWAP_FILE")")
    [[ $free_kb =~ ^[0-9]+$ ]] || die "lecture de l'espace libre impossible (df)"
    [ "$free_kb" -ge $((mib * 1024 + 1048576)) ] ||
        die "pas assez de place pour le swap : $((free_kb / 1024)) Mio libres, $((mib + 1024)) Mio requis"
    SWAP_CREATED=1 # avant la création : le trap nettoie un fichier partiel
    if make_swapfile "$mib" alloc && swapon "$SWAP_FILE" 2>/dev/null; then
        :
    else
        warn "fallocate/swapon impossible ici (btrfs/xfs ?) : repli sur dd (plus lent)"
        swapoff "$SWAP_FILE" 2>/dev/null || true
        make_swapfile "$mib" dd
        swapon "$SWAP_FILE"
    fi
    SWAP_KB=$(meminfo_kb SwapTotal)
    ok "swap temporaire $SWAP_FILE (${mib} Mio) actif (swap total : $((SWAP_KB / 1024)) Mio)"
}

# ------------------------------------------------------------------ service
stop_service() {
    step "Service $SERVICE"
    if [ "$NO_STOP" = 1 ]; then
        skip "--no-stop : le service reste en marche (risque de manque de RAM)"
        return 0
    fi
    if [ "$DRY" = 1 ]; then
        plan "si $SERVICE est actif : systemctl stop $SERVICE (il sera relancé en fin de script, même en cas d'échec) ; neo-tools n'est pas touché"
        return 0
    fi
    if systemctl is-active --quiet "$SERVICE"; then
        warn "ARRÊT du service $SERVICE pendant la compilation, pour libérer la RAM (relancé ensuite)"
        STOPPED_SVC=1 # avant l'arrêt : le trap relance même si l'arrêt échoue à moitié
        systemctl stop "$SERVICE"
    else
        skip "$SERVICE n'est pas actif"
    fi
}

# -------------------------------------------------------------------- build
heartbeat() {
    local t0=$SECONDS parent=$$
    (
        exec 9>&- # ne pas garder le verrou flock
        while kill -0 "$parent" 2>/dev/null; do
            sleep 60 </dev/null >/dev/null 2>&1
            kill -0 "$parent" 2>/dev/null || exit 0
            printf '[build]     en cours depuis %d min ; RAM dispo %d Mio, swap libre %d Mio ; %s\n' \
                $(((SECONDS - t0) / 60)) "$(($(meminfo_kb MemAvailable) / 1024))" "$(($(meminfo_kb SwapFree) / 1024))" \
                "$(tail -n 1 "$LOG" 2>/dev/null | cut -c1-80)" 2>/dev/null || exit 0
        done
    ) &
    HB_PID=$!
}

looks_like_oom() { # CODE
    [ "$1" = 137 ] && return 0
    grep -Eqi 'signal: 9|SIGKILL|out of memory|Killed|result: oom-kill|status=9' "$LOG" 2>/dev/null && return 0
    dmesg 2>/dev/null | tail -n 200 | grep -Eqi 'out of memory|oom-kill' && return 0
    return 1
}

systemd_version() {
    local v
    v=$(systemctl --version 2>/dev/null | awk 'NR == 1 { print $2 }')
    [[ $v =~ ^[0-9]+$ ]] || v=0
    printf '%s' "$v"
}

# Propriétés de durcissement du service de build, une par ligne, selon la version
# de systemd (RestrictSUIDSGID/ProtectHostname : 242 ; PrivateMounts : 239 ;
# ProtectProc=invisible n'est volontairement pas utilisé : absent avant 247 et
# sans effet pour l'uid 0).
hardening_props() { # VERSION
    local v=$1
    printf '%s\n' ProtectHome=true ProtectSystem=strict PrivateTmp=true NoNewPrivileges=yes \
        CapabilityBoundingSet= LockPersonality=yes ProtectKernelTunables=yes \
        ProtectKernelModules=yes ProtectControlGroups=yes
    if [ "$v" -ge 242 ]; then printf '%s\n' RestrictSUIDSGID=yes ProtectHostname=yes; fi
    if [ "$v" -ge 239 ]; then printf '%s\n' PrivateMounts=yes; fi
    return 0
}

# Chemins rendus inaccessibles au build (le préfixe - ignore les absents).
# Jamais tout /run/systemd : le stub DNS (resolv.conf) y vit sur Ubuntu.
hidden_paths() {
    local h="-/root/.ssh -/root/.config/gh -/root/.config/git -/root/.git-credentials -/root/.netrc"
    h="$h -/var/lib/neo -/var/lib/neo-tools -/etc/shadow -/etc/gshadow -/etc/ssh -/etc/sudoers -/etc/sudoers.d"
    h="$h -/run/systemd/private -/run/dbus/system_bus_socket"
    [ -z "$SSH_KEY" ] || h="$h -$SSH_KEY"
    printf '%s' "$h"
}

# Variables d'environnement du build : strict nécessaire, valeurs non secrètes.
build_env() {
    printf '%s\n' "PATH=$CARGO_HOME_B/bin:/usr/local/bin:/usr/bin:/bin" "HOME=$HOME_B" "CARGO_HOME=$CARGO_HOME_B" \
        "RUSTUP_HOME=$RUSTUP_HOME_B" "CARGO_TARGET_DIR=$TARGET_DIR" "RUSTUP_TOOLCHAIN=$CHANNEL" \
        "CARGO_BUILD_JOBS=$JOBS" CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never TERM=dumb LC_ALL=C
}

build() {
    step "Compilation (cargo build --release --locked)"
    local cap high quota swapcap
    cap=$(mem_cap_mib "$RAM_KB")
    high=$(mem_high_mib "$RAM_KB")
    quota=$(cpu_quota_pct "$NCPU")
    swapcap=$((SWAP_KB / 1024))
    if [ "$DRY" = 1 ]; then # le swap temporaire n'existe pas encore : valeur prévue
        local want
        want=$(size_to_mib "$SWAP_SIZE")
        [ "$swapcap" -ge "$want" ] || swapcap=$want
    fi
    local -a cargo=("$CARGO_HOME_B/bin/cargo" build --release --locked -p neo-server -p neo-tools -p neo-cli)
    local -a unit=() kv
    local hidden sdv hp
    hidden=$(hidden_paths)
    sdv=$(systemd_version)
    if [ "$DRY" = 1 ] && [ "$sdv" = 0 ]; then sdv=247; fi # plan hors cible : version supposée
    if [ "$NO_SCOPE" = 1 ]; then
        info "SANS limites systemd (--no-scope) ; jobs=$JOBS, nice 19, ionice idle, journal : $LOG"
    else
        BUILD_UNIT=neo-build-$$.service
        unit=(systemd-run --wait --pipe --collect "--unit=${BUILD_UNIT%.service}" "--working-directory=$SRC_DIR"
            -p "MemoryMax=${cap}M" -p "MemoryHigh=${high}M" -p "MemorySwapMax=${swapcap}M" -p "CPUQuota=${quota}%"
            -p Nice=19 -p IOSchedulingClass=idle
            -p "ReadWritePaths=$TARGET_DIR $CARGO_HOME_B $RUSTUP_HOME_B $HOME_B"
            -p "InaccessiblePaths=$hidden")
        while IFS= read -r hp; do unit+=(-p "$hp"); done < <(hardening_props "$sdv")
        while IFS= read -r kv; do unit+=("--setenv=$kv"); done < <(build_env)
        for kv in http_proxy https_proxy no_proxy HTTP_PROXY HTTPS_PROXY NO_PROXY ALL_PROXY; do
            [ -z "${!kv:-}" ] || unit+=("--setenv=$kv") # nom seul : valeur prise dans l'environnement, hors argv
        done
        unit+=(--)
        info "service systemd transitoire $BUILD_UNIT : MemoryMax=${cap}M MemoryHigh=${high}M MemorySwapMax=${swapcap}M CPUQuota=${quota}%"
        info "isolation (systemd $sdv) : système en lecture seule, /root et /home cachés, secrets du serveur et identifiants git inaccessibles, aucune capacité, environnement réduit ; le build garde l'uid 0 (résiduel, voir --help)"
        info "jobs=$JOBS, nice 19, ionice idle, journal : $LOG"
    fi
    info "durée inconnue (dépend du VPS) ; un battement de coeur est affiché chaque minute"
    if [ "$DRY" = 1 ]; then
        printf '[plan]      +'
        if [ "$NO_SCOPE" = 1 ]; then
            printf ' (dans %q, env réduit) nice -n 19 ionice -c 3' "$SRC_DIR"
        else
            printf ' %q' "${unit[@]}"
        fi
        printf ' %q' "${cargo[@]}"
        printf '\n'
        BUILD_UNIT=""
        return 0
    fi
    (umask 077 && : >"$LOG")
    chmod 0600 "$LOG"
    heartbeat
    # Le build tourne en arrière-plan et le script l'attend avec `wait` : un
    # signal (TERM, HUP, INT) interrompt l'attente aussitôt et le trap arrête le build.
    (
        set +e
        if [ "$NO_SCOPE" = 1 ]; then
            as_build "$SRC_DIR" "CARGO_TARGET_DIR=$TARGET_DIR" "RUSTUP_TOOLCHAIN=$CHANNEL" "CARGO_BUILD_JOBS=$JOBS" \
                CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never -- nice -n 19 ionice -c 3 "${cargo[@]}" 2>&1 | tee -a "$LOG"
        else
            "${unit[@]}" "${cargo[@]}" 2>&1 | tee -a "$LOG"
        fi
        exit "${PIPESTATUS[0]}"
    ) &
    BUILD_PID=$!
    local rc=0
    wait "$BUILD_PID" || rc=$?
    BUILD_PID=""
    BUILD_UNIT=""
    stop_heartbeat
    if [ "$rc" != 0 ]; then
        printf '\n--- fin du journal (%s) ---\n' "$LOG"
        tail -n 40 "$LOG" || true
        if [ "$NO_SCOPE" != 1 ] && grep -Eqi 'unknown (assignment|lvalue)|failed to (start|set|run)|invalid argument|not supported' "$LOG"; then
            warn "systemd-run a peut-être refusé une propriété (systemd $(systemd_version)) : lire les lignes ci-dessus ; --no-scope en dernier recours (sans isolation)"
        fi
        if looks_like_oom "$rc"; then
            warn "la compilation semble avoir été tuée faute de mémoire (OOM, code $rc)"
            warn "relancer avec --swap-size 6G --jobs 1 ; le cache de $TARGET_DIR est réutilisé"
        fi
        die "compilation en échec (code $rc) ; relancer la même commande pour reprendre"
    fi
    ok "compilation terminée"
}

# -------------------------------------------------------------- installation
# Fichiers du kit, relatifs au dossier de sortie (mêmes que l'archive de scripts/package-release.sh).
KIT_FILES=""

install_kit() { # DOSSIER
    local d=$1 f
    [ -f "$SRC_DIR/deploy/install.sh" ] || die "kit introuvable dans le source : $SRC_DIR/deploy/install.sh"
    install -d -m 0755 "$d/deploy" "$d/deploy/sysusers.d" "$d/deploy/neo-tools.service.d"
    install -m 0755 "$SRC_DIR/deploy/install.sh" "$d/install.sh"
    install -m 0644 "$SRC_DIR"/deploy/*.service "$SRC_DIR"/deploy/*.socket "$d/deploy/"
    install -m 0755 "$SRC_DIR/deploy/neo-cli-wrapper.sh" "$SRC_DIR/deploy/neo-provision-profile.sh" "$d/deploy/"
    # Absent d'un commit antérieur (--ref) : install.sh s'en passe.
    if [ -f "$SRC_DIR/deploy/neo-agent-homes.sh" ]; then install -m 0755 "$SRC_DIR/deploy/neo-agent-homes.sh" "$d/deploy/"; fi
    if [ -f "$SRC_DIR/deploy/neo-agent-accounts.sh" ]; then install -m 0755 "$SRC_DIR/deploy/neo-agent-accounts.sh" "$d/deploy/"; fi
    if [ -f "$SRC_DIR/deploy/neo-share-setup.sh" ]; then install -m 0755 "$SRC_DIR/deploy/neo-share-setup.sh" "$d/deploy/"; fi
    if [ -f "$SRC_DIR/deploy/neo-update.sh" ]; then install -m 0755 "$SRC_DIR/deploy/neo-update.sh" "$d/deploy/"; fi
    install -m 0644 "$SRC_DIR/deploy/cli-credentials.yaml" "$d/deploy/"
    install -m 0644 "$SRC_DIR/deploy/migrate-from-hermes.sh" "$d/deploy/"
    install -m 0644 "$SRC_DIR/deploy/sysusers.d/neo.conf" "$d/deploy/sysusers.d/"
    install -m 0644 "$SRC_DIR"/deploy/neo-tools.service.d/*.example "$d/deploy/neo-tools.service.d/"
    KIT_FILES=$(cd "$d" && for f in install.sh deploy/*.service deploy/*.socket deploy/neo-cli-wrapper.sh \
        deploy/neo-agent-homes.sh deploy/neo-agent-accounts.sh deploy/neo-share-setup.sh deploy/neo-provision-profile.sh deploy/migrate-from-hermes.sh deploy/cli-credentials.yaml deploy/sysusers.d/neo.conf \
        deploy/neo-update.sh deploy/neo-tools.service.d/*.example; do
        [ -f "$f" ] || continue
        printf '%s ' "$f"
    done)
    ok "kit d'installation du commit (install.sh, deploy/) à côté des binaires"
}

install_outputs() {
    step "Binaires dans $OUT_DIR"
    local rel=$TARGET_DIR/release b rustc_v
    if [ "$DRY" = 1 ]; then
        plan "préparation dans $OUT_DIR.neo-new : $BINARIES (0755), install.sh et deploy/ du commit (unités, enveloppeur de la CLI, sysusers), SHA256SUMS, VERSION (ref, commit, rustc, date), marqueur $MARKER_OUT ; contrôle ELF x86-64"
        plan "puis remplacement en bloc : ancien dossier renommé en $OUT_DIR.neo-old, nouveau mis en place, ancien supprimé seulement après succès (repris au lancement suivant si interrompu) ; refus d'un dossier existant non créé par ce script"
        return 0
    fi
    for b in $BINARIES; do
        [ -x "$rel/$b" ] || die "binaire manquant après compilation : $rel/$b"
        if [ "$ALLOW_ARCH" = 1 ]; then elf_is_elf "$rel/$b" || die "$b n'est pas un ELF"; else
            elf_is_x86_64 "$rel/$b" || die "$b n'est pas un ELF x86-64"
        fi
    done
    ok "ELF vérifiés"
    local parent new old
    parent=$(dirname "$OUT_DIR")
    # jamais de chmod sur un dossier existant (BUILD_HOME reste en 0700)
    [ -d "$parent" ] || install -d -m 0755 "$parent"
    secure_path "$OUT_DIR" "--out-dir"
    if [ -e "$OUT_DIR" ] && [ ! -f "$OUT_DIR/$MARKER_OUT" ] && [ -n "$(ls -A "$OUT_DIR" 2>/dev/null)" ]; then
        die "$OUT_DIR existe, n'est pas vide et n'a pas été créé par ce script (marqueur $MARKER_OUT absent) : refus de le remplacer"
    fi
    new=$OUT_DIR.neo-new
    old=$OUT_DIR.neo-old
    # restes d'un lancement interrompu : noms exacts seulement
    rm -rf -- "$new"
    if [ -e "$old" ]; then
        if [ -e "$OUT_DIR" ]; then rm -rf -- "$old"; else mv -- "$old" "$OUT_DIR"; fi
    fi
    STAGE=$new
    install -d -m 0755 "$STAGE"
    for b in $BINARIES; do install -m 0755 "$rel/$b" "$STAGE/$b"; done
    # Le kit d'installation DU MÊME COMMIT (install.sh, unités, enveloppeur de la CLI, sysusers...) : install.sh
    # update --bin-dir en a besoin, et un install.sh copié seul sur le VPS n'a pas de deploy/ à côté.
    install_kit "$STAGE"
    if as_build "$SRC_DIR" -- deploy/rtk/fetch.sh "linux-$(uname -m)" "$TARGET_DIR/rtk" && [ -x "$TARGET_DIR/rtk/rtk" ]; then
        install -d -m 0755 "$STAGE/rtk"
        install -m 0755 "$TARGET_DIR/rtk/rtk" "$STAGE/rtk/rtk"
        install -m 0644 "$TARGET_DIR/rtk/LICENSE" "$TARGET_DIR/rtk/config.toml" "$STAGE/rtk/"
        KIT_FILES="$KIT_FILES rtk/rtk rtk/LICENSE rtk/config.toml"
    else
        warn "rtk indisponible : les sorties des commandes de l'agent ne seront pas raccourcies"
    fi
    rustc_v=$(as_build "$BUILD_HOME" "RUSTUP_TOOLCHAIN=$CHANNEL" -- "$CARGO_HOME_B/bin/rustc" --version)
    (
        cd "$STAGE"
        # shellcheck disable=SC2086
        sha256sum $BINARIES $KIT_FILES >SHA256SUMS
        printf 'ref=%s\ncommit=%s\nrustc=%s\ndate=%s\n' "$REF" "$SHA" "$rustc_v" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >VERSION
        : >"$MARKER_OUT"
        chmod 0644 SHA256SUMS VERSION "$MARKER_OUT"
    )
    if [ -e "$OUT_DIR" ]; then
        mv -- "$OUT_DIR" "$old"
        mv -- "$STAGE" "$OUT_DIR"
        rm -rf -- "$old"
    else
        mv -- "$STAGE" "$OUT_DIR"
    fi
    STAGE=""
    for b in $BINARIES; do
        printf '            %-18s %s\n' "$b" "$(du -h "$OUT_DIR/$b" | cut -f1)"
    done
    ok "binaires, SHA256SUMS et VERSION dans $OUT_DIR (commit $SHA)"
}

cleanup_target() {
    step "Nettoyage"
    if [ "$KEEP_TARGET" = 1 ]; then
        skip "--keep-target : cache conservé dans $TARGET_DIR"
    elif [ "$DRY" = 1 ]; then
        plan "vider $TARGET_DIR (plusieurs Go) et annoncer l'espace libéré"
    else
        local before
        before=$(du -sk "$TARGET_DIR" | cut -f1)
        [ "$TARGET_DIR" = /var/lib/neo-build/target ] || die "chemin target inattendu"
        find "$TARGET_DIR" -mindepth 1 -maxdepth 1 -exec rm -rf -- {} +
        ok "cache de compilation supprimé : $((before / 1024)) Mio libérés"
    fi
    info "rustup/cargo restent dans $CARGO_HOME_B et $RUSTUP_HOME_B (réutilisés au prochain build)"
    info "pour les retirer : rm -rf $CARGO_HOME_B $RUSTUP_HOME_B $SRC_DIR $TARGET_DIR $HOME_B (les binaires de $OUT_DIR restent)"
}

# Le compte de service ne reçoit que traversée/lecture/exécution, jamais d'écriture.
# Ordre : chmod de OUT_DIR d'abord, setfacl ensuite (le masque ACL n'est jamais
# laissé à --- par un chmod postérieur).
# Aucune ACL sur /root ni /home/X sans --allow-acl-on-home.
acl_target_forbidden() { # CHEMIN
    case $1 in /root | /home/*) [[ $1 != /home/*/* ]] && return 0 ;; esac
    return 1
}

grant_service_access() {
    step "Accès en lecture du compte $SVC_USER"
    if [ "$DRY" = 1 ]; then
        plan "si le compte $SVC_USER existe : OUT_DIR 0755 à root ; ACL u:$SVC_USER:r-x sur OUT_DIR et --x sur ses parents non traversables (setfacl), sinon chmod o+rx sur OUT_DIR seul ; jamais d'ACL sur /root ni /home/X sans --allow-acl-on-home ; vérification par runuser -u $SVC_USER -- test -x ; aucune écriture accordée"
        return 0
    fi
    if ! getent passwd "$SVC_USER" >/dev/null; then
        skip "compte $SVC_USER absent (créé par install.sh) : rien à faire"
        return 0
    fi
    chown root:root "$OUT_DIR"
    chmod 0755 "$OUT_DIR"
    local b=$OUT_DIR/neo-server cur="" part
    if ! runuser -u "$SVC_USER" -- test -x "$b" 2>/dev/null; then
        local IFS=/
        # shellcheck disable=SC2086
        set -- $OUT_DIR
        unset IFS
        for part in "$@"; do
            [ -n "$part" ] || continue
            cur=$cur/$part
            runuser -u "$SVC_USER" -- test -x "$cur" 2>/dev/null && continue
            if [ "$cur" != "$OUT_DIR" ] && acl_target_forbidden "$cur" && [ "$ALLOW_ACL_HOME" != 1 ]; then
                warn "$cur n'est pas traversable par $SVC_USER : ACL refusée sur un dossier personnel (--allow-acl-on-home pour l'accepter) ; choisir un --out-dir hors de /root et /home"
                break
            fi
            if have setfacl; then
                if [ "$cur" = "$OUT_DIR" ]; then setfacl -m "u:$SVC_USER:r-x" "$cur"; else setfacl -m "u:$SVC_USER:--x" "$cur"; fi
            elif [ "$cur" = "$OUT_DIR" ]; then
                chmod o+rx "$cur"
            else
                warn "$cur n'est pas traversable par $SVC_USER et setfacl est absent : choisir un --out-dir accessible (ex. /opt/neo-bin)"
            fi
        done
    fi
    if runuser -u "$SVC_USER" -- test -x "$b" 2>/dev/null; then
        ok "$SVC_USER peut exécuter $b"
    else
        warn "$SVC_USER ne peut pas exécuter $b (voir namei -m $b) ; sans conséquence pour install.sh, qui copie en root"
    fi
    if runuser -u "$SVC_USER" -- test -w "$OUT_DIR" 2>/dev/null || runuser -u "$SVC_USER" -- test -w "$b" 2>/dev/null; then
        die "$SVC_USER peut ÉCRIRE dans $OUT_DIR : refus (le service ne doit pas pouvoir modifier des binaires que root installe)"
    fi
    ok "$SVC_USER n'a aucun droit d'écriture sur $OUT_DIR"
}

then_update() {
    local inst=""
    # D'abord l'install.sh du commit compilé (posé avec son deploy/ à côté des binaires) : il va avec ces
    # binaires et ces unités, contrairement à une copie ancienne posée à côté de ce script.
    if [ "$DRY" != 1 ] && [ -f "$OUT_DIR/install.sh" ]; then
        inst=$OUT_DIR/install.sh
    elif [ -f "$SELF_DIR/install.sh" ]; then
        inst=$SELF_DIR/install.sh
    elif [ -f "$SELF_DIR/../deploy/install.sh" ]; then
        inst=$SELF_DIR/../deploy/install.sh
    fi
    local -a y=()
    [ "$YES" = 1 ] && y=(--yes)
    if [ "$THEN_UPDATE" = 1 ] && [ -n "$inst" ]; then
        step "Mise à jour des services"
        run bash "$inst" update --bin-dir "$OUT_DIR" ${y[@]+"${y[@]}"}
    else
        if [ "$THEN_UPDATE" = 1 ]; then
            warn "--then-update : install.sh introuvable à côté du script, LA MISE À JOUR N'A PAS ÉTÉ EXÉCUTÉE"
        fi
        printf '\nProchaine étape :\n  sudo %s update --bin-dir %s\n' "${inst:-./install.sh}" "$OUT_DIR"
    fi
}

# ---------------------------------------------------------------------- main
# Le jeton GITHUB_TOKEN est retiré de l'environnement par un re-exec : unset ne
# vide pas /proc/PID/environ. Il passe par un descripteur (3), jamais par argv.
isolate_token() {
    if [ -z "${NEO_BUILD_REEXEC:-}" ] && [ -n "${GITHUB_TOKEN:-}" ]; then
        exec 3< <(printf '%s' "$GITHUB_TOKEN")
        unset GITHUB_TOKEN
        NEO_BUILD_REEXEC=1 exec bash "$SELF" "$@"
    fi
    if [ -n "${NEO_BUILD_REEXEC:-}" ]; then
        IFS= read -r GIT_TOKEN <&3 || true
        exec 3<&-
        unset NEO_BUILD_REEXEC
    fi
}

main() {
    isolate_token "$@"
    parse_args "$@"
    trap cleanup EXIT
    trap 'exit 129' HUP
    trap 'exit 130' INT
    trap 'exit 143' TERM
    printf 'neo : compilation sur le VPS%s\n' "$([ "$DRY" = 1 ] && printf ' (--dry-run : rien ne sera modifié)')"
    printf '  ref        : %s\n  dépôt      : %s\n  source     : %s (0700, root)\n  sortie     : %s\n' "$REF" "$REPO" "$SRC_DIR" "$OUT_DIR"
    printf '  jobs       : %s ; swap total visé : %s\n' "$JOBS" "$SWAP_SIZE"
    if [ -n "$SSH_KEY" ]; then
        printf '  repli git  : clé SSH %s\n' "$SSH_KEY"
    elif [ -n "$GIT_TOKEN" ]; then
        printf '  repli git  : jeton GITHUB_TOKEN fourni (valeur jamais affichée)\n'
    fi
    printf '  conseil    : lancer dans tmux/screen (ou nohup) ; durée inconnue, un VPS de 1 Gio est lent\n'
    preflight
    if [ "$DRY" != 1 ]; then
        ask "Lancer la compilation sur cette machine ?" || die "annulé"
    fi
    setup_workdir
    fetch_source
    setup_rust
    setup_swap
    stop_service
    build
    release_swap
    restore_service
    install_outputs
    grant_service_access
    cleanup_target
    then_update
    printf '\nTerminé.\n'
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
