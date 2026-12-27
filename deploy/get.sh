#!/usr/bin/env bash
# Installe ou met à jour neo depuis la dernière release GitHub.
#
#   Première installation (VPS Linux x86_64 ou arm64), une seule commande :
#     curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tailscale-login EMAIL
#   Mise à jour, depuis la CLI :
#     neo update            (--check pour voir seulement, --tag vX.Y.Z ou vX.Y.Z-rc.N pour une version précise)
#   macOS (Apple Silicon ou Intel) : même commande sans sudo ; installe `neo` et `neo-server` dans ~/.local.
#
# Usage : get.sh [--tag vX.Y.Z] [--repo proprietaire/depot] [--check] [--force] [--download-only]
#                [--dir DOSSIER] [--prefix DOSSIER] [-- ARGUMENTS D'install.sh]
#   --check          dit s'il existe une version plus récente, n'installe rien
#   --force          réinstalle même si la version est déjà la dernière
#   --download-only  télécharge, vérifie, décompresse dans --dir (défaut ~/neo) et s'arrête
#   --prefix         macOS : où installer (défaut ~/.local : bin/ et share/neo/web)
#   après `--`       passé tel quel à install.sh (Linux), ex. --tailscale-login EMAIL
#
# Dépôt privé : `gh auth login` ou GH_TOKEN (lecture du dépôt). Rien n'est écrit sur le disque.
# Une installation Hermes-rust (≤ 0.61, l'ancien nom de neo) est reconnue et reprise : comptes, données et réglages
# deviennent neo, la commande `hermes` reste en lien. Les anciennes variables (HERMES_REPO, HERMES_PREFIX) valent encore.
# L'archive n'est installée qu'après vérification de son .sha256 puis du SHA256SUMS interne.
set -euo pipefail

REPO=${NEO_REPO:-${HERMES_REPO:-NikkoAKstd/neo}}
OLD_REPO=NikkoAKstd/hermes-rust # l'ancien nom du dépôt, essayé si le nouveau ne répond pas
API=${NEO_API:-https://api.github.com} # surchargé par scripts/test-get.sh seulement
TAG=
CHECK=0
FORCE=0
DOWNLOAD_ONLY=0
DIR=
PREFIX=${NEO_PREFIX:-${HERMES_PREFIX:-$HOME/.local}}
PASS=()

die() {
    printf 'get.sh: %s\n' "$*" >&2
    exit 1
}
info() { printf '== %s\n' "$*"; }

while [ $# -gt 0 ]; do
    case $1 in
        --tag) TAG=${2:?--tag demande une valeur}; shift 2 ;;
        --repo) REPO=${2:?--repo demande une valeur}; shift 2 ;;
        --dir) DIR=${2:?--dir demande une valeur}; shift 2 ;;
        --prefix) PREFIX=${2:?--prefix demande une valeur}; shift 2 ;;
        --check) CHECK=1; shift ;;
        --force) FORCE=1; shift ;;
        --download-only) DOWNLOAD_ONLY=1; shift ;;
        --) shift; PASS=("$@"); break ;;
        -h | --help)
            sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) die "argument inconnu : $1 (voir --help)" ;;
    esac
done
case $REPO in */*) ;; *) die "--repo : proprietaire/depot" ;; esac
case $TAG in '' | v[0-9]*) ;; *) die "--tag : vX.Y.Z" ;; esac
command -v curl >/dev/null 2>&1 || die "curl est requis"

# Image Docker ou sandbox : ses fichiers viennent de l'image, qu'on reconstruit ; installer ici échouerait ou serait perdu.
# Les images posent ce fichier repère (crates/server/src/updater.rs le lit aussi).
HOW=
# NEO_INSTALL_KIND : passé par `neo update` quand le binaire vient de Homebrew.
case ${NEO_INSTALL_KIND:-$(cat "${NEO_INSTALL_KIND_FILE:-/usr/local/share/neo/install-kind}" 2>/dev/null || true)} in
    homebrew) HOW="installation Homebrew : brew upgrade neo" ;;
    docker) HOW="image Docker : mettez l'image à jour et recréez le conteneur" ;;
    docker-sandbox) HOW="sandbox Docker : sur votre poste, recréez le sandbox depuis le dernier kit publié (docs/fr/installation/docker-sandboxes.md)" ;;
esac
if [ -n "$HOW" ] && [ "$CHECK" != 1 ] && [ "$DOWNLOAD_ONLY" != 1 ]; then die "pas de mise à jour ici ($HOW)"; fi

# Plateforme -> suffixe de l'archive.
SUFFIX=
case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) SUFFIX=x86_64-linux ;;
    Linux-aarch64 | Linux-arm64) SUFFIX=aarch64-linux ;;
    Darwin-arm64) SUFFIX=aarch64-macos ;;
    Darwin-x86_64) SUFFIX=x86_64-macos ;;
    # --check ne télécharge rien : il répond sur toute plateforme.
    *) [ "$CHECK" = 1 ] || die "plateforme non prise en charge : $(uname -s) $(uname -m) (Linux et macOS, x86_64 et arm64)" ;;
esac
OS=$(uname -s)

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi
}

# Jeton : variable d'environnement, sinon gh. Sans jeton : dépôt public seulement.
TOKEN=${GH_TOKEN:-${GITHUB_TOKEN:-}}
if [ -z "$TOKEN" ] && command -v gh >/dev/null 2>&1; then TOKEN=$(gh auth token 2>/dev/null || true); fi
gh_curl() {
    if [ -n "$TOKEN" ]; then
        curl -fsSL -H "Authorization: Bearer $TOKEN" "$@"
    else
        curl -fsSL "$@"
    fi
}

if [ -n "$TAG" ]; then WHICH=tags/$TAG; else WHICH=latest; fi
release_json() { gh_curl -H "Accept: application/vnd.github+json" "$API/repos/$1/releases/$WHICH"; }
# GitHub refuse un jeton expiré (401) même pour un dépôt public : second essai sans jeton.
find_release() { # DÉPÔT
    JSON=$(release_json "$1" 2>/dev/null) && return 0
    [ -n "$TOKEN" ] || return 1
    local kept=$TOKEN
    TOKEN=
    if JSON=$(release_json "$1" 2>/dev/null); then
        info "Jeton GitHub refusé (expiré ?) : ignoré, le dépôt est public"
        return 0
    fi
    TOKEN=$kept
    return 1
}
if ! find_release "$REPO"; then
    ASKED=$REPO
    [ "$REPO" != NikkoAKstd/neo ] || REPO=$OLD_REPO
    if [ "$REPO" = "$ASKED" ] || ! find_release "$REPO"; then
        # Rejouée une fois pour lire la réponse : sans jeton, GitHub limite les demandes par adresse, partagée ou non.
        case $(release_json "$ASKED" 2>&1 >/dev/null || true) in
            *" 403"* | *" 429"*) die "GitHub refuse la demande pour l'instant (403 ou 429), le plus souvent parce que cette adresse en a trop fait : sans jeton, 60 par heure. Réessayez dans une heure, ou donnez un jeton : GH_TOKEN (avec sudo : sudo --preserve-env=GH_TOKEN)" ;;
        esac
        die "release introuvable ($ASKED, ${TAG:-dernière}) : pas de réseau, pas de release, ou dépôt privé sans jeton valable (GH_TOKEN, gh auth login)"
    fi
fi
LATEST=$(printf '%s\n' "$JSON" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n1)
[ -n "$LATEST" ] || die "réponse GitHub inattendue"

# Version installée : fournie par `neo update`, sinon `neo version`.
CURRENT=${NEO_CURRENT_VERSION:-}
# Seulement NOTRE commande : un autre programme s'appelle aussi `neo` (la pluie de code en terminal) ou `hermes`.
ours() { # CHEMIN
    [ -f "$1" ] || return 1
    [ "$1" = "$PREFIX/bin/neo" ] || [ "$1" = "$PREFIX/bin/hermes" ] ||
        grep -qxE '# (neo|hermes-rust)-cli-wrapper' "$1" 2>/dev/null
}
for c in /usr/local/bin/neo "$PREFIX/bin/neo" /usr/local/bin/hermes "$PREFIX/bin/hermes"; do
    [ -z "$CURRENT" ] || break
    if ours "$c"; then CURRENT=$("$c" version 2>/dev/null | awk '{print $2}' | head -n1 || true); fi
done
CURRENT=${CURRENT#v}
LATEST_NUM=${LATEST#v}
# Une préversion (1.14.0-rc.2) installée est plus récente que la dernière version stable (1.13.0) : pas de retour en arrière,
# sauf avec --tag ou --force.
AHEAD=0
case $CURRENT in
    *-rc.*)
        base=${CURRENT%%-*}
        if [ -z "$TAG" ] && [ "$base" != "$LATEST_NUM" ] &&
            [ "$(printf '%s\n%s\n' "$base" "$LATEST_NUM" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n1)" = "$base" ]; then AHEAD=1; fi
        ;;
    # Compilé depuis les sources, à partir de cette version (1.18.0-dev+4c56139) : la 1.18.0 publiée serait plus ancienne.
    *-dev | *-dev+*)
        base=${CURRENT%%-*}
        if [ -z "$TAG" ] && [ "$(printf '%s\n%s\n' "$base" "$LATEST_NUM" | sort -t. -k1,1n -k2,2n -k3,3n | tail -n1)" = "$base" ]; then AHEAD=1; fi
        ;;
esac

if [ "$CHECK" = 1 ]; then
    if [ -z "$CURRENT" ]; then
        echo "Aucune installation détectée. Dernière release : $LATEST"
    elif [ "$CURRENT" = "$LATEST_NUM" ]; then
        echo "À jour : $CURRENT"
    elif [ "$AHEAD" = 1 ]; then
        echo "À jour : $CURRENT (pas une version stable ; la dernière est $LATEST_NUM)"
    else
        echo "Mise à jour disponible : $CURRENT -> $LATEST_NUM   (${HOW:-neo update})"
    fi
    exit 0
fi
# macOS, juste après `hermes update` : le binaire est à jour, mais sous l'ancien nom seulement. On finit le travail.
if [ "$OS" = Darwin ] && [ -f "$PREFIX/bin/hermes" ] && [ ! -e "$PREFIX/bin/neo" ]; then FORCE=1; fi
if { [ "$CURRENT" = "$LATEST_NUM" ] || [ "$AHEAD" = 1 ]; } && [ "$FORCE" != 1 ] && [ "$DOWNLOAD_ONLY" != 1 ]; then
    echo "Déjà à jour ($CURRENT). --force pour réinstaller."
    exit 0
fi

# Actifs de la release : « nom url_api », URL de l'API (téléchargeable avec ou sans jeton).
assets() {
    printf '%s\n' "$JSON" | awk -v want="$1" '
        /"url": *"https?:\/\/[^"]*\/repos\/[^"]*\/releases\/assets\/[0-9]+"/ { match($0, /https?:[^"]*/); u = substr($0, RSTART, RLENGTH) }
        /"name": *"/ { match($0, /"name": *"[^"]*"/); n = substr($0, RSTART, RLENGTH); sub(/^"name": *"/, "", n); sub(/"$/, "", n); if (n ~ want) print n " " u }'
}
ARCHIVE_LINE=$(assets "^neo-.*-${SUFFIX}[.]tar[.]gz\$" | head -n1)
SUM_LINE=$(assets "^neo-.*-${SUFFIX}[.]tar[.]gz[.]sha256\$" | head -n1)
[ -n "$ARCHIVE_LINE" ] || die "la release $LATEST n'a pas d'archive $SUFFIX"
[ -n "$SUM_LINE" ] || die "la release $LATEST n'a pas de somme de contrôle pour $SUFFIX : archive refusée"

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fetch() { gh_curl -H "Accept: application/octet-stream" -o "$WORK/$1" "$2"; }
info "Téléchargement de $LATEST ($SUFFIX)"
fetch "${ARCHIVE_LINE%% *}" "${ARCHIVE_LINE#* }"
fetch "${SUM_LINE%% *}" "${SUM_LINE#* }"
(cd "$WORK" && sha256 -c "${SUM_LINE%% *}") || die "somme de contrôle invalide : archive refusée"

SRC=$WORK/neo
mkdir -p "$SRC"
tar xzf "$WORK/${ARCHIVE_LINE%% *}" -C "$SRC"
(cd "$SRC" && sha256 -c SHA256SUMS >/dev/null) || die "SHA256SUMS interne invalide : archive refusée"
echo "Version de l'archive : $(head -n1 "$SRC/VERSION")"

# Garde une copie décompressée (--download-only, ou installation root impossible).
keep() {
    local dest=${DIR:-$HOME/neo}
    rm -rf "$dest"
    mkdir -p "$(dirname "$dest")"
    cp -R "$SRC" "$dest"
    printf '%s' "$dest"
}

if [ "$DOWNLOAD_ONLY" = 1 ]; then
    dest=$(keep)
    echo "Décompressée dans $dest"
    [ "$OS" = Linux ] && echo "Installer (root) : cd $dest && sudo ./install.sh update"
    exit 0
fi

if [ "$OS" = Darwin ]; then
    info "Installation dans $PREFIX"
    mkdir -p "$PREFIX/bin" "$PREFIX/share/neo"
    for b in neo neo-server; do
        [ -f "$SRC/bin/$b" ] || continue
        install -m 0755 "$SRC/bin/$b" "$PREFIX/bin/.$b.new"
        mv -f "$PREFIX/bin/.$b.new" "$PREFIX/bin/$b"
    done
    if [ -d "$SRC/web" ]; then
        rm -rf "$PREFIX/share/neo/web"
        cp -R "$SRC/web" "$PREFIX/share/neo/web"
    fi
    # Installation Hermes-rust : ses commandes et son dossier web deviennent des liens, vos scripts marchent encore.
    if [ -f "$PREFIX/bin/hermes-server" ] && [ ! -L "$PREFIX/bin/hermes-server" ]; then
        ln -sfn neo-server "$PREFIX/bin/hermes-server"
        [ ! -f "$PREFIX/bin/hermes" ] || ln -sfn neo "$PREFIX/bin/hermes"
        if [ -d "$PREFIX/share/hermes-rust/web" ] && [ ! -L "$PREFIX/share/hermes-rust/web" ]; then
            rm -rf "$PREFIX/share/hermes-rust/web"
            ln -s ../neo/web "$PREFIX/share/hermes-rust/web"
        fi
        echo "Hermes-rust s'appelle maintenant neo : la commande est \`neo\` (\`hermes\` reste, en lien)."
        echo "Vos données passeront de ~/.hermes-rust à ~/.neo au prochain lancement ; arrêtez d'abord l'ancien serveur."
    fi
    echo "Installé : $("$PREFIX/bin/neo" version 2>/dev/null || echo neo)"
    case ":$PATH:" in *":$PREFIX/bin:"*) ;; *) echo "Ajoutez à votre PATH : export PATH=\"$PREFIX/bin:\$PATH\"" ;; esac
    echo "Interface web : NEO_WEB_DIR=$PREFIX/share/neo/web neo-server (outils d'agent : Linux seulement)"
    exit 0
fi

# Linux : install.sh fait tout (idempotent). Installation déjà présente : `update`.
# Hermes-rust aussi : install.sh update le reprend (deploy/migrate-from-hermes.sh).
if [ -x /usr/local/bin/neo-server ] || [ -f /etc/systemd/system/neo.service ] ||
    [ -x /usr/local/bin/hermes-server ] || [ -f /etc/systemd/system/hermes-rust.service ]; then
    MODE=(update)
else
    MODE=()
fi
run_install() { (cd "$SRC" && "$@" ./install.sh ${MODE[@]+"${MODE[@]}"} ${PASS[@]+"${PASS[@]}"}); }
# L'installation est interactive : sous `curl | bash`, l'entrée standard est le tube, où bash lit AUSSI ce script. Le bloc
# { … exit } est lu en entier avant d'être exécuté : sans lui, la suite du script serait attendue au clavier.
{
if [ ! -t 0 ] && { : </dev/tty; } 2>/dev/null; then exec </dev/tty; fi
if [ "$(id -u)" -eq 0 ]; then
    info "Installation (root) : install.sh ${MODE[*]:-} ${PASS[*]:-}"
    run_install env
elif command -v sudo >/dev/null 2>&1; then
    info "Installation : sudo ./install.sh ${MODE[*]:-} ${PASS[*]:-}"
    run_install sudo
else
    dest=$(keep)
    die "ni root ni sudo : l'archive est dans $dest ; en root : cd $dest && ./install.sh ${MODE[*]:-} ${PASS[*]:-}"
fi
exit 0
}
