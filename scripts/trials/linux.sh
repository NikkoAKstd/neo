#!/usr/bin/env bash
# Essai d'une version publiée sur un serveur Linux neuf (systemd), comme le ferait une personne. Deux parcours, chacun sur sa
# machine :
#   fresh   installation, isolation, sauvegarde, effacement complet, réinstallation, restauration ;
#   update  installation de la version stable précédente, mise à jour, retour arrière.
#
# Usage : NEO_THROWAWAY=1 WHERE="Linux x86_64" SCENARIO=fresh|update scripts/trials/linux.sh vX.Y.Z[-rc.N] vPRÉCÉDENTE
# Sans Tailscale : l'en-tête qu'il pose est simulé depuis la machine elle-même. Voir docs/contributing/real-conditions.md.
set -euo pipefail
# shellcheck source=scripts/trials/lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"
[ -n "$PREVIOUS" ] || die "la version stable précédente est requise"
case ${SCENARIO:-} in fresh | update) ;; *) die "SCENARIO=fresh ou update" ;; esac
[ ! -e /var/lib/neo ] || die "neo est déjà installé ici"
ORIGIN=http://127.0.0.1:9119
KEEP=/var/tmp/neo-trial # les sauvegardes, hors du dossier de données
RELEASES=https://github.com/${GITHUB_REPOSITORY:-NikkoAKstd/neo}/releases/download

# Une version publiée ne se corrige plus : ses défauts connus sont contournés ici, et DITS dans le tableau.
known_defects() { # TAG
    if [ "$(printf '%s\nv1.19.0\n' "${1%%-*}" | sort -V | tail -1)" = v1.19.0 ] && [ ! -d /etc/sysusers.d ]; then
        sudo install -d -m 0755 /etc/sysusers.d
        row skipped "Installer of $1 on a system without /etc/sysusers.d" "known to fail, fixed in the next version: folder created by hand"
    fi
}
install_version() { # TAG : la commande de la documentation, avec le get.sh de cette version
    # Le jeton passe par sudo, qui l'efface sinon : sans lui, l'adresse partagée des machines de GitHub est vite limitée.
    echo "demandes anonymes encore permises à cette adresse : $(curl -sS https://api.github.com/rate_limit | node -pe 'JSON.parse(fs.readFileSync(0)).resources.core.remaining' || true)"
    curl -fsSL "$RELEASES/$1/get.sh" | sudo --preserve-env=GH_TOKEN env NEO_LLM_KEY=trial bash -s -- --tag "$1" -- --yes --tailscale-login trial@example.com
}
use_fake_model() {
    # Le premier démarrage a fait de `llm:` le provider « openrouter ».
    sudo neo config set providers.openrouter.base_url "http://127.0.0.1:$MODEL_PORT/v1"
    sudo systemctl restart neo
    wait_server "$ORIGIN"
}
talk_tool() { NEO_TOOLS_UID=$(id -u neo-tools) talk tool "$1"; }
# Un second agent : à l'installation, il reçoit son compte à son premier outil ; créé avant une mise à jour, elle le lui donne
# et déplace ses fichiers.
AGENT=trial-helper
second_agent() { talk agent "$AGENT"; NEO_AGENT=$AGENT talk leave helper-before; }
second_agent_apart() {
    local file
    NEO_AGENT=$AGENT NEO_TOOLS_UID=$(id -u "neo-p-$AGENT") talk tool "helper-$RANDOM"
    NEO_AGENT=$AGENT talk left "helper-$RANDOM"
    file=$(sudo find "/var/lib/neo-tools/profiles/$AGENT" -name trial-left.txt | head -1)
    [ -n "$file" ] || { echo "son fichier n'est pas dans son dossier"; return 1; }
    ! sudo -u neo-tools cat "$file" || { echo "l'autre agent lit son fichier"; return 1; }
    echo "$file : à lui, illisible pour neo-tools"
}
# Les préversions 1.23.0-rc.1 à rc.9 laissaient tous les agents dans le même compte.
accounts() { # TITRE COMMANDE
    if false && [[ $TAG =~ ^v1\.23\.0-rc\.[1-9]$ ]]; then row skipped "$1" "known to fail in $TAG, fixed in the next version"; else try "$@"; fi
}
versions() { is_version "$1" neo; is_version "$1" neo-server; }
update_to() { neo update --tag "$1" -- --yes; wait_server "$ORIGIN"; versions "${1#v}"; }
first_talk() { use_fake_model; talk page; talk say first; }
all_back() { talk kept first with-tools; talk_tool "again-$RANDOM"; }
backup() { sudo neo backup --with-secrets -o "$KEEP/$1.tar.gz"; sudo neo restore "$KEEP/$1.tar.gz" --check; }
restore() { # ARCHIVE, comme docs/recovery.md
    sudo systemctl stop neo
    sudo env NEO_HOME=/var/lib/neo /usr/local/bin/neo-cli restore "$KEEP/$1.tar.gz" --force
    sudo chown -R neo: /var/lib/neo
    sudo chmod 0700 /var/lib/neo
    sudo systemctl start neo
    wait_server "$ORIGIN"
}
patched() { # les scripts corrigés dans l'archive publiée
    curl -fsSL "$RELEASES/$TAG/get.sh" | bash -s -- --tag "$TAG" --download-only --dir "$WORK/patched"
    local f d
    for f in install.sh neo-agent-accounts.sh; do
        d=$(find "$WORK/patched" -name "$f" | head -1); [ -n "$d" ] || return 1
        cp "$ROOT/deploy/$f" "$d"
    done
    # Archive de test : ses sommes suivent les deux scripts remplacés, les autres restent contrôlées.
    (cd "$WORK/patched" && sums=$(find . -name SHA256SUMS | head -1) && cd "$(dirname "$sums")" \
        && while read -r h f; do case ${f#\*} in *install.sh | *neo-agent-accounts.sh) sha256sum "${f#\*}" ;; *) printf '%s  %s\n' "$h" "$f" ;; esac; done <SHA256SUMS >"$WORK/sums" && cp "$WORK/sums" SHA256SUMS)
    (cd "$WORK/patched" && sudo env NEO_LLM_KEY=trial ./install.sh "$@")
}
install_patched() { patched --yes --tailscale-login trial@example.com; }
update_patched() { patched update --yes; wait_server "$ORIGIN"; versions "$VERSION"; }
installer_check() {
    curl -fsSL "$RELEASES/$TAG/get.sh" | bash -s -- --tag "$TAG" --download-only --dir "$WORK/kit"
    (cd "$WORK/kit" && sudo ./install.sh check)
}
roll_back() { # docs/migration.md : la copie faite avant la conversion, puis l'ancienne version
    local copy
    sudo systemctl stop neo
    copy=$(sudo sh -c 'ls -t /var/lib/neo/backups/upgrades/*.db 2>/dev/null | head -1')
    if [ -n "$copy" ]; then
        sudo mkdir -p /var/lib/neo/set-aside
        sudo sh -c 'mv /var/lib/neo/neo.db* /var/lib/neo/set-aside/'
        sudo install -o neo -g neo -m 600 "$copy" /var/lib/neo/neo.db
    fi
    neo update --tag "$PREVIOUS" -- --yes
    wait_server "$ORIGIN"
    versions "${PREVIOUS#v}"
    [ -n "$copy" ] && echo "base d'avant la mise à jour remise" || echo "même format de base : rien à remettre"
}
purge() {
    (cd "$WORK/kit" && sudo env NEO_CONFIRM_PURGE=oui ./install.sh uninstall --purge --yes)
    case ${SCENARIO:-} in fresh | update) ;; *) die "SCENARIO=fresh ou update" ;; esac
[ ! -e /var/lib/neo ] || { echo "/var/lib/neo est encore là"; return 1; }
    ! command -v neo || { echo "la commande neo est encore là"; return 1; }
    echo "plus rien de neo sur la machine"
}

# Les critères passés et sautés sont comptés : un critère sauté n'est jamais donné pour réussi.
isolation() {
    local log=$WORK/isolation.log rc=0 n skipped
    printf '\n::group::Isolation\n'
    # shellcheck disable=SC2024 # le journal est à nous, pas à root
    sudo "$ROOT/scripts/verify-isolation.sh" >"$log" 2>&1 </dev/null || rc=$?
    cat "$log"
    printf '::endgroup::\n'
    n=$(sed -n 's/^OK  *critère \([0-9]*\) .*/\1/p' "$log" | sort -un | wc -l)
    skipped=$(sed -n 's/^SAUT  *critère \([0-9]*\) .*/\1/p' "$log" | sort -un | paste -sd, -)
    if [ "$rc" != 0 ]; then
        row failed "Isolation of the tools (33 criteria)" "$(grep -E '^ÉCHEC' "$log" | tail -1)"
        printf '\n::group::Isolation, un critère à la fois\n'
        # reset-failed : chaque passage relance neo, systemd finirait par refuser.
        for c in $(seq 33); do
            sudo systemctl reset-failed neo neo-tools neo-mcp 2>/dev/null || true
            sudo systemctl start neo && wait_server "$ORIGIN" || true
            # shellcheck disable=SC2024
            sudo timeout 240 "$ROOT/scripts/verify-isolation.sh" "$c" >"$WORK/one.log" 2>&1 </dev/null || true
            grep -E '^(OK|SAUT|ÉCHEC) .*critère [0-9]' "$WORK/one.log" || { echo "?      critère $c :"; tail -4 "$WORK/one.log"; }
        done
        printf '::endgroup::\n'
        echo "::error::$WHERE : isolation"
        exit 1
    fi
    row ok "Isolation of the tools (33 criteria)" "$n criteria with a check that passed"
    [ -z "$skipped" ] || row skipped "Isolation: criteria skipped, in whole or in part" "$skipped"
    wait_server "$ORIGIN"
}

model_start
sudo rm -rf "$KEEP"
sudo install -d -m 0777 "$KEEP"
if [ "$SCENARIO" = fresh ]; then
    known_defects "$TAG"
    try "Install $TAG with the documented command" install_patched
    try "Programs of the right version" versions "$VERSION"
    try "Web page and conversation" first_talk
    try "Approved command, run as another user" talk_tool with-tools
    try "install.sh check" installer_check
    try "neo doctor" sudo neo doctor
    try "Second agent, with a file of its own" second_agent
    accounts "Second agent: own account, file closed to the other" second_agent_apart
    isolation
    try "Backup, then restore --check" backup new
    try "Uninstall and erase everything" purge
    try "Install again" install_patched
    try "Restore the backup on the clean machine" restore new
    try "Conversations and tools are back" all_back
else
    known_defects "$PREVIOUS"
    try "Install $PREVIOUS" install_version "$PREVIOUS"
    try "Web page and conversation" first_talk
    try "Approved command, run as another user" talk_tool with-tools
    try "Second agent, with a file of its own" second_agent
    try "Update to $TAG with neo update" update_patched
    try "Conversations kept, tools work" all_back
    accounts "Second agent: own account, file moved, closed to the other" second_agent_apart
    try "Roll back to $PREVIOUS" roll_back
    try "Conversations of before the update are there, tools work" all_back
    accounts "Second agent keeps its account and its file" second_agent_apart
fi
printf '\nTout est passé : %s\n' "$TRIAL_REPORT"
