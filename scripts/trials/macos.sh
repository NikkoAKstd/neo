#!/usr/bin/env bash
# Essai d'une version publiée sur un Mac : Homebrew, puis le script get.sh, une conversation, la désinstallation.
# Version stable : la formule publiée, telle que la documentation la donne. Préversion, qui n'en a pas : la même formule,
# écrite par scripts/homebrew-formula.sh dans un tap local.
#
# Usage : NEO_THROWAWAY=1 WHERE="macOS arm64" scripts/trials/macos.sh vX.Y.Z[-rc.N]
set -euo pipefail
# shellcheck source=scripts/trials/lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
REPO=${GITHUB_REPOSITORY:-NikkoAKstd/neo}
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_ENV_HINTS=1 NEO_HOME=$WORK/home
case $TAG in *-rc.*) FORMULA=trial/tap/neo ;; *) FORMULA=nikkoakstd/tap/neo ;; esac

brew_install() {
    if [ "$FORMULA" = trial/tap/neo ]; then
        local tap arch
        mkdir -p "$WORK/sums"
        for arch in aarch64 x86_64; do
            curl -fsSL -o "$WORK/sums/neo-$TAG-$arch-macos.tar.gz.sha256" "https://github.com/$REPO/releases/download/$TAG/neo-$TAG-$arch-macos.tar.gz.sha256"
        done
        brew tap-new --no-git trial/tap
        tap=$(brew --repository trial/tap)
        NEO_FORMULA_PRERELEASE=1 "$ROOT/scripts/homebrew-formula.sh" "$TAG" "$WORK/sums" >"$tap/Formula/neo.rb"
    fi
    brew install "$FORMULA"
    is_version "$VERSION" "$(brew --prefix)/bin/neo"
}
converse() { # NEO : le binaire
    mkdir -p "$NEO_HOME"
    cat >"$NEO_HOME/config.yaml" <<YAML
llm: { base_url: "http://127.0.0.1:$MODEL_PORT/v1", model: trial, api_key_env: OPEN_ROUTER_KEY }
auth: { allowed_logins: [trial@example.com] }
YAML
    (umask 077; echo OPEN_ROUTER_KEY=trial >"$NEO_HOME/.env")
    "$1" doctor
    [ "$("$1" -q hello -Q </dev/null)" = trial-reply ] || { echo "neo -q ne rend pas la réponse du modèle"; return 1; }
    echo "neo -q répond"
}
local_tools() { python3 "$HERE/terminal.py" "$1"; } # NEO
web() { # le serveur de Homebrew, sans réglage : la page web doit être trouvée
    local pid rc=0
    "$(brew --prefix)/bin/neo-server" >"$WORK/server.log" 2>&1 &
    pid=$!
    { wait_server http://127.0.0.1:9119 && talk page && talk say on-a-mac; } || rc=$?
    kill "$pid"
    [ "$rc" = 0 ] || cat "$WORK/server.log"
    return "$rc"
}
script() {
    curl -fsSL "https://github.com/$REPO/releases/download/$TAG/get.sh" | bash -s -- --tag "$TAG" --prefix "$WORK/prefix"
    is_version "$VERSION" "$WORK/prefix/bin/neo"
}
uninstall() { brew uninstall "$FORMULA"; ! [ -e "$(brew --prefix)/bin/neo" ] || return 1; echo "désinstallé"; }

model_start
try "brew install $FORMULA" brew_install
try "brew test" brew test "$FORMULA"
try "neo doctor, then a question in the terminal" converse "$(brew --prefix)/bin/neo"
LOCAL_TOOLS="neo --tools local: files, commands, a script, Matrix mode, then Ctrl-C"
if [[ $("$(brew --prefix)/bin/neo" --help) == *"--tools "* ]]; then
    try "$LOCAL_TOOLS" local_tools "$(brew --prefix)/bin/neo"
else # une version d'avant cette option, que l'essai d'une pull request peut prendre
    row skipped "$LOCAL_TOOLS" "$TAG does not have it"
fi
try "neo-server: web page and conversation" web
try "brew uninstall" uninstall
try "Install with get.sh" script
printf '\nTout est passé : %s\n' "$TRIAL_REPORT"
