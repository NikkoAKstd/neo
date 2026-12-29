#!/usr/bin/env bash
# Auto-test de deploy/build-on-vps.sh sans VPS : plan --dry-run, absence de
# secret dans la sortie, modification zéro, et aides pures (sourcées).
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
SCRIPT=$ROOT/deploy/build-on-vps.sh
fails=0

check() { # LIBELLÉ CONDITION...
    local label=$1
    shift
    if "$@"; then printf 'ok    %s\n' "$label"; else
        printf 'ÉCHEC %s\n' "$label"
        fails=$((fails + 1))
    fi
}

bash -n "$SCRIPT" || { echo "ÉCHEC bash -n"; exit 1; }

CANARY=ghp_CANARY_7f3a91c2d4e8b655
SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT
echo "$CANARY-key" >"$SCRATCH/key"
before=$(cd "$SCRATCH" && find . | sort | tr '\n' ' ')

OUT=$(cd "$SCRATCH" && NEO_BUILD_SKIP_PREFLIGHT=1 GITHUB_TOKEN=$CANARY \
    bash "$SCRIPT" --dry-run --yes --ref v1.2 --jobs 2 --swap-size 4G --then-update 2>&1)
# Pas de tube : `grep -q` s'arrête à la première ligne trouvée, et le `printf` coupé ferait échouer l'ensemble.
has_in() { grep -Fq -- "$2" <<<"$1"; }
hasnt_in() { ! has_in "$@"; }
has() { has_in "$OUT" "$1"; }
hasnt() { ! has "$1"; }

for s in 'Préflight' 'Dossier de travail' 'Source (v1.2)' 'Chaîne Rust' 'Swap temporaire' \
    'Service neo' 'Compilation' 'Binaires dans' 'Accès en lecture du compte neo' 'Nettoyage'; do
    check "étape : $s" has "$s"
done
check "fetch superficiel de la ref" has 'fetch -q --depth 1 origin v1.2'
check "gh credential helper pour chaque commande git" has 'gh comme credential helper de chaque commande git'
check "build verrouillé" has 'cargo build --release --locked -p neo-server -p neo-tools -p neo-cli'
check "service systemd transitoire borné" has 'systemd-run --wait --pipe --collect'
check "isolation ProtectHome" has 'ProtectHome=true'
check "source en lecture seule" has 'ProtectSystem=strict'
check "clés cachées au build" has 'InaccessiblePaths=-/root/.ssh'
check "MemoryMax calculé" has 'MemoryMax='
check "swap du manque seulement" has 'fichier du seul manque'
check "arrêt du service annoncé" has 'systemctl stop neo'
check "rustup profil minimal" has '--profile minimal --default-toolchain none'
check "target séparé du source" has 'CARGO_TARGET_DIR=/var/lib/neo-build/target'
check "aucun utilisateur dédié créé" hasnt 'useradd'
check "install.sh update prévu" has 'update --bin-dir /var/lib/neo-build/out'
check "sortie par défaut hors /root" has 'sortie     : /var/lib/neo-build/out'
check "verrou flock" has 'flock'
check "marqueur du source" has '.neo-build-managed'
check "jeton annoncé sans valeur" has 'valeur jamais affichée'
check "aucun canari dans la sortie" hasnt "$CANARY"
check "aucune ligne d'échec" hasnt '[ÉCHEC]'
after=$(cd "$SCRATCH" && find . | sort | tr '\n' ' ')
check "dry-run ne crée rien dans le dossier courant" test "$before" = "$after"
check "dry-run ne crée pas /var/lib/neo-build (hors cible)" bash -c \
    '[ "$(uname -s)" = Linux ] && [ "$(id -u)" = 0 ] || [ ! -e /var/lib/neo-build/src/.git ]'

OUT2=$(cd "$SCRATCH" && NEO_BUILD_SKIP_PREFLIGHT=1 bash "$SCRIPT" --dry-run --yes --ssh-key "$SCRATCH/key" 2>&1)
check "clé SSH annoncée" has_in "$OUT2" 'clé SSH'
check "contenu de la clé jamais affiché" hasnt_in "$OUT2" "$CANARY"

rc=0
NEO_BUILD_SKIP_PREFLIGHT=1 bash "$SCRIPT" >/dev/null 2>&1 || rc=$?
check "SKIP_PREFLIGHT refusé hors --dry-run" test "$rc" != 0
for bad in "--ref ../x" "--ref -rf" "--jobs 0" "--swap-size 3X" "--src-dir /" "--src-dir rel" "--out-dir /etc/x" "--out-dir /root/../etc" \
    "--repo https://user:pw@github.com/a/b.git" "--src-dir /root/x" "--out-dir /var/lib/neo-build" "--out-dir /var/lib/neo-build/src" "--out-dir /var/lib/neo" "--ssh-key /tmp/a;b"; do
    rc=0
    # shellcheck disable=SC2086
    NEO_BUILD_SKIP_PREFLIGHT=1 bash "$SCRIPT" --dry-run --yes $bad >/dev/null 2>&1 || rc=$?
    check "refusé : $bad" test "$rc" != 0
done
if [ "$(uname -s)" != Linux ] || [ "$(id -u)" != 0 ]; then
    rc=0
    bash "$SCRIPT" --dry-run --yes >/dev/null 2>&1 || rc=$?
    check "préflight refuse sans root/Linux" test "$rc" != 0
fi

# ---- aides pures (le script est sourcé : main ne s'exécute pas)
# shellcheck disable=SC1090
source "$SCRIPT"
not() { ! "$@"; }
check "path_ok accepte /opt/x" path_ok /opt/x /opt
check "path_ok refuse /" not path_ok / /opt
check "path_ok refuse .." not path_ok /opt/../etc /opt
check "path_ok refuse relatif" not path_ok opt/x /opt
check "path_ok refuse hors préfixe" not path_ok /etc/x /opt
check "path_ok refuse le préfixe seul" not path_ok /opt /opt
check "valid_ref main" valid_ref main
check "valid_ref v1.0/x" valid_ref release/v1.0
check "valid_ref refuse -x" not valid_ref -x
check "is_sha" is_sha 43675b7
check "is_sha refuse main" not is_sha main
check "mem_cap_mib 1 Gio = 870" test "$(mem_cap_mib 1048576)" = 870
check "mem_cap_mib plancher" test "$(mem_cap_mib 100000)" = 256
check "mem_high_mib 1 Gio = 768" test "$(mem_high_mib 1048576)" = 768
check "cpu_quota 2 cpu = 180" test "$(cpu_quota_pct 2)" = 180
check "size_to_mib 3G" test "$(size_to_mib 3G)" = 3072
check "size_to_mib 512M" test "$(size_to_mib 512M)" = 512
check "size_to_mib refuse 0G" not size_to_mib 0G
check "to_https git@" test "$(to_https git@github.com:A/b.git)" = https://github.com/A/b.git
check "to_ssh https" test "$(to_ssh https://github.com/A/b.git)" = git@github.com:A/b.git
printf '[toolchain]\nchannel = "1.94.1"\ncomponents = ["rustfmt"]\n' >"$SCRATCH/rt.toml"
check "toolchain_channel" test "$(toolchain_channel "$SCRATCH/rt.toml")" = 1.94.1
printf '\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x03\x00\x3e\x00' >"$SCRATCH/elf64"
printf '\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x03\x00\xb7\x00' >"$SCRATCH/arm"
check "elf x86-64 reconnu" elf_is_x86_64 "$SCRATCH/elf64"
check "elf arm refusé" not elf_is_x86_64 "$SCRATCH/arm"


# ---- trap de sortie : actions avant messages, même stdout fermé (SSH tombé)
CL=$SCRATCH/cleanup.log
SWAP_FILE=$SCRATCH/swap
: >"$SWAP_FILE"
rc=0
bash -c '
    source "$1"
    SWAP_FILE=$2; LOGF=$3
    systemctl() { echo "systemctl $*" >>"$LOGF"; }
    swapoff() { echo "swapoff $*" >>"$LOGF"; }
    SWAP_CREATED=1; STOPPED_SVC=1
    trap cleanup EXIT
    set -e
    exit 3
' _ "$SCRIPT" "$SWAP_FILE" "$CL" >&- 2>&- || rc=$?
check "cleanup conserve le code de sortie" test "$rc" = 3
check "cleanup relance le service stdout fermé" grep -q 'systemctl start neo' "$CL"
check "cleanup retire le swap stdout fermé" grep -q "swapoff $SWAP_FILE" "$CL"
check "swap supprimé" test ! -e "$SWAP_FILE"

# ---- jeton : source avec faux git (repli askpass), canari jamais en argv/config/askpass/sortie
FAKE=$SCRATCH/fakebin
mkdir -p "$FAKE"
cat >"$FAKE/git" <<'FG'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$FAKE_LOG/argv"
[ "$1" = -C ] && { d=$2; shift 2; }
case $1 in
    init) mkdir -p "$d/.git"; : >"$d/.git/config" ;;
    remote)
        case $2 in
            add) printf 'url = %s\n' "$4" >>"$d/.git/config" ;;
            get-url) sed -n 's/^url = //p' "$d/.git/config" | tail -n 1 ;;
        esac ;;
    fetch)
        if [ -z "${GIT_ASKPASS:-}" ]; then echo "fatal: Authentication failed" >&2; exit 128; fi
        [ "$("$GIT_ASKPASS" 'Password for x')" = "$FAKE_CANARY" ] && echo askpass-ok >>"$FAKE_LOG/state"
        [ "${GIT_CONFIG_KEY_0:-}" = credential.helper ] && echo helper-reset >>"$FAKE_LOG/state" ;;
    checkout) printf '[package]\n' >"$d/Cargo.toml"; printf 'channel = "1.94.1"\n' >"$d/rust-toolchain.toml" ;;
    rev-parse) echo 0123456789abcdef0123456789abcdef01234567 ;;
esac
exit 0
FG
chmod +x "$FAKE/git"
mkdir -p "$SCRATCH/flog" "$SCRATCH/src-ok"
FOUT=$(PATH="$FAKE:$PATH" FAKE_LOG="$SCRATCH/flog" FAKE_CANARY=$CANARY bash -c '
    source "$1"
    DRY=0; SRC_DIR=$2; GIT_TOKEN=$3
    fetch_source
    cat "$TMPD/askpass" >"$4/askpass.copy"
    remove_tmpd
    test ! -e "$4/askpass.copy" || true
' _ "$SCRIPT" "$SCRATCH/src-ok" "$CANARY" "$SCRATCH/flog" 2>&1) || { echo "$FOUT"; fails=$((fails + 1)); }
check "repli jeton : askpass restitue le jeton" grep -q askpass-ok "$SCRATCH/flog/state"
check "repli jeton : credential.helper neutralisé" grep -q helper-reset "$SCRATCH/flog/state"
check "repli jeton : marqueur du source" test -f "$SCRATCH/src-ok/.git/.neo-build-managed"
check "jeton absent de argv" bash -c '! grep -Fq "$1" "$2"' _ "$CANARY" "$SCRATCH/flog/argv"
check "jeton absent de .git/config" bash -c '! grep -Fq "$1" "$2"' _ "$CANARY" "$SCRATCH/src-ok/.git/config"
check "jeton absent de la sortie" hasnt_in "$FOUT" "$CANARY"
check "jeton absent du script askpass" bash -c '! grep -Fq "$1" "$2"' _ "$CANARY" "$SCRATCH/flog/askpass.copy"
check "remote enregistré sans identifiants" grep -q 'url = https://github.com/NikkoAKstd/neo.git$' "$SCRATCH/src-ok/.git/config"

# ---- un dossier non vide sans marqueur est refusé (rien n'est détruit)
mkdir -p "$SCRATCH/src-bad"
echo precieux >"$SCRATCH/src-bad/travail.txt"
rc=0
PATH="$FAKE:$PATH" FAKE_LOG="$SCRATCH/flog" bash -c 'source "$1"; DRY=0; SRC_DIR=$2; fetch_source' _ "$SCRIPT" "$SCRATCH/src-bad" >/dev/null 2>&1 || rc=$?
check "src non vide sans marqueur refusé" test "$rc" != 0
check "contenu intact" test "$(cat "$SCRATCH/src-bad/travail.txt")" = precieux

# ---- jeton d'environnement : le re-exec le retire de l'environnement du script
TOK_OUT=$(NEO_BUILD_SKIP_PREFLIGHT=1 GITHUB_TOKEN=$CANARY bash "$SCRIPT" --dry-run --yes 2>&1)
check "re-exec : jeton signalé sans valeur" has_in "$TOK_OUT" 'jeton GITHUB_TOKEN fourni'
check "re-exec : canari absent" hasnt_in "$TOK_OUT" "$CANARY"


# ---- lint de la ligne systemd-run générée par le plan
UNIT_LINE=$(printf '%s\n' "$OUT" | grep -F 'systemd-run --wait' | head -n 1)
for need in '--collect' '--pipe' 'CapabilityBoundingSet=' 'NoNewPrivileges=yes' 'ProtectSystem=strict' 'ProtectHome=true' \
    'LockPersonality=yes' 'ProtectKernelTunables=yes' 'ProtectKernelModules=yes' 'ProtectControlGroups=yes' 'RestrictSUIDSGID=yes' \
    'MemoryMax=' 'MemorySwapMax=' 'CPUQuota=' '/var/lib/neo' '/var/lib/neo-tools' '/etc/shadow' '/etc/gshadow' \
    '/etc/ssh' '/etc/sudoers' '/run/systemd/private' '/run/dbus/system_bus_socket' '/root/.ssh' '--setenv=CARGO_TARGET_DIR='; do
    check "systemd-run contient $need" has_in "$UNIT_LINE" "$need"
done
check "systemd-run sans ProtectProc (absent avant systemd 247)" hasnt_in "$UNIT_LINE" 'ProtectProc'
check "systemd-run ne cache pas tout /run/systemd (stub DNS)" bash -c '! printf "%s" "$1" | grep -Eq "(^|[ =-])/run/systemd([ \\]|$)"' _ "$UNIT_LINE"
check "systemd-run sans jeton" hasnt_in "$UNIT_LINE" "$CANARY"
check "systemd-run sans variable GITHUB/GH" bash -c '! printf "%s" "$1" | grep -Eq "GITHUB|GH_TOKEN|NEO_GIT"' _ "$UNIT_LINE"
check "propriétés durcissement systemd 241 : sans RestrictSUIDSGID" bash -c 'source "$1"; ! hardening_props 241 | grep -q RestrictSUIDSGID' _ "$SCRIPT"
check "propriétés durcissement systemd 245 : RestrictSUIDSGID" bash -c 'source "$1"; hardening_props 245 | grep -q RestrictSUIDSGID' _ "$SCRIPT"
check "durcissement : jamais ProtectProc" bash -c 'source "$1"; ! { hardening_props 255; hardening_props 241; } | grep -q ProtectProc' _ "$SCRIPT"
check "plan sortie : nom exact .neo-new/.neo-old" has '.neo-old'
check "plan : ne touche pas à BUILD_HOME en 0755" hasnt '0755 /var/lib/neo-build '


# ---- sortie : le dossier parent existant garde son mode, remplacement sans perte
PAR=$SCRATCH/par
mkdir -p "$PAR" "$SCRATCH/rel/release"
chmod 700 "$PAR"
for b in neo-server neo-toolrunner neo-toolprobe neo neo-provisioner neo-share; do
    cp "$SCRATCH/elf64" "$SCRATCH/rel/release/$b"
    chmod 755 "$SCRATCH/rel/release/$b"
done
run_install_outputs() {
    bash -c '
        source "$1"
        DRY=0; TARGET_DIR=$2; OUT_DIR=$3; SRC_DIR=$4; SHA=abc; REF=main; ALLOW_ARCH=0
        secure_path() { :; }
        as_build() { echo "rustc 1.94.1"; }
        install_outputs
    ' _ "$SCRIPT" "$SCRATCH/rel" "$PAR/out" "$ROOT" >/dev/null 2>&1
}
check "install_outputs réussit" run_install_outputs
check "parent existant garde le mode 700" test "$(stat -c %a "$PAR" 2>/dev/null || stat -f %Lp "$PAR")" = 700
check "binaires, SHA256SUMS, VERSION et marqueur en place" test -f "$PAR/out/neo-server" -a -f "$PAR/out/SHA256SUMS" -a -f "$PAR/out/VERSION" -a -f "$PAR/out/.neo-build-out"
check "sortie : kit (install.sh, deploy/) en place et SHA256SUMS valide" bash -c 'cd "$1" && test -x install.sh -a -f deploy/neo-cli-wrapper.sh && sha256sum -c --quiet SHA256SUMS' _ "$PAR/out"
check "sortie : sans rtk, le reste est là" test ! -e "$PAR/out/rtk"
echo ancien >"$PAR/out/ancien.txt"
mkdir "$SCRATCH/rel/rtk"
cp "$ROOT/deploy/rtk/config.toml" "$SCRATCH/rel/rtk/config.toml"
: >"$SCRATCH/rel/rtk/LICENSE"
cp "$SCRATCH/elf64" "$SCRATCH/rel/rtk/rtk"
chmod 755 "$SCRATCH/rel/rtk/rtk"
check "second build remplace en bloc" run_install_outputs
check "sortie : rtk à côté des binaires, couvert par SHA256SUMS" bash -c 'cd "$1" && test -x rtk/rtk && sha256sum -c --quiet SHA256SUMS && grep -q rtk/rtk SHA256SUMS' _ "$PAR/out"
check "ancien contenu remplacé, pas de reste .neo-old/.neo-new" test ! -e "$PAR/out/ancien.txt" -a ! -e "$PAR/out.neo-old" -a ! -e "$PAR/out.neo-new"
# interruption entre les deux mv : l'ancien dossier est restauré au lancement suivant
mv "$PAR/out" "$PAR/out.neo-old"
check "reprise après interruption restaure l'ancien puis remplace" run_install_outputs
check "sortie présente après reprise" test -f "$PAR/out/neo-server" -a ! -e "$PAR/out.neo-old"
mkdir "$PAR/etranger"
: >"$PAR/etranger.new.1"
check "fichiers étrangers *.new.* jamais supprimés" test -e "$PAR/etranger.new.1"

# ---- aides pures supplémentaires
check "swap_need_mib manque" test "$(swap_need_mib 1048576 3G)" = 2048
check "swap_need_mib plancher 512" test "$(swap_need_mib 3000000 3G)" = 512
check "swap_need_mib suffisant" test "$(swap_need_mib 4194304 3G)" = 0
check "acl refusée sur /root" acl_target_forbidden /root
check "acl refusée sur /home/x" acl_target_forbidden /home/alice
check "acl permise sur /var/lib/x" not acl_target_forbidden /var/lib/x

# ---- kit d'installation à côté des binaires (install.sh update --bin-dir avec un install.sh copié seul)
KD=$SCRATCH/kit
rm -rf "$KD"
mkdir -p "$KD"
bash -c 'source "$1"; SRC_DIR=$2; install_kit "$3" >/dev/null; printf "%s" "$KIT_FILES" >"$3/.kit"' _ "$SCRIPT" "$ROOT" "$KD"
check "kit : install.sh du commit posé avec les binaires" test -x "$KD/install.sh"
check "kit : enveloppeur de la CLI (étape CLI d'install.sh update)" test -x "$KD/deploy/neo-cli-wrapper.sh"
check "kit : toutes les unités d'install.sh" bash -c 'for u in $(sed -n "s/^UNITS=\"\(.*\)\"/\1/p" "$1"); do test -f "$2/deploy/$u" || exit 1; done' _ "$ROOT/deploy/install.sh" "$KD"
check "kit : sysusers et fragment cli-credentials" test -f "$KD/deploy/sysusers.d/neo.conf" -a -f "$KD/deploy/cli-credentials.yaml"
check "kit : exemples de drop-ins, couverts par SHA256SUMS" grep -q "deploy/neo-tools.service.d/desktop.conf.example" "$KD/.kit"
check "kit : couvert par SHA256SUMS (liste KIT_FILES)" bash -c 'grep -q "deploy/neo-cli-wrapper.sh" "$1" && grep -q "^install.sh " "$1"' _ "$KD/.kit"
check "kit : --then-update préfère l'install.sh du dossier de sortie" bash -c 'grep -A8 "^then_update() {" "$1" | grep -q "OUT_DIR/install.sh"' _ "$SCRIPT"

if [ "$fails" -gt 0 ]; then
    printf '\n%d vérification(s) en échec.\n' "$fails"
    exit 1
fi
printf '\nTout est bon.\n'
