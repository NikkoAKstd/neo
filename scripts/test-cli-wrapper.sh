#!/usr/bin/env bash
# Test de deploy/neo-cli-wrapper.sh SANS root ni utilisateur `neo` : les chemins figés de l'enveloppeur sont
# remplacés (dans une COPIE) par des faux, et `id`, `runuser`, `sudo` par des scripts qui journalisent leurs arguments.
# L'enveloppeur installé ne lit aucune variable pour choisir quoi exécuter : le test passe donc par la copie.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
WRAP_SRC=$ROOT/deploy/neo-cli-wrapper.sh
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
PASS=0 FAIL=0
pass() { PASS=$((PASS + 1)); printf 'ok   %s\n' "$*"; }
fail() { FAIL=$((FAIL + 1)); printf 'FAIL %s\n' "$*"; }

mkdir -p "$T/bin" "$T/data"
# Faux binaire réel : affiche ses arguments et l'environnement qu'il reçoit.
cat >"$T/real" <<'R'
#!/bin/sh
echo "real-args: $*"
echo "real-env: $(env | grep -E '^(NEO_|HOME=|TERM=|LANG=|NO_COLOR=|PATH=|SECRET|OPENAI)' | sort | tr '\n' ' ')"
R
chmod 0755 "$T/real"
# Faux id : -un et -u selon FAKE_USER / FAKE_UID.
cat >"$T/bin/id" <<'R'
#!/bin/sh
case "$1" in -un) echo "$FAKE_USER" ;; -u) echo "$FAKE_UID" ;; esac
R
# Faux runuser : --help annonce --pty sauf si FAKE_NO_PTY=1.
cat >"$T/bin/runuser" <<'R'
#!/bin/sh
if [ "$1" = "--help" ]; then [ "${FAKE_NO_PTY:-0}" = 1 ] || echo "  --pty   create a new pseudo-terminal"; exit 0; fi
echo "runuser: $*"
R
for cmd in sudo setsid; do
    cat >"$T/bin/$cmd" <<R
#!/bin/sh
echo "$cmd: \$*"
R
done
for tool in env grep; do ln -s "$(command -v $tool)" "$T/bin/$tool"; done # seuls programmes réels nécessaires à la copie testée
chmod 0755 "$T/bin/"*

# Copie de l'enveloppeur : chemins figés remplacés, PATH de l'enveloppeur pointé sur les faux.
sed -e "s#^PATH=/usr/sbin:/usr/bin:/sbin:/bin#PATH=$T/bin#" \
    -e "s#^DATA_DIR=.*#DATA_DIR=$T/data#" \
    -e "s#^REAL=.*#REAL=$T/real#" \
    -e "s#^WRAPPER=.*#WRAPPER=$T/neo#" "$WRAP_SRC" >"$T/neo"
chmod 0755 "$T/neo"


# 1. root : runuser vers l'utilisateur du service, sur l'enveloppeur installé.
out=$(FAKE_USER=root FAKE_UID=0 PATH=/usr/bin:/bin "$T/neo" plugins list 2>&1)
[ "$out" = "runuser: --pty -u neo -- $T/neo plugins list" ] && pass "root : runuser --pty (terminal séparé, pas de TIOCSTI)" || fail "root : $out"
out=$(FAKE_USER=root FAKE_UID=0 FAKE_NO_PTY=1 "$T/neo" plugins list 2>&1)
[ "$out" = "sudo: -u neo -H -- $T/neo plugins list" ] && pass "root, runuser sans --pty : repli sur sudo" || fail "root sans pty : $out"
mv "$T/bin/sudo" "$T/bin/sudo.off"
out=$(FAKE_USER=root FAKE_UID=0 FAKE_NO_PTY=1 "$T/neo" plugins list 2>&1)
printf '%s\n' "$out" | grep -q "sans terminal de contrôle" && printf '%s\n' "$out" | grep -q "^setsid: -w runuser -u neo -- $T/neo plugins list$" && pass "root, ni --pty ni sudo : setsid -w avec avertissement" || fail "root dernier recours : $out"
mv "$T/bin/sudo.off" "$T/bin/sudo"

# 2. autre compte : sudo -u neo -H.
out=$(FAKE_USER=alice FAKE_UID=1000 "$T/neo" sessions list 2>&1)
[ "$out" = "sudo: -u neo -H -- $T/neo sessions list" ] && pass "autre compte : sudo -u neo -H" || fail "autre compte : $out"

# 3. utilisateur du service : exécution directe, environnement NEUTRE, dossier de données figé.
out=$(env -i PATH=/usr/bin:/bin FAKE_USER=neo FAKE_UID=998 TERM=xterm-256color LANG=fr_FR.UTF-8 \
    SECRET_KEY=leak OPENAI_API_KEY=leak NEO_ENABLE_PROJECT_PLUGINS=1 NEO_HOME=/tmp/evil "$T/neo" -q "salut" -Q 2>&1)
printf '%s\n' "$out" | grep -q '^real-args: -q salut -Q$' && pass "service : arguments transmis tels quels" || fail "service args : $out"
printf '%s\n' "$out" | grep -q "NEO_HOME=$T/data" && pass "service : NEO_HOME figé sur le dossier du service" || fail "service home : $out"
printf '%s\n' "$out" | grep -qE 'leak|NEO_ENABLE_PROJECT_PLUGINS|/tmp/evil|OPENAI|SECRET' && fail "l'environnement de l'appelant fuit : $out" || pass "service : rien de l'appelant ne passe (clés, projet, home)"
printf '%s\n' "$out" | grep -q 'TERM=xterm-256color' && printf '%s\n' "$out" | grep -q 'LANG=fr_FR.UTF-8' && pass "service : TERM et LANG gardés pour l'éditeur de ligne" || fail "TERM/LANG : $out"
out=$(env -i PATH=/usr/bin:/bin FAKE_USER=neo FAKE_UID=998 NO_COLOR=1 "$T/neo" version 2>&1)
printf '%s\n' "$out" | grep -q 'NO_COLOR=1' && pass "service : NO_COLOR respecté" || fail "NO_COLOR : $out"
out=$(env -i PATH=/usr/bin:/bin FAKE_USER=neo FAKE_UID=998 "$T/neo" version 2>&1)
printf '%s\n' "$out" | grep -q 'TERM=dumb' && printf '%s\n' "$out" | grep -q 'LANG=C.UTF-8' && pass "service : valeurs par défaut sans TERM ni LANG" || fail "défauts : $out"

# 3 bis. `update` : sous le compte de l'appelant (ni runuser ni sudo), environnement neutre, GH_TOKEN transmis.
out=$(env -i PATH=/usr/bin:/bin FAKE_USER=alice FAKE_UID=1000 HOME=/home/alice TERM=xterm GH_TOKEN=tok OPENAI_API_KEY=leak SECRET_KEY=leak "$T/neo" update --check 2>&1)
printf '%s\n' "$out" | grep -q '^real-args: update --check$' && ! printf '%s\n' "$out" | grep -qE 'runuser|sudo' && pass "update : exécuté sous l'appelant, sans runuser ni sudo" || fail "update : $out"
printf '%s\n' "$out" | grep -q 'HOME=/home/alice' && ! printf '%s\n' "$out" | grep -qE 'leak|NEO_HOME' && pass "update : environnement neutre (pas de clés, pas de dossier de données)" || fail "update env : $out"

# 4. sans sudo ni root : message clair, code 1.
mv "$T/bin/sudo" "$T/bin/sudo.off"
out=$(FAKE_USER=alice FAKE_UID=1000 "$T/neo" version 2>&1); rc=$?
[ "$rc" = 1 ] && printf '%s' "$out" | grep -q 'sudo est introuvable' && pass "sans sudo : code 1 et message" || fail "sans sudo : rc=$rc $out"
mv "$T/bin/sudo.off" "$T/bin/sudo"

# 5. binaire réel absent : code 127.
mv "$T/real" "$T/real.off"
out=$(FAKE_USER=neo FAKE_UID=998 "$T/neo" version 2>&1); rc=$?
[ "$rc" = 127 ] && printf '%s' "$out" | grep -q "introuvable" && pass "binaire réel absent : code 127" || fail "réel absent : rc=$rc $out"

# 6. l'enveloppeur ne lit aucune variable pour choisir quoi exécuter.
if grep -nE '\$\{?(NEO_WRAPPER|WRAPPER_|REAL_OVERRIDE|NEO_REAL)' "$WRAP_SRC" >/dev/null; then fail "l'enveloppeur lit une variable de redirection"; else pass "aucune variable de redirection lue"; fi
grep -q '^# neo-cli-wrapper$' "$WRAP_SRC" && pass "marqueur présent (install.sh ne remplace pas un autre neo)" || fail "marqueur absent"

# 7. les constantes figées de l'enveloppeur concordent avec celles d'install.sh (la copie testée les réécrit).
inst() { sed -n "s/^$1=\(.*\)$/\1/p" "$ROOT/deploy/install.sh" | head -n 1; }
wrap() { sed -n "s/^$1=\(.*\)$/\1/p" "$WRAP_SRC" | head -n 1; }
[ "$(wrap DATA_DIR)" = "$(inst STATE_DIR)" ] && pass "dossier de données = STATE_DIR d'install.sh ($(wrap DATA_DIR))" || fail "DATA_DIR $(wrap DATA_DIR) != $(inst STATE_DIR)"
[ "$(wrap REAL)" = "$(inst INST_BIN)/$(inst CLI_REAL)" ] && pass "binaire réel = INST_BIN/CLI_REAL ($(wrap REAL))" || fail "REAL $(wrap REAL) != $(inst INST_BIN)/$(inst CLI_REAL)"
[ "$(wrap WRAPPER)" = "$(inst INST_BIN)/$(inst CLI_WRAPPER)" ] && pass "enveloppeur = INST_BIN/CLI_WRAPPER ($(wrap WRAPPER))" || fail "WRAPPER $(wrap WRAPPER) != $(inst INST_BIN)/$(inst CLI_WRAPPER)"
svc=$(sed -n 's/^User=//p' "$ROOT/deploy/neo.service" | head -n 1)
[ "$(wrap SERVICE_USER)" = "$svc" ] && pass "utilisateur du service = User= de neo.service ($svc)" || fail "SERVICE_USER $(wrap SERVICE_USER) != $svc"

printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" = 0 ]
