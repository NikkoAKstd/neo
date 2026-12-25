#!/usr/bin/env bash
# Le rtk livré avec neo (https://github.com/rtk-ai/rtk, édition Apache-2.0 « rtk-oss »), qui raccourcit la sortie des
# commandes de l'agent. Version et sommes figées ici : neo ne le télécharge jamais lui-même, seul l'empaquetage le fait.
#
# Usage : deploy/rtk/fetch.sh linux-x86_64|linux-aarch64 DOSSIER
#   DOSSIER (créé) reçoit rtk, sa LICENSE et config.toml ; il s'installe dans /usr/local/libexec/neo/rtk.
#
# Changer de version : VERSION, puis les deux sommes (checksums.txt de la version), puis une commande
# courante essayée avec ce rtk et son config.toml (il refuse un fichier où il manque une clé). L'édition « rtk » sans suffixe contient du code sous licence BUSL : ne pas la prendre.
set -euo pipefail

VERSION=1.4.0
die() {
    printf 'rtk : %s\n' "$*" >&2
    exit 1
}

[ $# = 2 ] || die "usage : fetch.sh linux-x86_64|linux-aarch64 DOSSIER"
case $1 in
    linux-x86_64) triple=x86_64-unknown-linux-musl sum=73a40ba6c7a1c4d2dc92f59976dfb043203e52d714d20efc906297a254a7a838 ;;
    linux-aarch64) triple=aarch64-unknown-linux-musl sum=0e36be83aaffe3e7d035547b5c7bd496c27c9b1d0956353ed47fcae39f9f3f08 ;;
    *) die "système inconnu : $1" ;;
esac
dest=$2
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl --proto '=https' --tlsv1.2 -fsSL --retry 3 --max-time 120 -o "$tmp/rtk.tar.gz" \
    "https://github.com/rtk-ai/rtk/releases/download/v$VERSION/rtk-oss-$triple.tar.gz" || die "téléchargement impossible"
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$tmp/rtk.tar.gz"); else got=$(shasum -a 256 "$tmp/rtk.tar.gz"); fi
[ "${got%% *}" = "$sum" ] || die "somme SHA-256 inattendue (${got%% *}) : rien n'est gardé"
mkdir "$tmp/x"
tar -xzf "$tmp/rtk.tar.gz" -C "$tmp/x" rtk LICENSE
mkdir -p "$dest"
install -m 0755 "$tmp/x/rtk" "$dest/rtk"
install -m 0644 "$tmp/x/LICENSE" "$dest/LICENSE"
install -m 0644 "$here/config.toml" "$dest/config.toml"
printf 'rtk %s (%s) : %s\n' "$VERSION" "$1" "$dest"
