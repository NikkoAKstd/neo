#!/usr/bin/env bash
# Auto-test de deploy/install.sh sans VPS ni bats :
#  - le plan (--dry-run) sur n'importe quel système : étapes, absence de secrets ;
#  - des fonctions pures et les gardes de sûreté, en sourçant le script dans un
#    dossier temporaire (liens symboliques plantés, fstab, config.yaml, sonde).
# Les flux réels (systemd, montage loop, runuser, sudo) ne s'exécutent que sur
# un VPS Linux en root : ils ne sont PAS couverts ici.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
INSTALL=$ROOT/deploy/install.sh
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fails=0

pass() { printf 'ok    %s\n' "$1"; }
fail() {
    printf 'ÉCHEC %s\n' "$1"
    fails=$((fails + 1))
}
check() { # LIBELLÉ CONDITION... (la condition ne produit pas de sortie utile)
    local label=$1
    shift
    if "$@" >/dev/null 2>&1; then pass "$label"; else fail "$label"; fi
}
check_not() { # LIBELLÉ COMMANDE... : doit échouer
    local label=$1
    shift
    if "$@" >/dev/null 2>&1; then fail "$label"; else pass "$label"; fi
}
contains() { # LIBELLÉ TEXTE MOTIF (chaîne fixe)
    if grep -Fq -- "$3" <<<"$2"; then pass "$1"; else fail "$1"; fi
}
lacks() { # LIBELLÉ TEXTE MOTIF
    if grep -Fq -- "$3" <<<"$2"; then fail "$1"; else pass "$1"; fi
}

bash -n "$INSTALL" && bash -n "$ROOT/scripts/package-release.sh" || {
    echo "ÉCHEC bash -n"
    exit 1
}

# ------------------------------------------------------------------ le plan
SECRET_LLM=sk-test-llm-9f3a1c77
SECRET_TAV=tvly-test-5b2e88d0
OUT=$(NEO_INSTALL_SKIP_PREFLIGHT=1 NEO_LLM_KEY=$SECRET_LLM NEO_TAVILY_KEY=$SECRET_TAV \
    bash "$INSTALL" install --dry-run --yes --tailscale-login test@example.com 2>&1)

for s in 'Préflight' 'Diagnostic de la machine' 'Utilisateurs statiques' 'Binaires dans /usr/local/bin' \
    'Disque borné des outils' 'Unités systemd' 'Démarrage des services' 'Secrets' 'Configuration' \
    'Tailscale Serve' 'Vérifications finales' 'rien ne sera modifié'; do
    contains "étape : $s" "$OUT" "$s"
done
contains "fallocate / mkfs prévus" "$OUT" 'mkfs.ext4 -q -m 0'
contains "ligne fstab prévue" "$OUT" 'loop,nodev,nosuid'
contains "socket activé" "$OUT" 'systemctl enable --now neo-tools.socket'
contains "login ajouté au plan" "$OUT" 'test@example.com'
lacks "pas de secret LLM dans la sortie" "$OUT" "$SECRET_LLM"
lacks "pas de secret Tavily dans la sortie" "$OUT" "$SECRET_TAV"
lacks "aucune ligne d'échec en dry-run" "$OUT" '[ÉCHEC]'

if [ "$(uname -s)" != Linux ]; then
    rc=0
    OUT2=$(bash "$INSTALL" --dry-run 2>&1) || rc=$?
    [ "$rc" = 1 ] && pass "préflight échoue proprement hors Linux (code 1)" || fail "préflight hors Linux (code $rc)"
    contains "message de préflight" "$OUT2" 'Linux'
fi
check_not "--purge refusé sans uninstall" bash "$INSTALL" --purge
OUT3=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" uninstall --purge --dry-run 2>&1)
contains "plan de purge : confirmation PURGER" "$OUT3" 'PURGER'

# ------------------------------------------------------------ Poste Linux
if [ ! -f /etc/systemd/system/neo.service ]; then
    W=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" tools --dry-run --for-user alice 2>&1)
    contains "poste : socket réservé au compte" "$W" 'neo-tools.socket.d/person.conf : SocketUser=alice'
    contains "poste : démon installé" "$W" '/usr/local/bin/neo-toolrunner'
    contains "poste : disque borné" "$W" 'loop,nodev,nosuid'
    contains "poste : socket activé" "$W" 'systemctl enable --now neo-tools.socket'
    for s in neo-server neo.service neo-mcp.s config.yaml 'Tailscale Serve' neo-provisioner; do
        lacks "poste : rien de $s" "$W" "$s"
    done
    lacks "poste : aucun échec au plan" "$W" '[ÉCHEC]'
    for u in root neo neo-tools 'a;b' ''; do
        check_not "poste : compte « $u » refusé" env -u SUDO_USER NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" tools --dry-run --for-user "$u"
    done
    contains "poste : sans sudo, le compte vient de celui qui le lance" \
        "$(SUDO_USER=bob NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" tools --dry-run 2>&1)" 'SocketUser=bob'
fi
check_not "--for-user refusé sans tools" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --for-user alice

# ------------------------------------------------------------ Démon MCP
contains "unité neo-mcp.socket installée" "$OUT" '/etc/systemd/system/neo-mcp.socket'
contains "unité neo-mcp.service installée" "$OUT" '/etc/systemd/system/neo-mcp.service'
contains "socket MCP activé" "$OUT" 'systemctl enable --now neo-mcp.socket'
contains "lanceurs refusés par défaut" "$OUT" 'lanceurs MCP refusés (défaut)'
lacks "pas de drop-in de lanceurs sans l'option" "$OUT" 'launchers.conf'
contains "vérifications finales du démon MCP au plan" "$OUT" 'neo-mcp.service démarré, stable, sans mcp_cgroup_failed'
OUT4=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --mcp-allow-launchers 2>&1)
contains "--mcp-allow-launchers : drop-in planifié" "$OUT4" 'écrire /etc/systemd/system/neo-mcp.service.d/launchers.conf : ExecStart= ExecStart=/usr/local/bin/neo-toolrunner --mcp --socket /run/neo/mcp.sock --mcp-state /var/lib/neo-mcp --max-live 2 --allow-launchers'
contains "--mcp-allow-launchers : risque dit" "$OUT4" 'téléchargent du code à chaque démarrage'
contains "--mcp-allow-launchers : config.yaml aussi" "$OUT4" 'mcp.allow_launchers: true'
contains "purge : état MCP supprimé" "$OUT3" 'rm -rf --one-file-system -- /var/lib/neo-mcp'
contains "purge : utilisateur neo-mcp supprimé" "$OUT3" 'userdel neo-mcp'
contains "désinstallation : socket MCP arrêté" "$OUT3" 'systemctl disable --now neo-mcp.socket'

# Valeurs exactes de l'unité et du socket (cahier de la tâche 13).
MU=$ROOT/deploy/neo-mcp.service
MS=$ROOT/deploy/neo-mcp.socket
has_line() { grep -qxF -- "$2" "$1"; }
for l in 'ExecStart=/usr/local/bin/neo-toolrunner --mcp --socket /run/neo/mcp.sock --mcp-state /var/lib/neo-mcp --max-live 2' \
    'User=neo-mcp' 'Group=neo-mcp' 'StateDirectory=neo-mcp' 'StateDirectoryMode=0700' 'Delegate=yes' \
    'KillMode=control-group' 'MemoryHigh=256M' 'MemoryMax=288M' 'MemorySwapMax=0' 'TasksMax=160' 'CPUQuota=100%' \
    'ProtectProc=ptraceable' 'ProcSubset=pid' 'ProtectSystem=strict' 'ReadWritePaths=/var/lib/neo-mcp' \
    'ProtectHome=yes' 'PrivateDevices=yes' 'NoNewPrivileges=yes' 'CapabilityBoundingSet=' 'AmbientCapabilities=' \
    'Requires=neo-mcp.socket' 'RestrictNamespaces=yes' 'RestrictSUIDSGID=yes'; do
    check "unité MCP : $l" has_line "$MU" "$l"
done
check_not "unité MCP : aucune Environment=/EnvironmentFile=" grep -qE '^(Environment|EnvironmentFile)=' "$MU"
check_not "unité MCP : pas de --allow-launchers par défaut" grep -qE '^ExecStart=.*--allow-launchers' "$MU"
check "unité MCP : /tmp privé de 32 Mio" grep -qE '^TemporaryFileSystem=/tmp:size=32M' "$MU"
inacc=$(sed -n 's/^InaccessiblePaths=//p' "$MU" | tr '\n' ' ')
for p in /var/lib/neo /var/lib/neo-tools /etc/neo.env /run/tailscale /var/run/tailscale; do
    case " $inacc " in *" -$p "*) pass "unité MCP : $p masqué" ;; *) fail "unité MCP : $p non masqué ($inacc)" ;; esac
done
for l in 'ListenStream=/run/neo/mcp.sock' 'SocketUser=neo' 'SocketGroup=neo' 'SocketMode=0600'; do
    check "socket MCP : $l" has_line "$MS" "$l"
done
# Harnais externes (uid dédié neo-engine) : unités toujours installées, socket activé seulement avec --engine.
EU=$ROOT/deploy/neo-engine.service
ES=$ROOT/deploy/neo-engine.socket
for l in 'User=neo-engine' 'Group=neo-engine' 'StateDirectory=neo-engine' 'StateDirectoryMode=0700' 'Delegate=yes' \
    'KillMode=control-group' 'MemorySwapMax=0' 'CPUQuota=100%' 'ProtectProc=invisible' 'ProtectSystem=strict' \
    'ReadWritePaths=/var/lib/neo-engine' 'ProtectHome=yes' 'PrivateDevices=yes' 'NoNewPrivileges=yes' \
    'CapabilityBoundingSet=' 'AmbientCapabilities=' 'Requires=neo-engine.socket' 'RestrictNamespaces=yes'; do
    check "unité engine : $l" has_line "$EU" "$l"
done
check_not "unité engine : aucune Environment=/EnvironmentFile=" grep -qE '^(Environment|EnvironmentFile)=' "$EU"
check "unité engine : démarre en --engine" grep -qE '^ExecStart=/usr/local/bin/neo-toolrunner --engine ' "$EU"
einacc=$(sed -n 's/^InaccessiblePaths=//p' "$EU" | tr '\n' ' ')
for p in /var/lib/neo /var/lib/neo-tools /var/lib/neo-mcp /etc/neo.env /run/neo; do
    case " $einacc " in *" -$p "*) pass "unité engine : $p masqué" ;; *) fail "unité engine : $p non masqué ($einacc)" ;; esac
done
for l in 'ListenStream=/run/neo/engine.sock' 'SocketUser=neo' 'SocketGroup=neo' 'SocketMode=0600'; do
    check "socket engine : $l" has_line "$ES" "$l"
done
# Les listes d'adresses refusées sont les mêmes que celles de l'unité MCP.
check "unité engine : mêmes IPAddressDeny que l'unité MCP" test "$(grep '^IPAddressDeny=' "$EU")" = "$(grep '^IPAddressDeny=' "$MU")"
# Le dossier n'existe pas sur un Ubuntu neuf : il est créé avant d'y copier le fichier.
check "sysusers : dossier créé avant la copie" awk '/install -d .*\/etc\/sysusers\.d$/ { d = NR } /install -m 0644 .*\/etc\/sysusers\.d\/neo\.conf$/ { f = NR } END { exit !(d && f && d < f) }' <<<"$OUT"
check "sysusers : neo-engine déclaré" grep -qE '^u +neo-engine ' "$ROOT/deploy/sysusers.d/neo.conf"
contains "engine : unité installée" "$OUT" '/etc/systemd/system/neo-engine.service'
check "outils : état MCP masqué à shell_exec" grep -qE '^InaccessiblePaths=.* -/var/lib/neo-mcp( |$)' "$ROOT/deploy/neo-tools.service"
SU=$ROOT/deploy/sysusers.d/neo.conf
check "sysusers : ligne neo-mcp" grep -qxE 'u[[:space:]]+neo-mcp[[:space:]]+-[[:space:]]+"neo MCP daemon"[[:space:]]+/var/lib/neo-mcp' "$SU"
check_not "sysusers : aucune ligne m (appartenance de groupe)" grep -qE '^m[[:space:]]' "$SU"

# Options invalides.
for bad in "--tools-disk-size 2g" "--tools-disk-size 0G" "--tools-disk-size 2GiB" "--tools-disk-size 10" \
    "--tools-disk-path /dev/sda" "--tools-disk-path /var/lib/neo/x.img" "--tools-disk-path rel.img" \
    "--tools-disk-path /var/../etc/x.img"; do
    # shellcheck disable=SC2086
    check_not "option refusée : $bad" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" --dry-run $bad
done
check "option acceptée : --tools-disk-size 512M" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" --dry-run --yes --tools-disk-size 512M

# SKIP_PREFLIGHT sans --dry-run : refusé AVANT toute élévation (faux sudo qui
# marque son appel : il ne doit jamais être appelé).
FAKEBIN=$WORK/fakebin
mkdir -p "$FAKEBIN"
printf '#!/bin/sh\ntouch "%s/sudo-called"\nexit 99\n' "$WORK" >"$FAKEBIN/sudo"
chmod +x "$FAKEBIN/sudo"
rc=0
PATH="$FAKEBIN:$PATH" NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install >/dev/null 2>&1 || rc=$?
[ "$rc" != 0 ] && pass "SKIP_PREFLIGHT refusé hors --dry-run" || fail "SKIP_PREFLIGHT accepté hors --dry-run"
[ ! -e "$WORK/sudo-called" ] && pass "sudo jamais appelé avant le refus" || fail "sudo a été appelé"
if [ "$(id -u)" != 0 ]; then
    rc=0
    PATH="$FAKEBIN:$PATH" bash "$INSTALL" install --yes >/dev/null 2>&1 || rc=$?
    [ -e "$WORK/sudo-called" ] && pass "sans root, l'installation passe bien par sudo (faux sudo appelé)" || fail "sudo non appelé sans root"
fi

# ---------------------------------------------------- fonctions et gardes
LIB=$WORK/lib.sh
sed '$d' "$INSTALL" >"$LIB"
lib() { LIB=$LIB WORK=$WORK bash -c 'source "$LIB"; as_neo() { (cd / && "$@"); }; '"$1"; }

# Gardes : liens symboliques plantés.
G=$WORK/guard
mkdir -p "$G/dir"
: >"$G/regular"
printf 'cible\n' >"$G/target"
ln -s "$G/target" "$G/link"
ln -s "$G/dir" "$G/dirlink"
ln -s "$G/absent" "$G/dangling"
mkfifo "$G/fifo" 2>/dev/null || true
check "garde : fichier ordinaire accepté" lib "refuse_unsafe_file '$G/regular'"
check "garde : chemin absent accepté" lib "refuse_unsafe_file '$G/absent'"
check_not "garde : lien symbolique refusé" lib "refuse_unsafe_file '$G/link'"
check_not "garde : lien pendant refusé" lib "refuse_unsafe_file '$G/dangling'"
check_not "garde : dossier refusé comme fichier" lib "refuse_unsafe_file '$G/dir'"
[ -p "$G/fifo" ] && check_not "garde : tube refusé" lib "refuse_unsafe_file '$G/fifo'"
check "garde dossier : dossier accepté" lib "refuse_unsafe_dir '$G/dir'"
check_not "garde dossier : lien refusé" lib "refuse_unsafe_dir '$G/dirlink'"

# .env : un lien planté est refusé et sa cible reste intacte ; sinon 0600.
E=$WORK/state
mkdir -p "$E"
ln -s "$G/target" "$E/.env"
check_not "env_set : refus sur .env lien symbolique" lib "STATE_DIR='$E'; ENV_FILE='$E/.env'; SECRET_VALUE=abc123; env_set FOO"
[ "$(cat "$G/target")" = cible ] && pass "env_set : cible du lien intacte" || fail "env_set a écrit à travers le lien"
rm -f "$E/.env"
check "env_set : création" lib "STATE_DIR='$E'; ENV_FILE='$E/.env'; SECRET_VALUE=abc123; env_set FOO; SECRET_VALUE=zzz; env_set BAR; SECRET_VALUE=new456; env_set FOO"
[ "$(grep -c '^FOO=new456$' "$E/.env")" = 1 ] && [ "$(grep -c '^BAR=zzz$' "$E/.env")" = 1 ] && pass "env_set : remplacement sans doublon" || fail "env_set : contenu inattendu"
# GNU d'abord : sous Linux `stat -f` réussit mais décrit le système de fichiers, pas le fichier.
mode=$(stat -c '%a' "$E/.env" 2>/dev/null || stat -f '%Lp' "$E/.env")
[ "$mode" = 600 ] && pass "env_set : mode 0600" || fail "env_set : mode $mode"
check_not "env_set : valeur avec espace refusée" lib "STATE_DIR='$E'; ENV_FILE='$E/.env'; SECRET_VALUE='a b'; env_set X"
lacks "env_set : pas de nom de secret dans un fichier temporaire oublié" "$(ls -A "$E")" '.env.'

# Sonde.
cp_() { lib "classify_probe $1 \"\$2\"" 2>/dev/null; }
r=$(lib 'classify_probe 0 "ok=true truncated=false bytes=18
neo-probe-ok"'); [ "$r" = ok ] && pass "sonde : ok" || fail "sonde ok ($r)"
r=$(lib 'classify_probe 1 "ok=false truncated=false bytes=40
the tool daemon did not answer in time"'); [ "$r" = infra ] && pass "sonde : « did not answer in time » = infra (échec dur)" || fail "sonde timeout ($r)"
r=$(lib 'classify_probe 1 "ok=false bytes=1
the connection to the tool daemon was lost during the call"'); [ "$r" = infra ] && pass "sonde : connexion perdue = infra" || fail "sonde perdue ($r)"
r=$(lib 'classify_probe 1 "ok=false bytes=1
the tool daemon is unavailable"'); [ "$r" = infra ] && pass "sonde : indisponible = infra" || fail "sonde indisponible ($r)"
r=$(lib 'classify_probe 1 "ok=false bytes=30
shell_exec is disabled: cgroup"'); [ "$r" = toolfail ] && pass "sonde : shell_exec refusé = toolfail (échec)" || fail "sonde toolfail ($r)"
r=$(lib 'classify_probe 2 "neo-toolprobe: the tool daemon is unreachable"'); [ "$r" = unreachable ] && pass "sonde : code 2 = injoignable" || fail "sonde 2 ($r)"
r=$(lib 'classify_probe 124 ""'); [ "$r" = unreachable ] && pass "sonde : délai dépassé = injoignable" || fail "sonde 124 ($r)"

# Résolveurs : jamais de bouclage dans un drop-in, même avec --allow-resolvers.
printf 'nameserver 127.0.0.1\n' >"$WORK/rc-lo"
r=$(lib "RESOLV_CONF='$WORK/rc-lo'; DRY=1; YES=1; ALLOW_MAGICDNS=1; step_resolvers" 2>&1 </dev/null || true)
contains "résolveur 127.0.0.1 : refus définitif" "$r" "JAMAIS admis"
lacks "résolveur 127.0.0.1 : aucun drop-in planifié" "$r" "écrire"
printf 'nameserver 100.101.1.2\n' >"$WORK/rc-ts"
r=$(lib "RESOLV_CONF='$WORK/rc-ts'; DRY=1; YES=1; ALLOW_MAGICDNS=1; step_resolvers" 2>&1 </dev/null || true)
contains "résolveur d'un autre nœud du tailnet : refusé sans confirmation" "$r" "refusé en mode non interactif"

# Un drop-in de lanceurs d'une installation précédente est signalé, jamais
# retiré en silence ; avec l'option, il reprend la ligne ExecStart= de l'unité.
printf '[Service]\nExecStart=\nExecStart=/x --allow-launchers\n' >"$WORK/launchers.conf"
r=$(lib "DRY=1; MCP_LAUNCHERS=0; MCP_LAUNCHERS_DROPIN='$WORK/launchers.conf'; step_mcp_launchers" 2>&1 || true)
contains "lanceurs : drop-in existant signalé sans l'option" "$r" "PERMIS par $WORK/launchers.conf"
[ -f "$WORK/launchers.conf" ] && pass "lanceurs : drop-in existant gardé" || fail "lanceurs : drop-in retiré"
r=$(lib "DEPLOY_DIR='$ROOT/deploy'; mcp_launchers_dropin_content")
[ "$r" = "$(printf '[Service]\nExecStart=\nExecStart=%s --allow-launchers' "$(sed -n 's/^ExecStart=//p' "$ROOT/deploy/neo-mcp.service")")" ] &&
    pass "lanceurs : drop-in = ExecStart= de l'unité + --allow-launchers" || fail "lanceurs : contenu $r"

# Drop-ins MCP : écriture atomique (temporaire puis mv), lien refusé ; conflit
# d'ExecStart= entre launchers.conf et un override.conf signalé.
DD=$WORK/dropins
mkdir -p "$DD"
check "write_dropin : écrit le contenu" lib "write_dropin '$DD/a.conf' \"\$(printf '[Service]\\nX=1')\""
[ "$(cat "$DD/a.conf")" = "$(printf '[Service]\nX=1')" ] && pass "write_dropin : contenu exact" || fail "write_dropin : $(cat "$DD/a.conf")"
lacks "write_dropin : aucun temporaire oublié" "$(ls -A "$DD")" '.neo-dropin'
ln -s "$G/target" "$DD/b.conf"
check_not "write_dropin : lien symbolique refusé" lib "write_dropin '$DD/b.conf' x"
[ "$(cat "$G/target")" = cible ] && pass "write_dropin : cible du lien intacte" || fail "write_dropin a écrit à travers le lien"
printf '[Service]\nExecStart=\nExecStart=/x --max-live 1\n' >"$DD/override.conf"
r=$(lib "DRY=1; MCP_LAUNCHERS=1; MCP_DROPIN_DIR='$DD'; MCP_LAUNCHERS_DROPIN='$DD/launchers.conf'; DEPLOY_DIR='$ROOT/deploy'; step_mcp_launchers" 2>&1 || true)
contains "lanceurs : conflit d'ExecStart= avec override.conf signalé" "$r" "redéfinit aussi ExecStart="

# Stabilité du service (systemctl et sleep simulés).
check "service_stable : actif et stable" lib 'systemctl() { case $1 in show) echo 0 ;; is-active) return 0 ;; esac; }; sleep() { :; }; service_stable u 3 0'
check_not "service_stable : inactif au 2e relevé" lib 'n=0; systemctl() { case $1 in show) echo 0 ;; is-active) n=$((n+1)); [ "$n" -lt 2 ] ;; esac; }; sleep() { :; }; service_stable u 3 0'
check_not "service_stable : boucle de plantage (NRestarts change)" lib 'c=$WORK/k; echo 0 >$c; systemctl() { case $1 in show) k=$(($(cat $c)+1)); echo $k >$c; echo $k ;; is-active) return 0 ;; esac; }; sleep() { :; }; service_stable u 3 0'

# fstab.
F=$WORK/fstab
printf '# c\nUUID=1 / ext4 defaults 0 1' >"$F"
res=$(lib "fstab_with_line '$F' '/i.img /m ext4 loop 0 2'")
[ "$res" = "$(printf '# c\nUUID=1 / ext4 defaults 0 1\n/i.img /m ext4 loop 0 2')" ] && pass "fstab : saut de ligne ajouté avant la nouvelle ligne" || fail "fstab sans retour final : $res"
printf '# c\n/i.img /m ext4 loop 0 2\n/other.img /m ext4 loop 0 2\n/i.img /n ext4 loop 0 2\n' >"$F"
res=$(lib "fstab_without_entry '$F' /i.img /m")
[ "$res" = "$(printf '# c\n/other.img /m ext4 loop 0 2\n/i.img /n ext4 loop 0 2')" ] && pass "fstab : seule la ligne (source, point) est retirée" || fail "fstab_without_entry : $res"

# CLI `neo` : binaire réel neo-cli + enveloppeur ; facultative ; jamais d'écrasement d'un autre `neo`.
C=$WORK/cli
mkdir -p "$C/bin-with" "$C/bin-without" "$C/inst-foreign" "$C/inst-ours" "$C/inst-empty" "$C/deploy"
: >"$C/bin-with/neo"
printf '#!/bin/sh\necho autre programme\n' >"$C/inst-foreign/neo"
cp "$ROOT/deploy/neo-cli-wrapper.sh" "$C/inst-ours/neo"
cp "$ROOT/deploy/neo-cli-wrapper.sh" "$C/deploy/neo-cli-wrapper.sh"
cli_plan() { lib "DRY=1 BIN_DIR='$1' INST_BIN='$2' DEPLOY_DIR='$C/deploy' STATE_DIR=/var/lib/neo; step_cli" 2>&1; }
out=$(cli_plan "$C/bin-with" "$C/inst-empty")
contains "CLI : le plan installe le binaire réel neo-cli" "$out" "-> $C/inst-empty/neo-cli (root:root 0755"
contains "CLI : le plan installe l'enveloppeur sous le nom neo" "$out" "neo-cli-wrapper.sh -> $C/inst-empty/neo (root:root 0755)"
out=$(cli_plan "$C/bin-without" "$C/inst-empty")
contains "CLI : une archive sans CLI n'échoue pas (facultative)" "$out" "archive antérieure à la CLI"
lacks "CLI : sans binaire, rien n'est planifié" "$out" "[plan]"
out=$(cli_plan "$C/bin-with" "$C/inst-foreign")
contains "CLI : un autre programme nommé neo n'est pas écrasé" "$out" "n'est pas l'enveloppeur de neo"
lacks "CLI : ... et rien n'est planifié" "$out" "[plan]"
out=$(cli_plan "$C/bin-with" "$C/inst-ours")
contains "CLI : notre enveloppeur (marqueur) est mis à jour" "$out" "[plan]"
# Kit incomplet (install.sh lancé hors de l'archive, ou --bin-dir ailleurs) : jamais d'arrêt de l'installation.
mkdir -p "$C/nowhere/bin" "$C/kit/bin" "$C/kit/deploy"
: >"$C/kit/bin/neo"
: >"$C/nowhere/bin/neo"
cp "$ROOT/deploy/neo-cli-wrapper.sh" "$C/kit/deploy/neo-cli-wrapper.sh"
cli_plan_nokit() { (cd "$C/nowhere" && lib "DRY=1 BIN_DIR='$1' INST_BIN='$2' DEPLOY_DIR='' SELF_DIR='$C/nowhere' STATE_DIR=/var/lib/neo; step_cli; echo rc=\$?") 2>&1; }
out=$(cli_plan_nokit "$C/kit/bin" "$C/inst-empty")
contains "CLI : enveloppeur trouvé à côté du dossier des binaires (--bin-dir)" "$out" "kit/bin/../deploy/neo-cli-wrapper.sh -> $C/inst-empty/neo"
out=$(cli_plan_nokit "$C/nowhere/bin" "$C/inst-empty")
contains "CLI : enveloppeur introuvable, l'installation continue" "$out" "rc=0"
contains "CLI : ... avec un avertissement qui dit où il a été cherché" "$out" "neo-cli-wrapper.sh introuvable"
lacks "CLI : ... et rien n'est planifié" "$out" "[plan]"
out=$(cli_plan_nokit "$C/nowhere/bin" "$C/inst-ours")
contains "CLI : enveloppeur introuvable mais déjà installé : conservé" "$out" "enveloppeur existant $C/inst-ours/neo conservé"
contains "CLI : ... et le binaire réel est mis à jour" "$out" "-> $C/inst-ours/neo-cli (root:root 0755"
mkdir -p "$C/vps/alone" "$C/vps/out/deploy"
out=$(cd "$C/vps/alone" && LIB=$LIB bash -c 'source "$LIB"; SELF_DIR=$1; BIN_DIR=$2; DEPLOY_DIR=""; locate_kit; printf "%s" "$DEPLOY_DIR"' _ "$C/vps/alone" "$C/vps/out" 2>&1)
contains "kit : install.sh copié seul trouve deploy/ à côté de --bin-dir (sortie de build-on-vps.sh)" "$out" "$C/vps/out/deploy"
check "CLI : install.sh suit les liens pour trouver son kit" grep -q 'readlink -f -- "\${BASH_SOURCE\[0\]}"' "$INSTALL"
check "CLI : le marqueur est la 2e ligne de l'enveloppeur" grep -qxF '# neo-cli-wrapper' "$ROOT/deploy/neo-cli-wrapper.sh"
check "CLI : install et update appellent step_cli" bash -c "[ \$(grep -c '^            step_cli\$' '$INSTALL') = 2 ]"
check "CLI : la désinstallation ne retire l'enveloppeur que s'il porte le marqueur" bash -c "grep -B1 -A2 'rm -f -- \"\$INST_BIN/\$CLI_WRAPPER\"' '$INSTALL' | grep -q CLI_WRAPPER_MARK || grep -B3 'rm -f -- \"\$INST_BIN/\$CLI_WRAPPER\"' '$INSTALL' | grep -q CLI_WRAPPER_MARK"
check "CLI : le paquet embarque la CLI et l'enveloppeur (SHA256SUMS compris)" bash -c "grep -q 'BINARIES=.* neo[ \"]' '$ROOT/scripts/package-release.sh' && grep -q 'neo-cli-wrapper.sh' '$ROOT/scripts/package-release.sh' && grep -q 'p neo-cli' '$ROOT/scripts/package-release.sh'"
check "CLI : l'enveloppeur a son propre test" test -x "$ROOT/scripts/test-cli-wrapper.sh"

# Interface web : dossier web/ de l'archive posé en root:root dans /usr/local/share ; facultatif.
W=$WORK/web
mkdir -p "$W/with" "$W/without"
: >"$W/with/index.html"
web_plan() { lib "DRY=1 WEB_SRC='$1' WEB_DST='$W/dst'; step_web" 2>&1; }
out=$(web_plan "$W/with")
contains "web : le plan copie le dossier web/ vers sa destination" "$out" "$W/with -> $W/dst (root:root"
out=$(web_plan "$W/without")
contains "web : une archive sans interface n'échoue pas (facultative)" "$out" "non installée"
lacks "web : ... et rien n'est planifié" "$out" "[plan]"
# --- rtk : posé d'un bloc, remplacé quand il change, facultatif
RT=$WORK/rtk
mkdir -p "$RT/kit/rtk"
printf 'un' >"$RT/kit/rtk/rtk"
: >"$RT/kit/rtk/LICENSE"
cp "$ROOT/deploy/rtk/config.toml" "$RT/kit/rtk/config.toml"
RTK_ENV="SELF_DIR='$RT/kit'; RTK_DST='$RT/dst/rtk'; DRY=0; BINS_CHANGED=0; install() { local a=() x; while [ \$# -gt 0 ]; do x=\$1; shift; case \$x in -o | -g) shift ;; *) a+=(\"\$x\") ;; esac; done; command install \"\${a[@]}\"; }"
check "rtk : première pose, démon à relancer" lib "$RTK_ENV; step_rtk; [ -x '$RT/dst/rtk/rtk' ] && [ -f '$RT/dst/rtk/config.toml' ] && [ \$BINS_CHANGED = 1 ]"
check "rtk : rien à faire la deuxième fois" lib "$RTK_ENV; step_rtk; [ \$BINS_CHANGED = 0 ]"
printf 'deux' >"$RT/kit/rtk/rtk"
check "rtk : nouvelle version posée, sans reste de l'ancienne" lib "$RTK_ENV; step_rtk; [ \"\$(cat '$RT/dst/rtk/rtk')\" = deux ] && [ ! -e '$RT/dst/rtk.prev' ] && [ ! -e '$RT/dst/rtk.new' ]"
rm "$RT/kit/rtk/rtk"
check "rtk : une archive sans rtk ne touche à rien" lib "$RTK_ENV; step_rtk; [ -x '$RT/dst/rtk/rtk' ] && [ \$BINS_CHANGED = 0 ]"
check "rtk : install, update et tools appellent step_rtk" bash -c "[ \$(grep -c '^            step_rtk\$' '$INSTALL') = 3 ]"
check "web : install et update appellent step_web" bash -c "[ \$(grep -c '^            step_web\$' '$INSTALL') = 2 ]"
check "web : l'unité pointe vers le dossier installé" grep -q 'NEO_WEB_DIR=/usr/local/share/neo/web' "$ROOT/deploy/neo.service"
check "web : le paquet embarque l'interface (SHA256SUMS compris)" bash -c "grep -q 'npm run build' '$ROOT/scripts/package-release.sh' && grep -q 'find web -type f' '$ROOT/scripts/package-release.sh'"

# Lint : aucune exécution comme neo hors de NEO_EXEC (setsid -w runuser ...),
# sinon le processus garde le terminal de root (TIOCSTI).
bare=$(grep -nE 'runuser -u|runuser .*(-u|--user) |[^a-z]su (-[a-z]* )?neo|sudo -u neo|setpriv' "$INSTALL" | grep -vE '^[0-9]+:[[:space:]]*#' | grep -v 'NEO_EXEC=(setsid -w runuser -u neo --)' || true)
if [ -z "$bare" ]; then pass "lint : aucun runuser/su/sudo -u neo hors de NEO_EXEC"; else
    fail "lint : exécution comme neo sans setsid : $bare"
fi
grep -Fq 'NEO_EXEC=(setsid -w runuser -u neo --)' "$INSTALL" && pass "lint : NEO_EXEC passe par setsid -w" || fail "lint : NEO_EXEC sans setsid -w"
grep -Fqx 'PERSON_EXEC=(setsid -w runuser)' "$INSTALL" && [ "$(grep -c 'runuser)' "$INSTALL")" = 1 ] && pass "lint : PERSON_EXEC passe par setsid -w" || fail "lint : PERSON_EXEC sans setsid -w"
if grep -nE '(^|[^_A-Z])as_neo[^(]' "$INSTALL" | grep -vE ':[[:space:]]*#' | grep -q .; then pass "lint : as_neo utilisé"; else fail "lint : as_neo absent"; fi

# Les clés de l'environnement ne sont pas héritées par les processus lancés.
r=$(NEO_LLM_KEY=sk-x NEO_TAVILY_KEY=tv-y LIB=$LIB bash -c 'source "$LIB"; env | grep -c "NEO_.*_KEY=" || true; echo "${_VAL_NEO_LLM_KEY}"')
[ "$(printf '%s\n' "$r" | head -n 1)" = 0 ] && [ "$(printf '%s\n' "$r" | tail -n 1)" = sk-x ] && pass "N7 : clés retirées de l'environnement, gardées en variable non exportée" || fail "N7 : $r"

# (Test précédemment instable : les sauvegardes fstab.neo.bak-<seconde> des
# éditions précédentes, créées à des secondes différentes, s'ajoutaient au glob
# comparé par cmp ; elles sont maintenant retirées avant la mesure.)
# fstab_edit : échecs d'écriture non masqués par `|| die` (set -e inactif).
FS=$WORK/fs
mkdir -p "$FS"
reset_fstab() { printf '# c\nUUID=1 / ext4 defaults 0 1' >"$FS/fstab"; rm -f "$FS"/.fstab.* "$FS"/fstab.neo.*; }
ls_junk() { ls -A "$FS" | grep -c '^\.fstab\.' || true; }
reset_fstab
# Point de montage EXISTANT (/tmp) : `findmnt --verify` compte une cible absente comme une erreur de plus,
# et fstab_edit refuse un ajout qui en crée (l'installeur crée le point de montage avant d'éditer fstab).
check "fstab_edit : ajout réussi" lib "FSTAB='$FS/fstab'; fstab_edit add '/i.img /tmp ext4 loop 0 2' || exit 1"
[ "$(cat "$FS/fstab")" = "$(printf '# c\nUUID=1 / ext4 defaults 0 1\n/i.img /tmp ext4 loop 0 2')" ] && pass "fstab_edit : contenu final correct" || fail "fstab_edit : contenu $(cat "$FS/fstab")"
bak=$(ls "$FS"/fstab.neo.bak-* 2>/dev/null | head -n 1 || true)
[ -n "$bak" ] && [ "$(cat "$bak")" = "$(printf '# c\nUUID=1 / ext4 defaults 0 1')" ] && pass "fstab_edit : sauvegarde identique à l'original" || fail "fstab_edit : sauvegarde"
reset_fstab
orig=$(cat "$FS/fstab")
check_not "fstab_edit : cp en échec -> erreur" lib "FSTAB='$FS/fstab'; cp() { return 1; }; fstab_edit add 'x y z' || exit 1"
[ "$(cat "$FS/fstab")" = "$orig" ] && pass "fstab_edit : fstab intact après cp en échec" || fail "fstab_edit : fstab modifié après cp en échec"
check_not "fstab_edit : mktemp en échec -> erreur" lib "FSTAB='$FS/fstab'; mktemp() { return 1; }; fstab_edit add 'x y z' || exit 1"
[ "$(cat "$FS/fstab")" = "$orig" ] && pass "fstab_edit : fstab intact après mktemp en échec" || fail "fstab_edit : fstab modifié après mktemp en échec"
check_not "fstab_edit : écriture en échec -> erreur" lib "FSTAB='$FS/fstab'; fstab_with_line() { echo partiel; return 1; }; fstab_edit add 'x y z' || exit 1"
[ "$(cat "$FS/fstab")" = "$orig" ] && pass "fstab_edit : fstab intact après écriture en échec" || fail "fstab_edit : fstab modifié"
check_not "fstab_edit : candidat tronqué sans erreur détecté" lib "FSTAB='$FS/fstab'; fstab_with_line() { head -n 1 \"\$1\"; }; fstab_edit add 'x y z' || exit 1"
[ "$(cat "$FS/fstab")" = "$orig" ] && [ "$(ls_junk)" = 0 ] && pass "fstab_edit : tronqué refusé, fstab intact, pas de candidat oublié" || fail "fstab_edit : tronqué accepté ou candidat oublié"
printf '# c\n/i.img /m ext4 loop 0 2\n/o.img /m ext4 loop 0 2\n' >"$FS/fstab"
check "fstab_edit remove : réussi" lib "FSTAB='$FS/fstab'; fstab_edit remove /i.img /m || exit 1"
[ "$(cat "$FS/fstab")" = "$(printf '# c\n/o.img /m ext4 loop 0 2')" ] && pass "fstab_edit remove : seule la ligne ciblée retirée" || fail "fstab_edit remove : $(cat "$FS/fstab")"
printf '# c\n/i.img /m ext4 loop 0 2\n/o.img /m ext4 loop 0 2\n' >"$FS/fstab"
check_not "fstab_edit remove : candidat tronqué refusé" lib "FSTAB='$FS/fstab'; fstab_without_entry() { head -n 1 \"\$1\"; }; fstab_edit remove /i.img /m || exit 1"
check "fstab_restore : remet la sauvegarde" lib "FSTAB='$FS/fstab'; systemctl() { :; }; rm -f '$FS/fstab.neo.bak-'*; fstab_edit remove /i.img /m || exit 1; fstab_restore || exit 1; set -- '$FS/fstab.neo.bak-'*; [ \$# -eq 1 ] || exit 1; cmp -s '$FS/fstab' \"\$1\" || exit 1"

# fstab_errors : sortie de findmnt simulée, indépendante de la langue.
fe() { lib "findmnt() { printf '%s\n' \"\$FINDMNT_OUT\"; }; FINDMNT_OUT='$1'; fstab_errors x"; }
r=$(fe '0 parse errors, 2 errors, 1 warning'); [ "$r" = 2 ] && pass "fstab_errors : somme erreurs de syntaxe et erreurs (2)" || fail "fstab_errors 2 ($r)"
r=$(fe '1 parse error, 2 errors, 0 warnings'); [ "$r" = 3 ] && pass "fstab_errors : 1 parse error + 2 errors = 3" || fail "fstab_errors 3 ($r)"
r=$(fe 'Success, no errors or warnings detected'); [ "$r" = 0 ] && pass "fstab_errors : aucun" || fail "fstab_errors 0 ($r)"
check_not "fstab_errors : sortie illisible = échec, pas 0" fe 'Fehler: irgendwas'
# Refus d'un candidat qui ajoute des erreurs.
printf 'a b c\n' >"$FS/fstab"; printf 'a b c\nBAD\n' >"$FS/cand"
check_not "fstab_install_candidate : candidat plus mauvais refusé" lib "FSTAB='$FS/fstab'; findmnt() { if [ \"\$1\" = --help ]; then echo '--verify'; elif grep -q BAD \"\$3\"; then echo '0 parse errors, 1 errors, 0 warnings'; else echo 'Success, no errors or warnings detected'; fi; }; fstab_install_candidate '$FS/cand' || exit 1"
[ "$(cat "$FS/fstab")" = 'a b c' ] && [ ! -e "$FS/cand" ] && pass "fstab_install_candidate : fstab intact, candidat supprimé" || fail "fstab_install_candidate : état après refus"

# config.yaml : programme Python extrait de install.sh.
if command -v python3 >/dev/null 2>&1; then
    PYP=$WORK/patch.py
    awk '/<<.PY.$/ { f = 1; next } /^PY$/ { f = 0 } f' "$INSTALL" >"$PYP"
    pt() { # CONTENU LOGIN : écrit config.yaml, lance, laisse le code dans PTRC
        rm -f "$WORK"/c.yaml "$WORK"/c.bak*
        printf '%s' "$1" >"$WORK/c.yaml"
        PTRC=0
        python3 -I "$PYP" "$WORK/c.yaml" "$2" "$WORK/c.bak" >/dev/null 2>&1 || PTRC=$?
    }
    expect() { # LIBELLÉ CODE [CONTENU ATTENDU]
        if [ "$PTRC" != "$2" ]; then fail "$1 (code $PTRC, attendu $2)"; return; fi
        if [ $# -ge 3 ] && [ "$(cat "$WORK/c.yaml")" != "${3%$'\n'}" ]; then
            fail "$1 : contenu inattendu"
            return
        fi
        pass "$1"
    }
    pt $'auth:\n  allowed_logins: []\ntools:\n  enabled: false\n  socket: /run/x # c\nserver:\n  listen: 127.0.0.1:9119\n' me@example.com
    expect "config : liste vide + tools.enabled" 0 $'auth:\n  allowed_logins: [me@example.com]\ntools:\n  enabled: true\n  socket: /run/x # c\nserver:\n  listen: 127.0.0.1:9119\n'
    [ -f "$WORK/c.bak" ] && pass "config : sauvegarde créée" || fail "config : pas de sauvegarde"
    pt $'auth:\n  allowed_logins:\n  - a@b.c\ntools:\n  enabled: true\n' me@example.com
    expect "config : liste en bloc, ajout" 0 $'auth:\n  allowed_logins:\n  - a@b.c\n  - me@example.com\ntools:\n  enabled: true\n'
    pt $'auth:\n  allowed_logins:\n  - me@example.com\ntools:\n  enabled: true\n' me@example.com
    expect "config : déjà conforme" 10
    [ ! -e "$WORK/c.bak" ] && pass "config : pas de sauvegarde si inchangé" || fail "config : sauvegarde inutile"
    pt $'auth:\n  allowed_logins: ["a,b", c@d]\ntools:\n  enabled: true\n' me@example.com
    expect "config : liste en ligne avec virgule dans un login, existants intacts" 0 $'auth:\n  allowed_logins: ["a,b", c@d, me@example.com]\ntools:\n  enabled: true\n'
    pt $'auth:\n  allowed_logins: ["a,b", c@d]\ntools:\n  enabled: true\n' 'a,b'
    expect "config : login à virgule déjà présent" 10
    pt $'auth:\n  allowed_logins: [a, [b]]\n' me@example.com
    expect "config : liste en ligne non reconnue refusée" 20
    pt $'auth:\n  allowed_logins: []\nauth:\n  allowed_logins: [x]\ntools:\n  enabled: true\n' me@example.com
    expect "config : clé de premier niveau en double refusée" 20
    pt $'auth:\n  allowed_logins: [me@example.com]\ntools:\n  enabled: true\ntools:\n  enabled: false\n' me@example.com
    expect "config : doublon jamais déclaré conforme" 20
    pt $'auth:\n  allowed_logins: []\n  allowed_logins: [x]\n' me@example.com
    expect "config : clé enfant en double refusée" 20
    pt $'auth:\r\n  allowed_logins: []\r\ntools:\r\n  enabled: false\r\n' me@example.com
    expect "config : CRLF refusé, fichier intact" 20 $'auth:\r\n  allowed_logins: []\r\ntools:\r\n  enabled: false\r\n'
    pt $'auth: {}\n' me@example.com
    expect "config : auth en ligne refusé" 20
    pt $'llm:\n  model: x\n' me@example.com
    expect "config : blocs absents ajoutés" 0 $'llm:\n  model: x\nauth:\n  allowed_logins:\n  - me@example.com\ntools:\n  enabled: true\n'
    pt $'auth:\n  allowed_logins: [a]\ntools:\n  enabled: false # n\n' ""
    expect "config : sans login, seul tools.enabled" 0 $'auth:\n  allowed_logins: [a]\ntools:\n  enabled: true # n\n'
    # Liens symboliques plantés : config.yaml et sauvegarde.
    rm -f "$WORK"/c.yaml "$WORK"/c.bak*
    printf 'secret\n' >"$WORK/victim"
    ln -s "$WORK/victim" "$WORK/c.yaml"
    PTRC=0
    python3 -I "$PYP" "$WORK/c.yaml" me@example.com "$WORK/c.bak" >/dev/null 2>&1 || PTRC=$?
    [ "$PTRC" = 20 ] && [ "$(cat "$WORK/victim")" = secret ] && pass "config : config.yaml lien symbolique refusé, cible intacte" || fail "config : lien suivi (code $PTRC)"
    rm -f "$WORK/c.yaml"
    printf 'auth:\n  allowed_logins: []\n' >"$WORK/c.yaml"
    ln -s "$WORK/victim" "$WORK/c.bak"
    PTRC=0
    python3 -I "$PYP" "$WORK/c.yaml" me@example.com "$WORK/c.bak" >/dev/null 2>&1 || PTRC=$?
    [ "$PTRC" = 20 ] && [ "$(cat "$WORK/victim")" = secret ] && [ "$(cat "$WORK/c.yaml")" = "$(printf 'auth:\n  allowed_logins: []')" ] && pass "config : sauvegarde déjà liée (symlink) refusée, rien d'écrit" || fail "config : sauvegarde suivie (code $PTRC)"
else
    echo "saut  tests de config.yaml : python3 absent"
fi

# ------------------------------------------------- Racines de l'hôte des outils
# Aucune racine par défaut : le plan n'écrit ni fichier de racines ni drop-in.
lacks "aucune racine par défaut (pas d'écriture du fichier)" "$OUT" 'écrire /etc/neo/tools-roots'
contains "sans option, saut annoncé" "$OUT" 'aucune racine de l'"'"'hôte pour les outils (défaut)'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes \
    --tools-root projects:ro:/srv/projects --tools-root work:rw:/home/alice/work 2>&1)
contains "fichier de racines planifié" "$R" 'écrire /etc/neo/tools-roots (root, 0644) : projects:ro:/srv/projects work:rw:/home/alice/work'
contains "ro hors /home -> ReadOnlyPaths" "$R" 'ReadOnlyPaths=-/srv/projects'
contains "rw sous /home -> ProtectHome=tmpfs" "$R" 'ProtectHome=tmpfs'
contains "rw sous /home -> BindPaths" "$R" 'BindPaths=/home/alice/work'
contains "fragment config.yaml affiché, jamais écrit" "$R" '- {name: projects, path: "/srv/projects", mode: ro}'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --tools-root ro1:ro:/srv/a --tools-root rw1:rw:/srv/b 2>&1)
lacks "ro explicite, pas de BindPaths hors /home" "$R" 'BindPaths='
for bad in 'x:ro:/' 'x:ro:/etc' 'x:ro:/etc/ssh' 'x:ro:/home' 'x:rwx:/srv/a' 'X:ro:/srv/a' 'workspace:ro:/srv/a' \
    'x:ro:srv/a' 'x:ro:/srv/../etc' 'x:ro:/srv/a/' 'x:ro:/srv//a' 'x:ro:/var/lib/neo' 'x:ro:/proc/1' 'x:ro:/run/x'; do
    check_not "--tools-root $bad refusé" bash "$INSTALL" install --dry-run --tools-root "$bad"
done
check_not "nom en double refusé" bash "$INSTALL" install --dry-run --tools-root a:ro:/srv/a --tools-root a:ro:/srv/b
check_not "chemin en double refusé" bash "$INSTALL" install --dry-run --tools-root a:ro:/srv/a --tools-root b:ro:/srv/a
check_not "imbrication refusée" bash "$INSTALL" install --dry-run --tools-root a:ro:/srv/a --tools-root b:ro:/srv/a/b
check_not "--clear-tools-roots et --tools-root s'excluent" bash "$INSTALL" install --dry-run --clear-tools-roots --tools-root a:ro:/srv/a
contains "l'unité des outils nomme le fichier de racines" "$(cat "$ROOT/deploy/neo-tools.service")" '--roots-file /etc/neo/tools-roots'
lacks "aucune racine par défaut dans l'unité" "$(grep -v '^#' "$ROOT/deploy/neo-tools.service")" '--root '
lacks "aucune racine par défaut dans l'unité du serveur" "$(cat "$ROOT/deploy/neo.service")" 'tools-roots'
lacks "l'exemple de drop-in n'active rien (tout en commentaire ou ReadOnlyPaths d'exemple)" "$(grep -E '^(BindPaths|BindReadOnlyPaths|ProtectHome|InaccessiblePaths)=' "$ROOT/deploy/neo-tools.service.d/roots.conf.example" || true)" 'Paths='

# ------------------------------------------------- Réseau des outils et paquets
# Rien par défaut : le plan n'écrit ni plafond réseau ni drop-in ; le comportement reste `open`.
lacks "aucun plafond réseau par défaut (pas d'écriture)" "$OUT" 'écrire /etc/neo/tools-network'
contains "sans option, open annoncé (comportement historique)" "$OUT" 'réseau des outils : open (défaut, comportement historique)'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes \
    --tools-network allowlist --tools-network-allow @registries --tools-network-allow github.com --tools-network-allow plain.example.com:80 2>&1)
contains "plafond planifié" "$R" 'écrire /etc/neo/tools-network (root, 0644) : mode allowlist @registries github.com plain.example.com:80'
contains "drop-in RestrictNamespaces planifié" "$R" 'RestrictNamespaces=user net'
contains "fragment config.yaml affiché, jamais écrit" "$R" 'mode: allowlist'
contains "fragment config.yaml : entrée" "$R" '- "github.com"'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --tools-network deny 2>&1)
contains "deny planifié" "$R" 'mode deny'
contains "deny : drop-in des espaces de noms" "$R" 'RestrictNamespaces=user net'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --tools-network open 2>&1)
lacks "open n'écrit pas le drop-in du plafond" "$R" 'network.conf : RestrictNamespaces'

# Le mode Code marche dès l'installation : isolation.conf, à part du plafond, posé une fois puis gardé.
contains "isolement : posé par défaut" "$OUT" 'isolation.conf : isolement des commandes de neo, allow'
contains "isolement : son coût est dit" "$OUT" 'surface noyau'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" update --dry-run --yes 2>&1)
contains "isolement : posé aussi par update" "$R" 'isolation.conf : isolement des commandes de neo, allow'
R=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --tools-namespaces deny 2>&1)
contains "isolement : refusable" "$R" 'isolation.conf : isolement des commandes de neo, deny'
check_not "isolement : valeur inconnue refusée" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-namespaces yes
check_not "isolement : deny ne va pas avec un plafond qui en a besoin" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-namespaces deny --tools-network deny
NSD=$(mktemp -d)
ns_step() { # CHOIX : joue l'étape pour de vrai dans un dossier jetable, sans root
    LIB=$INSTALL D=$NSD CHOICE=$1 NEO_INSTALL_LIB=1 bash -c 'set -- ; . <(sed "\$d" "$LIB"); MAGICDNS_DROPIN_DIR=$D; NAMESPACES_DROPIN=$D/isolation.conf; PROC_SYS=$D/sys; DRY=0; TOOLS_NAMESPACES=$CHOICE; run() { :; }; refuse_unsafe_file() { :; }; UNITS_CHANGED=0; step_tools_namespaces; echo "CHANGE=$UNITS_CHANGED"' 2>&1
}
contains "isolement : premier passage, écrit" "$(ns_step "")" 'CHANGE=1'
contains "isolement : la directive est là" "$(cat "$NSD/isolation.conf")" 'RestrictNamespaces=user net'
contains "isolement : second passage, rien à faire" "$(ns_step "")" 'CHANGE=0'
contains "isolement : refusé après coup" "$(ns_step deny)" 'CHANGE=1'
lacks "isolement : deny n'ouvre rien" "$(grep -v '^#' "$NSD/isolation.conf")" 'RestrictNamespaces'
contains "isolement : une mise à jour garde le refus" "$(ns_step "")" 'CHANGE=0'
lacks "isolement : le refus est toujours en place" "$(grep -v '^#' "$NSD/isolation.conf")" 'RestrictNamespaces'
mkdir -p "$NSD/sys/user" && echo 0 >"$NSD/sys/user/max_user_namespaces"
contains "isolement : un noyau qui l'interdit est signalé" "$(ns_step allow)" 'le noyau interdit les espaces de noms'
rm -rf "$NSD"
for bad in 127.0.0.1 10.0.0.1:443 169.254.169.254 2130706433 0x7f.1 localhost metadata.google.internal svc.internal \
    box.local '*.pypi.org' 'pypi.org/simple' 'user@pypi.org' 'pypi.org:0' 'pypi.org:99999' 'pypi.org:x' @unknown '[::1]' 'a..b.com' \
    -bad.example.com 'ex ample.com'; do
    check_not "--tools-network-allow $bad refusé" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-network allowlist --tools-network-allow "$bad"
done
check_not "mode inconnu refusé" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-network permit
check_not "allowlist sans entrée refusée" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-network allowlist
check_not "entrées sans allowlist refusées" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-network deny --tools-network-allow pypi.org
check_not "--clear-tools-network et --tools-network s'excluent" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --clear-tools-network --tools-network deny
check "entrées valides acceptées" env NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --tools-network allowlist --tools-network-allow pypi.org --tools-network-allow @npm --tools-network-allow Registry.Example.com:8443
contains "l'unité des outils nomme le fichier du plafond" "$(cat "$ROOT/deploy/neo-tools.service")" '--network-file /etc/neo/tools-network'
contains "l'unité garde RestrictNamespaces=yes par défaut" "$(grep -v '^#' "$ROOT/deploy/neo-tools.service")" 'RestrictNamespaces=yes'
lacks "aucun plafond ouvert dans l'unité (pas de --network-mode)" "$(grep -v '^#' "$ROOT/deploy/neo-tools.service")" '--network-mode'
lacks "le drop-in d'exemple n'active rien en commentaire seul" "$(grep -E '^PrivateNetwork=' "$ROOT/deploy/neo-tools.service" || true)" 'PrivateNetwork'
contains "l'exemple de drop-in autorise user et net seulement" "$(grep -E '^RestrictNamespaces=' "$ROOT/deploy/neo-tools.service.d/network.conf.example")" 'RestrictNamespaces=user net'
contains "navigateur : l'exemple de drop-in autorise user, net et pid seulement" "$(grep -E '^RestrictNamespaces=' "$ROOT/deploy/neo-tools.service.d/browser.conf.example")" 'RestrictNamespaces=user net pid'
contains "navigateur : ses bornes sont celles que verify-isolation attend" "$(grep -E '^(MemoryMax|TasksMax)=' "$ROOT/deploy/neo-tools.service.d/browser.conf.example" | tr '\n' ' ')" 'MemoryMax=1800M TasksMax=1200'
contains "bureau : l'exemple de drop-in autorise user, net et pid seulement" "$(grep -E '^RestrictNamespaces=' "$ROOT/deploy/neo-tools.service.d/desktop.conf.example")" 'RestrictNamespaces=user net pid'
contains "bureau : ses bornes sont celles que verify-isolation attend" "$(grep -E '^(MemoryMax|TasksMax)=' "$ROOT/deploy/neo-tools.service.d/desktop.conf.example" | tr '\n' ' ')" 'MemoryMax=4400M TasksMax=1600'
contains "l'exemple hors ligne ne garde que AF_UNIX" "$(grep -E '^RestrictAddressFamilies=' "$ROOT/deploy/neo-tools.service.d/network-offline.conf.example" | tail -1)" 'RestrictAddressFamilies=AF_UNIX'
contains "l'unité garde 127.0.0.53 (proxy de l'allowlist)" "$(grep -E '^IPAddressAllow=' "$ROOT/deploy/neo-tools.service")" '127.0.0.53/32'
lacks "l'unité ne rend aucun hôte joignable en plus" "$(grep -E '^IPAddressAllow=' "$ROOT/deploy/neo-tools.service")" 'any'
check "exemple de plafond valide (directives connues)" bash -c "grep -Ev '^(#|$)' '$ROOT/deploy/tools-network.example' | grep -Eqx '(mode (deny|allowlist|open)|allow [^ ]+)' "

# ------------------------------------------- un démon d'outils par profil
PP=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --provision-profile coder --provision-profile ops 2>&1)
contains "unités modèles installées toujours" "$OUT" 'neo-tools@.service'
contains "commande de provisionnement installée toujours" "$OUT" 'neo-provision-profile'
SD=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --single-tools-daemon 2>&1)
contains "sans option, un compte par agent" "$OUT" 'donner à chaque agent son compte et ses dossiers'
contains "sans option, le dossier des profils est prévu" "$OUT" '/var/lib/neo-tools/profiles'
contains "--single-tools-daemon : un seul démon" "$SD" 'un seul démon d'"'"'outils pour tous les agents'
lacks "--single-tools-daemon : aucune reprise de dossiers" "$SD" 'donner à chaque agent son compte'
check_not "--single-tools-daemon exclut --auto-provision" bash "$INSTALL" install --dry-run --single-tools-daemon --auto-provision
contains "--provision-profile planifie le dossier des profils" "$PP" '/var/lib/neo-tools/profiles'
contains "--provision-profile planifie coder" "$PP" 'neo-provision-profile coder'
contains "--provision-profile planifie ops" "$PP" 'neo-provision-profile ops'
check_not "le profil default est refusé" bash "$INSTALL" install --dry-run --provision-profile default
check_not "un nom trop long est refusé" bash "$INSTALL" install --dry-run --provision-profile aaaaaaaaaaaaaaaaaaaaa
check_not "un nom avec chemin est refusé" bash "$INSTALL" install --dry-run --provision-profile ../x
check "la désinstallation retire les modèles, la commande et les drop-ins" bash -c "grep -q 'for u in \$UNITS \$TEMPLATE_UNITS' '$INSTALL' && grep -q 'PROVISION_MARK' '$INSTALL' && grep -q 'TEMPLATE_DROPIN_DIR' '$INSTALL'"
check "les unités modèles existent" test -f "$ROOT/deploy/neo-tools@.service" -a -f "$ROOT/deploy/neo-tools@.socket"
check "le provisionneur porte la marque de désinstallation" grep -qxF '# neo-provision-profile' "$ROOT/deploy/neo-provision-profile.sh"
check "le modèle n'ajoute aucune capacité" bash -c "! grep -E '^(AmbientCapabilities|CapabilityBoundingSet)=.+' '$ROOT/deploy/neo-tools@.service'"
check "le modèle tourne sous un utilisateur de profil" grep -q '^User=neo-p-%i' "$ROOT/deploy/neo-tools@.service"
check "le modèle ne sert qu'un profil" grep -q -- '--profile %i' "$ROOT/deploy/neo-tools@.service"
check "package-release embarque le provisionneur" grep -q 'neo-provision-profile.sh' "$ROOT/scripts/package-release.sh"

# ------------------------------------------- dossiers des agents sous /home
AH=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --agent-homes ada 2>&1)
contains "dossiers : --agent-homes planifie la vue" "$AH" 'neo-agent-homes enable ada'
lacks "dossiers : sans option, rien sous /home" "$OUT" 'neo-agent-homes enable'
check_not "dossiers : un compte de neo est refusé" bash "$INSTALL" install --dry-run --agent-homes neo-tools
check_not "dossiers : root est refusé" bash "$INSTALL" install --dry-run --agent-homes root
check "dossiers : package-release embarque la commande" grep -q 'deploy/neo-agent-homes.sh' "$ROOT/scripts/package-release.sh"

# La commande elle-même, sur une racine de test (systemctl et bindfs simulés).
AHR=$WORK/homes
mkdir -p "$AHR/bin" "$AHR/root/etc/systemd/system" "$AHR/root/home" "$AHR/root/var/lib/neo-tools/workspaces" "$AHR/root/var/lib/neo-tools/profiles/coder"
cp "$ROOT/deploy/neo-tools.service" "$ROOT/deploy/neo-tools@.service" "$AHR/root/etc/systemd/system/"
printf '#!/bin/sh\nexit 0\n' >"$AHR/bin/systemctl"
cp "$AHR/bin/systemctl" "$AHR/bin/bindfs"
chmod +x "$AHR/bin/systemctl" "$AHR/bin/bindfs"
homes() { PATH=$AHR/bin:$PATH NEO_HOMES_ROOT=$AHR/root bash "$ROOT/deploy/neo-agent-homes.sh" "$@"; }
if command -v systemd-escape >/dev/null 2>&1; then
    check "dossiers : activation" homes enable nobody
    contains "dossiers : le démon travaille sous /home/neo" "$(cat "$AHR/root/etc/systemd/system/neo-tools.service.d/agent-homes.conf")" '--workspaces /home/neo '
    contains "dossiers : le reste de /home reste caché" "$(cat "$AHR/root/etc/systemd/system/neo-tools.service.d/agent-homes.conf")" 'ProtectHome=tmpfs'
    contains "dossiers : un démon de profil a le sien" "$(cat "$AHR/root/etc/systemd/system/neo-tools@.service.d/agent-homes.conf")" '--workspaces /home/neo-p-%i '
    contains "dossiers : vue en lecture seule" "$(cat "$AHR/root/etc/systemd/system/home-neo.mount")" 'Options=ro,'
    check "dossiers : retrait" homes disable
    check_not "dossiers : retrait complet" test -e "$AHR/root/etc/neo/agent-homes"
    mkdir -p "$AHR/root/home/neo" && : >"$AHR/root/home/neo/fichier"
    check_not "dossiers : un /home/neo occupé est refusé" homes enable nobody
fi

# ------------------------------------------- reprise d'une installation à démon unique
ACC=$ROOT/deploy/neo-agent-accounts.sh
AC=$WORK/accounts
acc_reset() {
    rm -rf "$AC"
    mkdir -p "$AC/var/lib/neo" "$AC/var/lib/neo-tools/profiles" "$AC/var/lib/neo-tools/workspaces/"{p_default,p_coder,s_equipe,s_maison}
    echo secret >"$AC/var/lib/neo-tools/workspaces/p_default/cle"
    ln "$AC/var/lib/neo-tools/workspaces/p_default/cle" "$AC/var/lib/neo-tools/workspaces/p_coder/lien"
    printf 'tools:\n  enabled: true\nautre: 1\n' >"$AC/var/lib/neo/config.yaml"
    printf '#!/bin/sh\nmkdir -p "%s/var/lib/neo-tools/profiles/$1"\n' "$AC" >"$AC/provision"
    chmod +x "$AC/provision"
}
acc_run() { printf '%b' "$1" | NEO_ACCOUNTS_ROOT=$AC NEO_AS='' PROVISION=$AC/provision CHOWN=true bash "$ACC" apply >"$AC/out" 2>&1; }
LIST='agent coder\nfolder coder p_coder\nfolder coder s_equipe\n'
check "comptes : reprise réussie" bash -c "$(declare -f acc_run); AC='$AC' ACC='$ACC'; $(declare -f acc_reset); acc_reset; acc_run '$LIST'"
check "comptes : le dossier d'un agent passe à son démon" test -d "$AC/var/lib/neo-tools/profiles/coder/p_coder"
check "comptes : son espace partagé le suit" test -d "$AC/var/lib/neo-tools/profiles/coder/s_equipe"
check "comptes : neo et ses espaces ne bougent pas" test -d "$AC/var/lib/neo-tools/workspaces/s_maison" -a -f "$AC/var/lib/neo-tools/workspaces/p_default/cle"
check "comptes : un lien dur devient une copie" test ! "$AC/var/lib/neo-tools/profiles/coder/p_coder/lien" -ef "$AC/var/lib/neo-tools/workspaces/p_default/cle"
check "comptes : config.yaml nomme les sockets" grep -q '^  profile_socket: /run/neo-tools/{profile}.sock' "$AC/var/lib/neo/config.yaml"
check "comptes : et le service qui crée les comptes" grep -q '^  provisioner_socket: ' "$AC/var/lib/neo/config.yaml"
check "comptes : une seconde fois ne change rien" acc_run "$LIST"
contains "comptes : et le dit" "$(cat "$AC/out")" 'already has its own'
# Le config.yaml d'une installation neuve porte déjà les deux clés, vides : ce n'est pas « déjà fait ».
acc_reset
cp "$ROOT/docs/examples/config.example.yaml" "$AC/var/lib/neo/config.yaml"
check "comptes : clés vides d'un config.yaml neuf, reprise faite" acc_run "$LIST"
check "comptes : clés vides, le dossier passe à l'agent" test -d "$AC/var/lib/neo-tools/profiles/coder/p_coder"
check "comptes : clés vides, chacune remplacée et non doublée" test "$(grep -cE '^  (profile_socket: /run/neo-tools/\{profile\}.sock|provisioner_socket: /run/neo-provisioner/provision.sock)$' "$AC/var/lib/neo/config.yaml")/$(grep -cE '^ +(profile|provisioner)_socket:' "$AC/var/lib/neo/config.yaml")" = 2/2
acc_reset
rc=0; acc_run 'agent un-nom-beaucoup-trop-long-ici\n' || rc=$?
check "comptes : un nom impossible garde le démon unique (code 3)" test "$rc" = 3
check_not "comptes : sans toucher config.yaml" grep -q profile_socket "$AC/var/lib/neo/config.yaml"
acc_reset
printf '#!/bin/sh\nexit 1\n' >"$AC/provision"
check_not "comptes : un compte refusé arrête la reprise" acc_run "$LIST"
check "comptes : sans rien déplacer" test -d "$AC/var/lib/neo-tools/workspaces/p_coder"
check "comptes : package-release embarque la reprise" grep -q 'neo-agent-accounts.sh' "$ROOT/scripts/package-release.sh"

# ------------------------------------------- dossier de partage
SH=$ROOT/deploy/neo-share-setup.sh
SR=$WORK/share
rm -rf "$SR"
mkdir -p "$SR/etc/systemd/system" "$SR/var/lib/neo" "$SR/home/alice"
printf 'tools:\n  enabled: true\n' >"$SR/var/lib/neo/config.yaml"
printf '#!/bin/sh\ncase "$1 $2" in "passwd alice") echo "alice:x:1000:1000::%s/home/alice:/bin/sh";; "passwd ") echo "neo-p-coder:x:998:998::/x:/bin/false";; "group neo-share") exit 0;; *) exit 2;; esac\n' "$SR" >"$SR/getent"
chmod +x "$SR/getent"
share_run() {
    NEO_SHARE_ROOT=$SR NEO_AS='' AS_USER='' GETENT=$SR/getent GROUPADD=true USERMOD=true SYSTEMCTL=true \
        bash "$SH" "$@" >"$SR/out" 2>&1
}
GRP=$(id -gn)
sed "s/^GROUP=neo-share\$/GROUP=$GRP/" "$SH" >"$SR/setup.sh"
SH=$SR/setup.sh
check "partage : mise en place" share_run enable alice
check "partage : le dossier est à la personne, fermé aux autres" test "$(stat -c %a "$SR/home/alice/neo-share" 2>/dev/null)" = 750
check "partage : les démons le voient sous /srv/neo-share" grep -q "^BindPaths=-$SR/home/alice/neo-share:/srv/neo-share" "$SR/etc/systemd/system/neo-tools@.service.d/share-folder.conf"
check "partage : la racine share est déclarée au démon" grep -qxF 'share:rw:/srv/neo-share' "$SR/etc/neo/tools-roots"
check "partage : le service tourne sous la personne" grep -qx 'User=alice' "$SR/etc/systemd/system/neo-share@.service"
check "partage : et ne voit que ce dossier" grep -qx 'ProtectHome=tmpfs' "$SR/etc/systemd/system/neo-share@.service"
check "partage : la socket n'est ouverte qu'à neo" grep -qx 'SocketUser=neo' "$SR/etc/systemd/system/neo-share.socket"
check "partage : config.yaml nomme la socket" grep -qx '  share_socket: /run/neo-share/share.sock' "$SR/var/lib/neo/config.yaml"
check "partage : une seconde fois ne change rien" share_run enable alice
check "partage : une seule ligne dans config.yaml" test "$(grep -c share_socket "$SR/var/lib/neo/config.yaml")" = 1
check_not "partage : jamais le compte root" share_run enable root
check "partage : retrait" share_run disable
check_not "partage : la racine est retirée" grep -q '^share:' "$SR/etc/neo/tools-roots"
check_not "partage : config.yaml aussi" grep -q share_socket "$SR/var/lib/neo/config.yaml"
check "partage : le dossier reste" test -d "$SR/home/alice/neo-share"
SF=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --share-folder alice 2>&1)
contains "partage : --share-folder est annoncé au plan" "$SF" 'neo-share-setup enable alice'
lacks "partage : sans option, rien n'est partagé" "$OUT" 'neo-share-setup enable'
check_not "partage : --share-folder exclut --single-tools-daemon" bash "$INSTALL" install --dry-run --share-folder alice --single-tools-daemon
check "partage : package-release embarque le service" bash -c "grep -q 'BINARIES=.* neo-share[ \"]' '$ROOT/scripts/package-release.sh' && grep -q 'neo-share-setup.sh' '$ROOT/scripts/package-release.sh'"

# ------------------------------------------- provisionnement automatique (service root)
AP=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --auto-provision 2>&1)
contains "auto : le service est activé au plan" "$AP" 'systemctl enable --now neo-provisioner.socket'
contains "auto : implique le dossier des profils" "$AP" '/var/lib/neo-tools/profiles'
contains "sans option : le service est activé" "$OUT" 'enable --now neo-provisioner.socket'
lacks "démon unique : le service n'est pas activé" "$SD" 'enable --now neo-provisioner.socket'
contains "toujours : unités du service installées" "$OUT" 'neo-provisioner'
check "auto : l'unité du service nomme le seul pair accepté" grep -q -- '--allow-user neo' "$ROOT/deploy/neo-provisioner@.service"
check "auto : le service ne garde que les capacités de useradd" bash -c "grep -E '^CapabilityBoundingSet=' '$ROOT/deploy/neo-provisioner@.service' | grep -vq -E 'SYS_ADMIN|NET_ADMIN|SYS_PTRACE|SYS_MODULE|DAC_READ_SEARCH'"
check "auto : le service est durci (NoNewPrivileges, ProtectSystem=strict, AF_UNIX seul)" bash -c "grep -q '^NoNewPrivileges=yes' '$ROOT/deploy/neo-provisioner@.service' && grep -q '^ProtectSystem=strict' '$ROOT/deploy/neo-provisioner@.service' && grep -q '^RestrictAddressFamilies=AF_UNIX$' '$ROOT/deploy/neo-provisioner@.service'"
check "auto : la socket n'est ouverte qu'à neo (0600)" bash -c "grep -q '^SocketUser=neo' '$ROOT/deploy/neo-provisioner.socket' && grep -q '^SocketMode=0600' '$ROOT/deploy/neo-provisioner.socket' && grep -q '^Accept=yes' '$ROOT/deploy/neo-provisioner.socket'"
check "auto : la désinstallation retire le service" bash -c "grep -q 'PROVISIONER_UNITS' '$INSTALL' && grep -q 'disable --now \"\$PROVISIONER_SOCKET_UNIT\"' '$INSTALL'"

# ------------------------------------------- mise à jour depuis l'interface web (service root)
UU=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --ui-update 2>&1)
UN=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" update --dry-run --yes --no-ui-update 2>&1)
contains "ui : --ui-update active la socket" "$UU" 'systemctl enable --now neo-update.socket'
contains "ui : --no-ui-update la désactive" "$UN" 'systemctl disable --now neo-update.socket'
lacks "ui : sans option, rien n'est activé" "$OUT" 'enable --now neo-update.socket'
lacks "ui : sans option, rien n'est désactivé" "$OUT" 'disable --now neo-update.socket'
contains "ui : unités toujours installées" "$OUT" 'neo-update@.service'
USVC=$(cat "$ROOT/deploy/neo-update@.service")
USOCK=$(cat "$ROOT/deploy/neo-update.socket")
contains "ui : rien de ce que le serveur envoie n'est lu" "$USVC" 'StandardInput=null'
lacks "ui : l'installateur n'écrit pas dans la socket" "$(grep '^Standard' "$ROOT/deploy/neo-update@.service")" 'socket'
contains "ui : la socket n'est ouverte qu'à neo" "$USOCK" 'SocketUser=neo'
contains "ui : la socket est en 0600" "$USOCK" 'SocketMode=0600'
lacks "ui : aucun espace de montage à part" "$(grep -E '^(Private|Protect|ReadWrite|Restrict)' "$ROOT/deploy/neo-update@.service")" '='
check "ui : package-release embarque la commande" bash -c "[ \"\$(grep -c 'deploy/neo-update.sh' '$ROOT/scripts/package-release.sh')\" = 2 ]"
# La commande elle-même : ce que le serveur lit.
UD=$(mktemp -d)
printf '#!/bin/sh\nprintf "%%s|" "$@" >"%s/args"; head -n1 "%s/result" >"%s/during"\necho "[ok]  a"; echo "[ÉCHEC]     plus de place" >&2; echo "journal"; exit 3\n' "$UD" "$UD" "$UD" >"$UD/neo"
chmod +x "$UD/neo"
UC=0; NEO_UPDATE_STATE=$UD NEO_UPDATE_COMMAND=$UD/neo "$ROOT/deploy/neo-update.sh" >/dev/null 2>&1 || UC=$?
contains "ui : la commande lancée est « neo update -- --yes »" "$(cat "$UD/args")" 'update|--|--yes|'
contains "ui : l'état dit que ça tourne" "$(cat "$UD/during")" 'running'
check "ui : un échec garde son code et sa cause" test "$UC $(tr '\n' ' ' <"$UD/result")" = "3 3 plus de place "
printf '#!/bin/sh\nexit 0\n' >"$UD/neo"
NEO_UPDATE_STATE=$UD NEO_UPDATE_COMMAND=$UD/neo "$ROOT/deploy/neo-update.sh" >/dev/null 2>&1
check "ui : une réussite rend 0" test "$(head -n1 "$UD/result")" = 0
check "ui : aucun journal ne reste" test -z "$(find "$UD" -name '.*' -type f)"
rm -rf "$UD"

# ------------------- point de montage des outils : 0700, ou 0711 avec des démons par profil
# Un utilisateur de profil doit TRAVERSER le point de montage pour atteindre son dossier : avec 0700 son
# unité échoue au démarrage (WorkingDirectory : Permission denied) et redémarre en boucle.
contains "montage : démon unique, le plan reste à 0700" "$SD" 'chmod 0700 sur le point de montage'
lacks "montage : démon unique, jamais 0711" "$SD" 'chmod 0711 sur le point de montage'
contains "montage : sans option, le plan passe à 0711" "$OUT" 'chmod 0711 sur le point de montage'
contains "montage : avec --provision-profile, le plan passe à 0711" "$PP" 'chmod 0711 sur le point de montage'
contains "montage : avec --auto-provision, le plan passe à 0711" "$AP" 'chmod 0711 sur le point de montage'
PPT=$(NEO_INSTALL_SKIP_PREFLIGHT=1 bash "$INSTALL" install --dry-run --yes --per-profile-tools 2>&1)
contains "montage : avec --per-profile-tools, le plan passe à 0711" "$PPT" 'chmod 0711 sur le point de montage'

MNT=$WORK/mnt
mkdir -p "$MNT/profiles-none" "$MNT/profiles-empty" "$MNT/profiles-one/veille"
check "mode attendu : 0700 sans option ni profil provisionné" lib "PER_PROFILE=0; PROFILES_DIR='$MNT/profiles-none'; [ \"\$(tools_mnt_mode)\" = 700 ]"
check "mode attendu : 0700 avec un dossier de profils vide" lib "PER_PROFILE=0; PROFILES_DIR='$MNT/profiles-empty'; [ \"\$(tools_mnt_mode)\" = 700 ]"
check "mode attendu : 0711 avec une option de démons par profil" lib "PER_PROFILE=1; PROFILES_DIR='$MNT/profiles-none'; [ \"\$(tools_mnt_mode)\" = 711 ]"
check "mode attendu : 0711 dès qu'un profil est provisionné (update sans option)" lib "PER_PROFILE=0; PROFILES_DIR='$MNT/profiles-one'; [ \"\$(tools_mnt_mode)\" = 711 ]"

# fix_tools_mnt_perms avec des commandes simulées (pas de root) : ce qu'elle demande à chmod.
fix_with() { # PER_PROFILE PROFILES_DIR MODE_ACTUEL : écrit l'argument de chmod dans chmod.out (absent si aucun appel)
    rm -f "$WORK/chmod.out"
    lib "PER_PROFILE=$1; PROFILES_DIR='$2'; DRY=0; TOOLS_MNT='$WORK'; refuse_unsafe_dir() { :; }; stat() { echo 'neo-tools $3'; }; chown() { :; }; chmod() { printf '%s' \"\$1\" >'$WORK/chmod.out'; }; skip() { :; }; ok() { :; }; fix_tools_mnt_perms"
}
fix_with 1 "$MNT/profiles-none" 700 && [ "$(cat "$WORK/chmod.out" 2>/dev/null)" = 0711 ] && pass "correction : 0700 -> 0711 avec --per-profile-tools" || fail "correction : 0700 -> 0711 avec --per-profile-tools"
fix_with 0 "$MNT/profiles-one" 700 && [ "$(cat "$WORK/chmod.out" 2>/dev/null)" = 0711 ] && pass "correction : 0700 -> 0711 quand un profil est provisionné" || fail "correction : 0700 -> 0711 quand un profil est provisionné"
fix_with 0 "$MNT/profiles-one" 711 && [ ! -e "$WORK/chmod.out" ] && pass "correction : un update sans option ne referme pas 0711 d'un profil provisionné" || fail "correction : un update sans option referme 0711"
fix_with 0 "$MNT/profiles-none" 700 && [ ! -e "$WORK/chmod.out" ] && pass "correction : 0700 sans profil est conservé" || fail "correction : 0700 sans profil modifié"
fix_with 0 "$MNT/profiles-none" 711 && [ "$(cat "$WORK/chmod.out" 2>/dev/null)" = 0700 ] && pass "correction : 0711 sans plus aucun profil revient à 0700" || fail "correction : 0711 sans profil non refermé"

# `check` juste après une installation neuve : un compte par agent, aucun agent créé, sans option.
: >"$MNT/state-mode.conf"
FRESH="PER_PROFILE=0; PROFILES_DIR='$MNT/profiles-none'; STATE_MODE_DROPIN='$MNT/state-mode.conf'"
check "check : 0711 accepté quand l'installation l'a demandé, sans aucun agent" lib "$FRESH; tools_mnt_mode_ok 'neo-tools 711'"
check "check : 0700 reste accepté (dernier agent retiré)" lib "$FRESH; tools_mnt_mode_ok 'neo-tools 700'"
check_not "check : 0711 refusé sans ce réglage" lib "$FRESH; STATE_MODE_DROPIN='$MNT/absent'; tools_mnt_mode_ok 'neo-tools 711'"
check_not "check : un autre propriétaire est refusé" lib "$FRESH; tools_mnt_mode_ok 'root 711'"
check_not "check : un mode plus ouvert est refusé" lib "$FRESH; tools_mnt_mode_ok 'neo-tools 755'"
contains "montage : le plan pose StateDirectoryMode=0711 avec des profils" "$PP" 'state-mode.conf'
lacks "montage : démon unique, pas de drop-in StateDirectoryMode" "$SD" 'state-mode.conf'
check "montage : l'unité d'origine reste en StateDirectoryMode=0700" grep -qx 'StateDirectoryMode=0700' "$ROOT/deploy/neo-tools.service"
check "montage : la désinstallation retire le drop-in StateDirectoryMode" bash -c "grep -q 'rm -f -- \"\$STATE_MODE_DROPIN\"' '$INSTALL'"
# Un poste déjà installé : le démon d'une personne ne passe pas à une autre, et le serveur le reprend.
P=$WORK/person; mkdir -p "$P"; printf '[Socket]\nSocketUser=alice\nSocketGroup=alice\n' >"$P/person.conf"
PV="DRY=1; UNIT_DIR='$P'; PERSON_DROPIN='$P/person.conf'"
check "poste : reconnu" lib "$PV; workstation"
check "poste : le compte en place est gardé" lib "$PV; SUDO_USER=bob; check_person; [ \"\$FOR_USER\" = alice ]"
check_not "poste : un autre compte est refusé" lib "$PV; FOR_USER=bob; check_person"
check "poste : update ne met à jour que le démon" lib "$PV; parse_args update; [ \"\$CMD\" = tools ]"
touch "$P/neo.service"
check_not "poste : service complet présent, refusé" lib "$PV; check_person"
check_not "poste : service complet présent, ce n'est plus un poste" lib "$PV; workstation"
PROV=$ROOT/deploy/neo-provision-profile.sh
check "provisionneur : ouvre le point de montage avant de créer le dossier du profil" bash -c "awk '/^open_base\$/{o=NR} /install -d -m 0700 -o .*PROFILES/{d=NR} END{exit !(o && d && o<d)}' '$PROV'"
check "provisionneur : n'assouplit que le 0700 strict, jamais un autre mode" grep -q '\[\[ "\$(stat -c %a "\$BASE")" == 700 \]\]' "$PROV"
check "provisionneur : --remove referme le point de montage quand plus aucun profil" bash -c "grep -qE '^[[:space:]]+close_base_if_unused\$' '$PROV' && grep -q 'neo-tools 711' '$PROV'"

if [ "$fails" -gt 0 ]; then
    printf '\n%d vérification(s) en échec.\n' "$fails"
    exit 1
fi
printf '\nTout est bon. Non couvert ici : systemd, montage loop, runuser, sudo, tailscale (VPS Linux, root).\n'
