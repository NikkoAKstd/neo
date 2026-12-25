#!/usr/bin/env bash
# Reprise d'un VPS Hermes-rust (deploy/migrate-from-hermes.sh), sans VPS : une fausse racine (SYS) et de fausses
# commandes système (systemctl, usermod, groupmod, getent) qui tiennent leur état dans des fichiers.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "${WORK:?}"' EXIT
fails=0
check() {
    local label=$1
    shift
    if "$@" >/dev/null 2>&1; then printf 'ok    %s\n' "$label"; else printf 'ÉCHEC %s\n' "$label"; fails=$((fails + 1)); fi
}
check_not() {
    local label=$1
    shift
    if "$@" >/dev/null 2>&1; then printf 'ÉCHEC %s\n' "$label"; fails=$((fails + 1)); else printf 'ok    %s\n' "$label"; fi
}

BIN=$WORK/stubs
mkdir -p "$BIN"
cat >"$BIN/getent" <<'S'
#!/bin/sh
f=$DB/$1
[ -n "${2:-}" ] || exec cat "$f"
grep "^$2:" "$f"
S
cat >"$BIN/usermod" <<'S'
#!/bin/bash
while [ $# -gt 1 ]; do case $1 in -l) l=$2 ;; -d) d=$2 ;; -c) c=$2 ;; esac; shift 2; done
awk -F: -v OFS=: -v o="$1" -v l="$l" -v d="$d" -v c="$c" '$1 == o { $1 = l; $6 = d; $5 = c } { print }' "$DB/passwd" >"$DB/p" && mv "$DB/p" "$DB/passwd"
S
cat >"$BIN/groupmod" <<'S'
#!/bin/sh
sed -i "s/^$3:/$2:/" "$DB/group"
S
cat >"$BIN/systemctl" <<'S'
#!/bin/sh
echo "$*" >>"$DB/systemctl.log"
[ "$1" != is-enabled ] || grep -qxF "$3" "$DB/enabled"
S
printf '#!/bin/sh\nexit 0\n' >"$BIN/ps"
printf '#!/bin/sh\necho 0\n' >"$BIN/id"
chmod +x "$BIN"/*

# install.sh sans son appel final à main : ses fonctions seulement.
grep -v '^main ' "$ROOT/deploy/install.sh" >"$WORK/install-lib.sh"

N=0
# Une installation 0.61 complète dans un dossier neuf, $R : disque d'outils, un profil, un drop-in, les harnais.
make_old() {
    N=$((N + 1))
    R=$WORK/sys$N
    local u r=$R
    mkdir -p "$r"/etc/{systemd/system/hermes-tools.service.d,sysusers.d,hermes-rust} "$r"/usr/local/{bin,share/hermes-rust/web} \
        "$r"/var/lib/{hermes-rust/profiles/coder,hermes-mcp,hermes-engine,hermes-tools} "$r.db"
    for u in hermes-rust.service hermes-tools.socket hermes-tools.service hermes-tools@.socket hermes-tools@.service hermes-mcp.socket \
        hermes-mcp.service hermes-engine.socket hermes-engine.service hermes-provisioner.socket hermes-provisioner@.service; do
        echo "# $u" >"$r/etc/systemd/system/$u"
    done
    cat >"$r/etc/systemd/system/hermes-tools.service.d/roots.conf" <<'C'
[Service]
Environment=HERMES_LLM_KEY=x
ReadOnlyPaths=/srv/hermes-projets
ExecStart=
ExecStart=/usr/local/bin/hermes-toolrunner --socket /run/hermes-rust/tools.sock --workspaces /var/lib/hermes-tools/workspaces --roots-file /etc/hermes-rust/tools-roots
C
    echo 'u hermes' >"$r/etc/sysusers.d/hermes-rust.conf"
    echo 'code:ro:/srv/code' >"$r/etc/hermes-rust/tools-roots"
    for u in hermes-server hermes-toolrunner hermes-toolprobe hermes-cli hermes-provisioner hermes-provision-profile; do echo "$u" >"$r/usr/local/bin/$u"; done
    printf '#!/bin/sh\n# hermes-rust-cli-wrapper\n' >"$r/usr/local/bin/hermes"
    echo base >"$r/var/lib/hermes-rust/hermes.db"
    echo 'tools: {}' >"$r/var/lib/hermes-rust/config.yaml"
    echo 'ui_meta: {hermes-bots: {}}' >"$r/var/lib/hermes-rust/profiles/coder/profile.yaml"
    echo img >"$r/var/lib/hermes-tools.img"
    printf '# commentaire hermes\nUUID=1 / ext4 defaults 0 1\n/var/lib/hermes-tools.img /var/lib/hermes-tools ext4 loop,nodev,nosuid,nofail 0 2\n' >"$r/etc/fstab"
    cat >"$r.db/passwd" <<'P'
root:x:0:0::/root:/bin/bash
hermes:x:990:990::/var/lib/hermes-rust:/usr/sbin/nologin
hermes-tools:x:991:991::/var/lib/hermes-tools:/usr/sbin/nologin
hermes-mcp:x:992:992::/var/lib/hermes-mcp:/usr/sbin/nologin
hermes-engine:x:993:993::/var/lib/hermes-engine:/usr/sbin/nologin
hermes-p-coder:x:994:994::/var/lib/hermes-tools/profiles/coder:/usr/sbin/nologin
P
    printf 'hermes:x:990:\nhermes-tools:x:991:\nhermes-mcp:x:992:\nhermes-engine:x:993:\nhermes-p-coder:x:994:\n' >"$r.db/group"
    printf 'hermes-rust.service\nhermes-tools.socket\nhermes-mcp.socket\nhermes-engine.socket\nhermes-tools@coder.socket\n' >"$r.db/enabled"
}

mig() { # COMMANDES, sur la racine $R
    # shellcheck disable=SC2016
    DB=$R.db SYS=$R PATH=$BIN:$PATH bash -c '
        set -euo pipefail
        src=$1; r=$2; what=$3
        . "$4"
        . "$src/deploy/migrate-from-hermes.sh"
        FSTAB=$r/etc/fstab YES=1
        fstab_errors() { printf 0; }
        eval "$what"' _ "$ROOT" "$R" "$1" "$WORK/install-lib.sh"
}
snapshot() { (cd "$R" && find . | LC_ALL=C sort | md5sum); cat "$R.db/passwd" "$R/etc/fstab"; }

make_old
before=$(snapshot)
check "plan (--dry-run) sans erreur" mig 'DRY=1; step_migrate; step_migrate_enable'
check "plan : rien n'a changé" test "$before" = "$(snapshot)"

mig 'guard_service_users; step_migrate' >"$WORK/out" 2>&1 || { cat "$WORK/out"; exit 1; }
check "données déplacées" test "$(cat "$R/var/lib/neo/hermes.db")" = base
check "ancien chemin en lien" test "$(readlink "$R/var/lib/hermes-rust")" = neo
check "image du disque renommée" test -f "$R/var/lib/neo-tools.img"
check "fstab : la ligne suit, les autres intactes" test "$(cat "$R/etc/fstab")" = "$(printf '# commentaire hermes\nUUID=1 / ext4 defaults 0 1\n/var/lib/neo-tools.img /var/lib/neo-tools ext4 loop,nodev,nosuid,nofail 0 2')"
check "comptes renommés, uid gardés" test "$(cut -d: -f1,3,6 "$R.db/passwd" | tail -n 5)" = "neo:990:/var/lib/neo
neo-tools:991:/var/lib/neo-tools
neo-mcp:992:/var/lib/neo-mcp
neo-engine:993:/var/lib/neo-engine
neo-p-coder:994:/var/lib/neo-tools/profiles/coder"
check "groupes renommés" test "$(cut -d: -f1 "$R.db/group" | tr '\n' ' ')" = "neo neo-tools neo-mcp neo-engine neo-p-coder "
check "/etc/neo repris" test "$(cat "$R/etc/neo/tools-roots")" = code:ro:/srv/code
D=$R/etc/systemd/system/neo-tools.service.d/roots.conf
check "drop-in repris : chemins et binaire" grep -qx 'ExecStart=/usr/local/bin/neo-toolrunner --socket /run/neo/tools.sock --workspaces /var/lib/neo-tools/workspaces --roots-file /etc/neo/tools-roots' "$D"
check "drop-in repris : vos dossiers et vos variables intacts" test "$(grep -c -e 'ReadOnlyPaths=/srv/hermes-projets' -e 'HERMES_LLM_KEY=x' "$D")" = 2
check "anciennes unités retirées" test -z "$(find "$R/etc/systemd/system" -name 'hermes*')"
check "sysusers d'avant retiré (il recréerait le compte)" test ! -e "$R/etc/sysusers.d/hermes-rust.conf"
check "commande hermes gardée en lien" test "$(readlink "$R/usr/local/bin/hermes")" = neo
check "copie de la base d'avant" test "$(cat "$R/var/lib/neo-migration/before/data/hermes.db")" = base
check_not "deuxième lancement : plus rien à reprendre" mig mig_present
: >"$R.db/systemctl.log"
mig step_migrate_enable >/dev/null
check "réactivés : démon du profil et harnais" test "$(cat "$R.db/systemctl.log")" = "enable --now neo-engine.socket
enable --now neo-tools@coder.socket"

# Retour arrière, après que neo a tourné (base et config reprises, unités et binaires posés).
mv "$R/var/lib/neo/hermes.db" "$R/var/lib/neo/neo.db"
echo 'nouveau: 1' >"$R/var/lib/neo/config.yaml"
sed -i s/hermes-bots/neo-bots/ "$R/var/lib/neo/profiles/coder/profile.yaml"
echo unit >"$R/etc/systemd/system/neo.service"
echo bin >"$R/usr/local/bin/neo-server"
printf '# neo-cli-wrapper\n' >"$R/usr/local/bin/neo"
mig step_revert_migration >"$WORK/out" 2>&1 || { cat "$WORK/out"; exit 1; }
check "retour : base d'avant remise, celle de neo gardée" test "$(cat "$R/var/lib/hermes-rust/hermes.db" "$R/var/lib/hermes-rust/neo.db")" = "base
base"
back=$R
make_old
check "retour : arborescence identique à l'origine" diff -r --no-dereference -x neo.db -x config.yaml.neo -x neo-migration -x 'fstab.neo.bak-*' "$R" "$back"
check "retour : mêmes comptes" test "$(cut -d: -f1,3,6 "$R.db/passwd")" = "$(cut -d: -f1,3,6 "$back.db/passwd")"

# Interruptions : à chaque étape, relancer doit finir le travail.
for stop in mig_backup_data mig_users mig_etc mig_units mig_binaries mig_leftovers; do
    make_old
    mig "$stop() { exit 9; }; step_migrate" >/dev/null 2>&1 || true
    : >"$R.db/enabled" # désactivées par la première tentative
    check "interrompue avant $stop : la relance finit" mig 'step_migrate; ! mig_present'
    check "interrompue avant $stop : données et disque en place" test -f "$R/var/lib/neo/hermes.db" -a -f "$R/var/lib/neo-tools.img" -a ! -e "$R/etc/systemd/system/hermes-rust.service"
    check "interrompue avant $stop : profil à réactiver retenu" grep -qxF neo-tools@coder.socket "$R/var/lib/neo-migration/enable"
done

# Conflits : refus avant le premier changement.
make_old
echo 'neo:x:1000:1000:Neo:/home/neo:/bin/bash' >>"$R.db/passwd"
check_not "un vrai compte neo : refus" mig guard_service_users
check_not "deux comptes : refus" mig step_migrate
make_old
mkdir -p "$R/var/lib/neo" && touch "$R/var/lib/neo/config.yaml"
check_not "deux dossiers de données : refus" mig step_migrate
check "refus : rien n'a bougé" test -f "$R/var/lib/hermes-rust/hermes.db" -a ! -e "$R/var/lib/neo-migration"
make_old
printf '#!/bin/sh\necho "4242 hermes hermes-cli"\n' >"$BIN/ps"
check_not "une CLI encore ouverte : refus" mig step_migrate
check "CLI ouverte : données non déplacées" test -f "$R/var/lib/hermes-rust/hermes.db"
printf '#!/bin/sh\nexit 0\n' >"$BIN/ps"

# Pas d'installation d'avant : rien ne se passe. Un compte hermes de hermes-agent n'est pas le nôtre.
R=$WORK/vierge
mkdir -p "$R/etc/systemd/system" "$R/var/lib" "$R.db"
echo 'hermes:x:1001:1001::/home/hermes:/bin/bash' >"$R.db/passwd"
check_not "compte hermes d'un autre programme : ignoré" mig mig_present

[ "$fails" = 0 ] || { printf '\n%d vérification(s) en échec.\n' "$fails"; exit 1; }
printf '\nTout est bon. Non couvert ici : systemd, usermod et le montage réels (VPS Linux, root).\n'
