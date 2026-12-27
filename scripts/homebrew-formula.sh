#!/usr/bin/env bash
# Écrit la formule Homebrew de neo (dépôt NikkoAKstd/homebrew-tap, Formula/neo.rb) pour une version stable.
#
# Usage : scripts/homebrew-formula.sh vX.Y.Z DOSSIER
#   DOSSIER contient les .sha256 des deux archives macOS de la release (`dist/`, ou `gh release download`).
set -euo pipefail
die() { printf 'homebrew-formula: %s\n' "$*" >&2; exit 1; }
[ $# -eq 2 ] || die "usage : scripts/homebrew-formula.sh vX.Y.Z DOSSIER"
TAG=$1 DIR=$2
# NEO_FORMULA_PRERELEASE=1 : les essais (scripts/trials/macos.sh) installent une préversion depuis un tap local.
[[ $TAG =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { [ "${NEO_FORMULA_PRERELEASE:-}" = 1 ] && [[ $TAG =~ ^v[0-9]+\.[0-9]+\.[0-9]+-rc\.[0-9]+$ ]]; } ||
    die "version stable attendue (vX.Y.Z), pas « $TAG »"

sum() { # ARCHITECTURE
    local f=$DIR/neo-$TAG-$1-macos.tar.gz.sha256 s
    [ -f "$f" ] || die "absent : $f"
    read -r s _ <"$f"
    [[ $s =~ ^[0-9a-f]{64}$ ]] || die "somme illisible : $f"
    printf '%s' "$s"
}
ARM=$(sum aarch64)
INTEL=$(sum x86_64)
URL=https://github.com/NikkoAKstd/neo/releases/download/$TAG/neo-$TAG

cat <<RUBY
# Écrite par scripts/homebrew-formula.sh de neo à chaque version stable : ne pas modifier à la main.
class Neo < Formula
  desc "Self-hosted AI agent with a web interface and a command line"
  homepage "https://github.com/NikkoAKstd/neo"
  version "${TAG#v}"
  license "MIT"
  depends_on :macos

  on_arm do
    url "$URL-aarch64-macos.tar.gz"
    sha256 "$ARM"
  end
  on_intel do
    url "$URL-x86_64-macos.tar.gz"
    sha256 "$INTEL"
  end

  def install
    bin.install "bin/neo"
    libexec.install "bin/neo-server"
    pkgshare.install "web"
    # Le serveur trouve l'interface web sans réglage ; NEO_WEB_DIR reste prioritaire.
    (bin/"neo-server").write_env_script libexec/"neo-server", NEO_WEB_DIR: "\\\${NEO_WEB_DIR:-#{opt_pkgshare}/web}"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/neo --version")
  end
end
RUBY
