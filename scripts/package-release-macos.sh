#!/usr/bin/env bash
# Construit l'archive macOS (À LANCER SUR UN MAC, ou par le job macOS de .github/workflows/release.yml) :
#   dist/neo-<version>-<aarch64|x86_64>-macos.tar.gz  (+ .sha256)
# contenant bin/neo (la CLI), bin/neo-server, web/ (l'interface), VERSION, SHA256SUMS.
# Pas de démon d'outils sur macOS (Linux seulement : cgroups, systemd) : le chat et l'interface marchent, pas les
# outils d'agent (shell, fichiers). C'est un usage local ; le VPS reste l'archive Linux.
#
# Usage : scripts/package-release-macos.sh [--target aarch64-apple-darwin|x86_64-apple-darwin] [--skip-build]
# Sans --target : l'architecture de ce Mac. Installation : deploy/get.sh (curl … | bash, ou `neo update`).
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"

die() {
    printf 'package-release-macos: %s\n' "$*" >&2
    exit 1
}

[ "$(uname -s)" = Darwin ] || die "à lancer sur macOS (les dépendances C se compilent avec la chaîne d'outils Apple)"
TARGET=
SKIP_BUILD=0
while [ $# -gt 0 ]; do
    case $1 in
        --target) TARGET=${2:?--target demande une valeur}; shift 2 ;;
        --skip-build) SKIP_BUILD=1; shift ;;
        -h | --help)
            sed -n '2,/^set -euo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) die "argument inconnu : $1" ;;
    esac
done
if [ -z "$TARGET" ]; then
    case "$(uname -m)" in
        arm64) TARGET=aarch64-apple-darwin ;;
        x86_64) TARGET=x86_64-apple-darwin ;;
        *) die "architecture inconnue : $(uname -m)" ;;
    esac
fi
case $TARGET in
    aarch64-apple-darwin) ARCH=aarch64 ;;
    x86_64-apple-darwin) ARCH=x86_64 ;;
    *) die "--target : aarch64-apple-darwin ou x86_64-apple-darwin" ;;
esac
RELEASE_DIR=$ROOT/target/$TARGET/release
BINARIES="neo neo-server"

if [ "$SKIP_BUILD" != 1 ]; then
    command -v cargo >/dev/null 2>&1 || die "cargo introuvable (https://rustup.rs)"
    rustup target add "$TARGET" >/dev/null 2>&1 || true
    echo "== Compilation ($TARGET) =="
    cargo build --release --target "$TARGET" -p neo-server -p neo-cli
    if [ -f web/package.json ] && command -v npm >/dev/null 2>&1; then
        echo "== Interface web (npm) =="
        (cd web && npm ci --no-audit --no-fund && npm run build)
    fi
fi
for b in $BINARIES; do
    [ -f "$RELEASE_DIR/$b" ] || die "binaire absent : $RELEASE_DIR/$b"
done

VERSION=$(git describe --tags --always --dirty 2>/dev/null || git rev-parse --short HEAD 2>/dev/null || echo inconnue)
VERSION=$(printf '%s' "$VERSION" | tr -c 'A-Za-z0-9._\n-' '-')
NAME=neo-$VERSION-$ARCH-macos
OUT=$ROOT/dist
STAGE=$(mktemp -d)
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$STAGE/bin" "$OUT"
for b in $BINARIES; do install -m 0755 "$RELEASE_DIR/$b" "$STAGE/bin/$b"; done
# L'ancien `hermes update` (≤ 0.61) n'installe que ces deux noms : il pose donc neo sous l'ancien nom, et le
# lancement suivant de `hermes update` finit le changement (deploy/get.sh). À retirer avec crates/store/src/legacy.rs.
ln -s neo "$STAGE/bin/hermes"
ln -s neo-server "$STAGE/bin/hermes-server"
[ -f web/out/index.html ] && cp -R web/out "$STAGE/web"
{
    printf '%s\n' "$VERSION"
    printf 'commit %s\n' "$(git rev-parse HEAD 2>/dev/null || echo inconnu)"
} >"$STAGE/VERSION"
(cd "$STAGE" && shasum -a 256 VERSION bin/* $( [ -d web ] && find web -type f | LC_ALL=C sort ) >SHA256SUMS)
COPYFILE_DISABLE=1 tar -czf "$OUT/$NAME.tar.gz" -C "$STAGE" .
(cd "$OUT" && shasum -a 256 "$NAME.tar.gz" >"$NAME.tar.gz.sha256")
# Et il cherche l'archive sous l'ancien nom.
OLD=hermes-rust-${NAME#neo-}
cp "$OUT/$NAME.tar.gz" "$OUT/$OLD.tar.gz"
(cd "$OUT" && shasum -a 256 "$OLD.tar.gz" >"$OLD.tar.gz.sha256")
echo "Archive : $OUT/$NAME.tar.gz"
cat "$OUT/$NAME.tar.gz.sha256"
