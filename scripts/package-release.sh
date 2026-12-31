#!/usr/bin/env bash
# Construit l'archive de déploiement du VPS (à lancer sur la machine de
# développement) :
#   dist/neo-<version>-<x86_64|aarch64>-linux.tar.gz
# contenant, à la racine : install.sh, VERSION, SHA256SUMS, bin/ (neo-server,
# neo-toolrunner, neo-toolprobe, neo : la CLI, posée sur le VPS derrière un enveloppeur), rtk/ (deploy/rtk/fetch.sh),
# deploy/ (unités, sysusers.d) et
# scripts/ (diagnose-vps.sh, verify-isolation.sh, fake_mcp.py) et web/ (l'interface web : export
# statique de web/ construit avec npm, si npm est là ; sinon l'archive n'en a pas et install.sh le dit).
#
# Usage : scripts/package-release.sh [--target x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu] [--skip-build]
#   --target      défaut x86_64-unknown-linux-gnu
#   --skip-build  réutilise les binaires déjà compilés (dossier de
#                 RELEASE_DIR, défaut target/<cible>/release)
#
# Compilation : cargo zigbuild --release --target <cible>.2.31
# (glibc 2.31 : Debian 11 et Ubuntu 20.04 et plus récents).
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

TARGET=x86_64-unknown-linux-gnu
BINARIES="neo-server neo-toolrunner neo-toolprobe neo neo-provisioner neo-share neo-link neo-gate"
SKIP_BUILD=0

die() {
    printf 'package-release: %s\n' "$*" >&2
    exit 1
}

while [ $# -gt 0 ]; do
    case $1 in
        --skip-build) SKIP_BUILD=1 ;;
        --target) shift; TARGET=${1:-} ;;
        -h | --help)
            sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) die "argument inconnu : $1" ;;
    esac
    shift
done
case $TARGET in
    x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu) ARCH=${TARGET%%-*} ;;
    *) die "--target : x86_64-unknown-linux-gnu ou aarch64-unknown-linux-gnu" ;;
esac
RELEASE_DIR=${RELEASE_DIR:-$ROOT/target/$TARGET/release}

if [ "$SKIP_BUILD" != 1 ]; then
    command -v cargo >/dev/null 2>&1 || die "cargo introuvable (installer Rust : https://rustup.rs)"
    # L'erreur est montrée : « absent » peut cacher autre chose (chaîne Rust incomplète, PATH).
    why=$(cargo zigbuild --help 2>&1 >/dev/null) \
        || die "cargo zigbuild ne se lance pas (s'il est absent : cargo install --locked cargo-zigbuild) : $why"
    command -v zig >/dev/null 2>&1 || die "zig absent (macOS : brew install zig ; sinon https://ziglang.org/download/)"
    if command -v rustup >/dev/null 2>&1 && ! rustup target list --installed 2>/dev/null | grep -qx "$TARGET"; then
        die "cible Rust absente : rustup target add $TARGET"
    fi
    echo "== Compilation ($TARGET.2.31) =="
    cargo zigbuild --release --target "$TARGET.2.31" -p neo-server -p neo-tools -p neo-cli -p neo-gate
fi

for b in $BINARIES; do
    [ -f "$RELEASE_DIR/$b" ] || die "binaire absent : $RELEASE_DIR/$b"
done

# Version : le tag, sinon celle de développement (scripts/build-version.sh) ; suffixe -dirty si l'arbre est modifié.
VERSION=$(git describe --tags --exact-match 2>/dev/null || { v=$(scripts/build-version.sh 2>/dev/null) && echo "v$v"; } || git rev-parse --short HEAD 2>/dev/null || echo inconnue)
[ -z "$(git status --porcelain --untracked-files=no 2>/dev/null)" ] || VERSION=$VERSION-dirty
VERSION=$(printf '%s' "$VERSION" | tr -c 'A-Za-z0-9._\n-' '-')
NAME=neo-$VERSION-$ARCH-linux
OUT=$ROOT/dist
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT

# Interface web : `npm ci && npm run build` dans web/ donne web/out (HTML/JS/CSS statiques).
WEB_OUT=
if [ "$SKIP_BUILD" != 1 ] && [ -f web/package.json ]; then
    if command -v npm >/dev/null 2>&1; then
        echo "== Interface web (npm) =="
        (cd web && npm ci --no-audit --no-fund && npm run build)
    else
        echo "package-release : npm absent, interface web non incluse (installer Node 20+ pour l'inclure)" >&2
    fi
fi
[ -f web/out/index.html ] && WEB_OUT=web/out

mkdir -p "$STAGE/bin" "$STAGE/deploy/sysusers.d" "$STAGE/deploy/neo-tools.service.d" "$STAGE/scripts" "$OUT"
if [ -n "$WEB_OUT" ]; then
    cp -R "$WEB_OUT" "$STAGE/web"
fi
for b in $BINARIES; do
    install -m 0755 "$RELEASE_DIR/$b" "$STAGE/bin/$b"
done
deploy/rtk/fetch.sh "linux-$ARCH" "$STAGE/rtk"
install -m 0644 deploy/*.service deploy/*.socket "$STAGE/deploy/"
# Exemples de drop-ins (réseau, navigateur, bureau) : les guides disent de les copier.
install -m 0644 deploy/neo-tools.service.d/*.example "$STAGE/deploy/neo-tools.service.d/"
# Enveloppeur de la CLI (exécute `neo` sous l'utilisateur du service ; voir son en-tête).
install -m 0755 deploy/neo-cli-wrapper.sh "$STAGE/deploy/neo-cli-wrapper.sh"
# Provisionnement d'un démon d'outils par profil (unités modèles neo-tools@.* déjà dans *.service/*.socket).
install -m 0755 deploy/neo-provision-profile.sh "$STAGE/deploy/neo-provision-profile.sh"
# Dossiers des agents sous /home (install.sh --agent-homes).
install -m 0755 deploy/neo-agent-homes.sh "$STAGE/deploy/neo-agent-homes.sh"
# Un compte par agent : la reprise, lancée par install.sh.
install -m 0755 deploy/neo-agent-accounts.sh "$STAGE/deploy/neo-agent-accounts.sh"
install -m 0755 deploy/neo-share-setup.sh "$STAGE/deploy/neo-share-setup.sh"
# Ce que lance le bouton « Installer » de l'interface web (neo-update@.service).
install -m 0755 deploy/neo-update.sh "$STAGE/deploy/neo-update.sh"
# Reprise d'un VPS installé sous l'ancien nom (Hermes-rust), sourcée par install.sh.
install -m 0644 deploy/migrate-from-hermes.sh "$STAGE/deploy/migrate-from-hermes.sh"
install -m 0644 deploy/sysusers.d/neo.conf "$STAGE/deploy/sysusers.d/"
# Fragment tools.credentials (gh, git) injecté dans config.yaml par install.sh si la clé est absente.
install -m 0644 deploy/cli-credentials.yaml "$STAGE/deploy/"
install -m 0755 scripts/diagnose-vps.sh scripts/verify-isolation.sh "$STAGE/scripts/"
# Faux serveur MCP des critères 16 à 21 de verify-isolation.sh.
install -m 0644 scripts/contract/fake_mcp.py "$STAGE/scripts/fake_mcp.py"
install -m 0644 LICENSE NOTICE "$STAGE/"
install -m 0755 deploy/install.sh "$STAGE/install.sh"
{
    printf '%s\n' "$VERSION"
    printf 'commit %s\n' "$(git rev-parse HEAD 2>/dev/null || echo inconnu)"
} >"$STAGE/VERSION"

if command -v sha256sum >/dev/null 2>&1; then
    SUM() { sha256sum "$@"; }
else
    SUM() { shasum -a 256 "$@"; }
fi
(cd "$STAGE" && SUM install.sh LICENSE NOTICE VERSION bin/* rtk/* deploy/*.service deploy/*.socket deploy/neo-cli-wrapper.sh deploy/neo-provision-profile.sh deploy/neo-agent-homes.sh deploy/neo-agent-accounts.sh deploy/neo-share-setup.sh deploy/neo-update.sh deploy/migrate-from-hermes.sh deploy/cli-credentials.yaml deploy/sysusers.d/* deploy/neo-tools.service.d/* scripts/* $( [ -d web ] && find web -type f | LC_ALL=C sort ) >SHA256SUMS)

# Archive reproductible : propriétaire root, dates normalisées (date du commit),
# pas de métadonnées macOS (._*, attributs étendus).
export COPYFILE_DISABLE=1
STAMP_EPOCH=$(git log -1 --format=%ct 2>/dev/null || echo 946684800)
STAMP=$(date -u -d "@$STAMP_EPOCH" +%Y%m%d%H%M.%S 2>/dev/null || date -u -r "$STAMP_EPOCH" +%Y%m%d%H%M.%S 2>/dev/null || echo 200001010000.00)
find "$STAGE" -exec touch -h -t "$STAMP" {} +
if tar --version 2>/dev/null | grep -qi bsdtar; then
    OWN="--uid 0 --gid 0 --uname root --gname root"
    NOREC=-n
    for opt in --no-xattrs --no-mac-metadata; do
        if tar "$opt" -cf /dev/null -T /dev/null 2>/dev/null; then OWN="$OWN $opt"; fi
    done
else
    OWN="--owner=0 --group=0 --numeric-owner --mtime=@$STAMP_EPOCH"
    NOREC=--no-recursion
fi
# Liste triée (ordre fixe), sans recursion, puis gzip -n (pas de nom ni de date
# dans l'en-tête) : deux constructions du même commit donnent la même archive.
LIST=$STAGE.list
(cd "$STAGE" && find . -mindepth 1 | sed 's|^\./||' | LC_ALL=C sort) >"$LIST"
# shellcheck disable=SC2086
tar -cf - $OWN $NOREC -C "$STAGE" -T "$LIST" | gzip -n -9 >"$OUT/$NAME.tar.gz"
rm -f "$LIST"

echo
echo "Archive : $OUT/$NAME.tar.gz"
(cd "$OUT" && SUM "$NAME.tar.gz")
cat <<MSG

Sur le VPS (remplacer utilisateur@vps) :
  scp "$OUT/$NAME.tar.gz" utilisateur@vps:
  ssh utilisateur@vps
  mkdir -p neo && tar xzf $NAME.tar.gz -C neo && cd neo
  sha256sum -c SHA256SUMS
  sudo ./install.sh            # première installation (ou : sudo ./install.sh update)
MSG
