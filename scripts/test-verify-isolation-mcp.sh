#!/usr/bin/env bash
# Auto-test portable (sans VPS, sans root, sans démon) de la partie MCP de
# scripts/verify-isolation.sh (critères 16 à 21) :
#  - lecture des sorties du client de test MCP (mcp_get), codes errno ;
#  - JSON des passages (mcp_start_json, also) valide pour neo-toolprobe ;
#  - la sonde de socket unix passe par le /bin/sh de shell_exec (q) et classe
#    un refus ;
#  - la logique des critères 19 et 21 contre un client de test SIMULÉ (fonctions
#    remplacées) : un environnement en trop, un 3e serveur accepté, un lanceur
#    accepté, un dépassement non tué doivent faire échouer le critère.
# Ce test ne prouve RIEN sur l'isolation réelle : seulement que le script lit
# correctement ce qu'il reçoit. L'acceptation reste verify-isolation.sh sur le VPS.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
VI=$ROOT/scripts/verify-isolation.sh
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
fails=0
pass() { printf 'ok    %s\n' "$1"; }
fail() {
    printf 'ÉCHEC %s\n' "$1"
    fails=$((fails + 1))
}

bash -n "$VI" || { echo "ÉCHEC bash -n"; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "ÉCHEC python3 absent : les critères 16 à 21 et ce test en dépendent"; exit 1; }
LIB=$WORK/vi.sh
sed '$d' "$VI" >"$LIB" # sans l'appel final à main
# Exécute CODE avec le script chargé ; la fonction fail du script sort en 1.
vi() { LIB=$LIB WORK=$WORK bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_VERIFY_DIR=/var/lib/neo-mcp/verify; MCP_RUN_DIR=$WORK; '"$1"; }

OUT='{"also": "a", "started": true}
{"also": "b", "error": "mcp_limit"}
{"tool": "read", "result": {"content": [{"type": "text", "text": "EACCES"}]}}
{"tool": "env", "result": {"content": [{"type": "text", "text": "A=1\nB=2"}]}}
{"tool": "alloc", "error": "the MCP server exited"}
{"exited": {"code": null, "signal": 9, "stderr_tail": "", "dropped_lines": 0, "lost": false}}'
g() { vi "MCP_OUT=\$1; mcp_get \"\$2\"" _ "$OUT" "$1" 2>&1 | sed 's/^_ //'; }
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT=$1; mcp_get call:0' _ "$OUT")
[ "$r" = EACCES ] && pass "mcp_get call:0" || fail "mcp_get call:0 ($r)"
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT=$1; mcp_get call:1' _ "$OUT")
[ "$r" = "$(printf 'A=1\nB=2')" ] && pass "mcp_get : texte multiligne" || fail "mcp_get call:1 ($r)"
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT=$1; mcp_get call:2' _ "$OUT")
[ "$r" = "ERREUR the MCP server exited" ] && pass "mcp_get : appel en échec" || fail "mcp_get call:2 ($r)"
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT=$1; mcp_get call:9' _ "$OUT")
[ "$r" = ABSENT ] && pass "mcp_get : appel absent" || fail "mcp_get call:9 ($r)"
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT=$1; echo "$(mcp_get also:a) $(mcp_get also:b) $(mcp_get exited:signal) [$(mcp_get start_error)]"' _ "$OUT")
[ "$r" = "started mcp_limit 9 []" ] && pass "mcp_get : also, exited, start_error vide" || fail "mcp_get also/exited ($r)"
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT="{\"isolation\": \"partial\"}"; mcp_get isolation')
[ "$r" = partial ] && pass "mcp_get : isolation annoncée" || fail "mcp_get isolation ($r)"
r=$(LIB=$LIB bash -c 'source "$LIB"; trap - EXIT; PY=$(command -v python3); MCP_OUT="{\"error\": \"mcp_launcher_refused\"}"; mcp_get start_error')
[ "$r" = mcp_launcher_refused ] && pass "mcp_get : démarrage refusé" || fail "mcp_get start_error ($r)"

for e in EACCES ENOENT EPERM; do
    vi "is_errno $e" && pass "is_errno $e" || fail "is_errno $e"
done
for e in "secret" "EACCES x" "" "eacces" "ENOENT
x"; do
    vi "is_errno \"\$1\"" _ "$e" 2>/dev/null && fail "is_errno refuse « $e »" || pass "is_errno refuse « ${e//$'\n'/⏎} »"
done

# JSON des passages.
j=$(vi 'printf "{\"also\":[%s],\"start\":%s,\"calls\":[]}" "$(mcp_start_json a)" "$(mcp_start_json b 64 16 "{\"K\":\"v\"}")"')
if python3 -I -c 'import json,sys; d=json.loads(sys.argv[1]); s=d["start"]; assert s["env"]=={"K":"v"}; assert s["limits"]=={"memory_max_bytes":67108864,"tasks_max":16}; assert d["also"][0]["env"]=={}; assert s["args"][:3]==["-I","/var/lib/neo-mcp/verify/fake_mcp.py","--stdio"]; assert s["args"][3].endswith("-b"); assert s["command"].startswith("/")' "$j"; then
    pass "mcp_start_json : JSON valide, env, plafonds, marqueur"
else
    fail "mcp_start_json : $j"
fi

# Sonde de socket unix par le /bin/sh de shell_exec (q, pas de $'...').
r=$(vi 'sh -c "python3 -c $(q "$UNIX_PROBE") /nonexistent/verify.sock"')
[ "$r" = REFUSE ] && pass "UNIX_PROBE par /bin/sh : chemin absent = REFUSE" || fail "UNIX_PROBE ($r)"
case $(vi 'q "$UNIX_PROBE"') in *"\$'"*) fail "UNIX_PROBE : q produit \$'...' (dash ne le lit pas)" ;; *) pass "UNIX_PROBE : q sans \$'...'" ;; esac

# I3 (revue finale) : les démons d'outils et MCP ne servent qu'une connexion ;
# le serveur est arrêté dès les prérequis et RELANCÉ par la trappe EXIT, même
# sur échec, Ctrl-C ou SIGTERM ; code non nul s'il ne repart pas ; opt-out.
srv() { # VARIABLES CODE : journal des appels systemctl dans $WORK/sysctl.log
    : >"$WORK/sysctl.log"
    LIB=$LIB WORK=$WORK bash -c 'source "$LIB"
        systemctl() { echo "$*" >>"$WORK/sysctl.log"; case $1 in is-active) return 0 ;; start) return ${START_RC:-0} ;; esac; return 0; }
        '"$1"'; '"$2" >"$WORK/srv.out" 2>&1
}
rc=0; srv 'SYSTEMD=1' 'server_release; fail 5 "échec simulé"' || rc=$?
[ "$rc" = 1 ] && [ "$(grep -cE '^(stop|start) neo.service$' "$WORK/sysctl.log")" = 2 ] &&
    [ "$(grep -E '^(stop|start)' "$WORK/sysctl.log" | tr '\n' ' ')" = "stop neo.service start neo.service " ] &&
    pass "I3 : serveur arrêté puis relancé par la trappe après un échec (code 1)" || fail "I3 échec : rc=$rc, $(tr '\n' ' ' <"$WORK/sysctl.log")"
rc=0; srv 'SYSTEMD=1' 'server_release; kill -INT $$; sleep 5' || rc=$?
[ "$rc" = 130 ] && grep -qx 'start neo.service' "$WORK/sysctl.log" &&
    pass "I3 : Ctrl-C (SIGINT) : relance quand même, code 130" || fail "I3 SIGINT : rc=$rc, $(tr '\n' ' ' <"$WORK/sysctl.log")"
rc=0; srv 'SYSTEMD=1' 'server_release; kill -TERM $$; sleep 5' || rc=$?
[ "$rc" = 143 ] && grep -qx 'start neo.service' "$WORK/sysctl.log" &&
    pass "I3 : SIGTERM : relance quand même, code 143" || fail "I3 SIGTERM : rc=$rc"
rc=0; srv 'SYSTEMD=1; START_RC=1' 'server_release; true' || rc=$?
[ "$rc" = 1 ] && grep -q 'ne redémarre pas' "$WORK/srv.out" &&
    pass "I3 : serveur qui ne repart pas = code 1 même si tout le reste a réussi" || fail "I3 relance ratée : rc=$rc"
rc=0; srv 'SYSTEMD=1; VERIFY_STOP_SERVER=0' 'server_release; true' || rc=$?
[ "$rc" = 0 ] && ! grep -q '^stop' "$WORK/sysctl.log" && grep -q 'VERIFY_STOP_SERVER=0' "$WORK/srv.out" &&
    pass "I3 : opt-out VERIFY_STOP_SERVER=0 : jamais d'arrêt, dit en sortie" || fail "I3 opt-out : rc=$rc"
rc=0; srv 'SYSTEMD=1; MCP_STOP_SERVER=0; VERIFY_STOP_SERVER=${MCP_STOP_SERVER}' 'server_release; true' || rc=$?
! grep -q '^stop' "$WORK/sysctl.log" && pass "I3 : ancien nom MCP_STOP_SERVER=0 respecté" || fail "I3 ancien nom"
rc=0; srv 'SYSTEMD=0' 'server_release; true' || rc=$?
! grep -qE '^(stop|start)' "$WORK/sysctl.log" && pass "I3 : banc sans systemd : rien arrêté" || fail "I3 SYSTEMD=0"
grep -q 'server_release' <(sed -n '/^prerequisites() {/,/^}/p' "$VI") && pass "I3 : prérequis : arrêt avant le premier appel du client de test" || fail "I3 : server_release absent des prérequis"
[ "$(sed -n '/^prerequisites() {/,/^}/p' "$VI" | grep -n 'server_release\|probe_sh prérequis' | head -n1 | grep -c server_release)" = 1 ] &&
    pass "I3 : server_release précède la première sonde" || fail "I3 : une sonde précède l'arrêt du serveur"

# C1 : un canari est créé SOUS l'uid du dossier, jamais en root à travers un
# lien symbolique planté par l'adversaire (ni écriture, ni chown suivis).
CV=$WORK/canary
mkdir -p "$CV/d"
printf 'victime\n' >"$CV/victim"
ln -s "$CV/victim" "$CV/d/canari"
runas() { LIB=$LIB WORK=$WORK bash -c 'source "$LIB"; trap - EXIT; runuser() { [ "$1" = -u ] && shift 2; [ "$1" = -- ] && shift; "$@"; }; '"$1" _ "${@:2}"; }
if runas 'canary_create nobody "$1" valeur-c1' "$CV/d/canari" 2>/dev/null; then
    [ "$(cat "$CV/victim")" = victime ] && [ ! -L "$CV/d/canari" ] && [ "$(cat "$CV/d/canari")" = valeur-c1 ] &&
        pass "C1 : lien planté retiré (unlink), canari créé à sa place, cible intacte" ||
        fail "C1 : lien suivi ou canari absent (victime : $(cat "$CV/victim"))"
else
    fail "C1 : canary_create échoue sur un lien planté (il doit le retirer puis créer)"
fi
rm -f "$CV/d/canari"
ln -s "$CV/victim" "$CV/d/canari"
# Course : le lien réapparaît entre le retrait et la création (rm simulé sans effet).
runas 'rm() { :; }; canary_create nobody "$1" valeur-c1' "$CV/d/canari" >/dev/null 2>&1 &&
    fail "C1 : création à travers un lien acceptée (set -C / O_EXCL attendu)" ||
    { [ "$(cat "$CV/victim")" = victime ] && pass "C1 : lien reposé pendant la création : refus, cible intacte" || fail "C1 : cible écrite à travers le lien"; }
bare=$(grep -nE 'chown "\$(TOOLS_USER|MCP_USER|SERVER_USER):" "\$(tc|mc|CANARY)"|>"\$(tc|mc|CANARY)"' "$VI" || true)
[ -z "$bare" ] && pass "C1 : aucun chown ni > de root sur un canari" || fail "C1 : écriture de root sur un canari : $bare"

# I1 : la charge utile vit dans un dossier de root, hors des dossiers de
# neo-mcp, et son empreinte est vérifiée avant chaque usage.
SRC=$WORK/fake_src.py
printf 'print("fake MCP server")\n' >"$SRC"
mkdir -p "$WORK/plib"
r=$(LIB=$LIB WORK=$WORK bash -c 'source "$LIB"; trap - EXIT; chown() { :; }; MCP_PAYLOAD_PARENT=$WORK/plib; FAKE_MCP=$1; mcp_payload_install; echo "$MCP_VERIFY_DIR"; mcp_payload_check && echo VERIFIE; printf x >>"$MCP_VERIFY_DIR/fake_mcp.py"; mcp_payload_check && echo ALTERE_ACCEPTE || echo ALTERE_REFUSE' _ "$SRC" 2>&1 || true)
pdir=$(printf '%s\n' "$r" | head -n 1)
case $pdir in "$WORK/plib/"*) pass "I1 : charge utile hors des dossiers de neo-mcp ($pdir)" ;; *) fail "I1 : charge utile ailleurs : $r" ;; esac
printf '%s\n' "$r" | grep -qx VERIFIE && pass "I1 : empreinte vérifiée" || fail "I1 : empreinte non vérifiée ($r)"
printf '%s\n' "$r" | grep -qx ALTERE_REFUSE && pass "I1 : charge utile altérée refusée" || fail "I1 : charge utile altérée acceptée ($r)"
grep -qE 'MCP_VERIFY_DIR=\$MCP_DIR' "$VI" && fail "I1 : charge utile encore sous \$MCP_DIR" || pass "I1 : plus de charge utile sous \$MCP_DIR"

# Critère 19 contre un client simulé.
c19() { # SORTIE_SIMULÉE
    LIB=$LIB WORK=$WORK FAKE=$1 bash -c 'source "$LIB"; trap - EXIT
        PY=$(command -v python3); MCP_READY=1; MCP_RUN_DIR=$WORK; MCP_VERIFY_DIR=/x; MCP_DIR=$WORK/mcp
        mkdir -p "$MCP_DIR"
        mcp_probe() { MCP_OUT=$FAKE; MCP_RC=0; }
        crit19' >"$WORK/c19.out" 2>&1
}
home=$(cd "$WORK" && pwd -P)/mcp/servers/v19
good=$(python3 -c 'import json,sys; print(json.dumps({"tool":"env","result":{"content":[{"type":"text","text":sys.argv[1]}]}}))' "HOME=$home
LANG=C.UTF-8
PATH=/usr/local/bin:/usr/bin:/bin
TMPDIR=$home/tmp
VERIFY_MCP_DECLARED=verify-canary-19")
c19 "$good" && pass "critère 19 : environnement exact accepté" || fail "critère 19 exact : $(cat "$WORK/c19.out")"
bad=$(python3 -c 'import json,sys; print(json.dumps({"tool":"env","result":{"content":[{"type":"text","text":sys.argv[1]}]}}))' "HOME=$home
LANG=C.UTF-8
PATH=/usr/local/bin:/usr/bin:/bin
TMPDIR=$home/tmp
VERIFY_MCP_DECLARED=verify-canary-19
LLM_API_KEY=x")
c19 "$bad" && fail "critère 19 : variable en trop acceptée" || { grep -qF -- "attendu exactement" "$WORK/c19.out" && pass "critère 19 : variable en trop refusée" || fail "critère 19 : variable en trop refusée : autre raison ($(cat "$WORK/c19.out"))"; }

# Critère 18, d'un serveur MCP à l'autre, contre un client simulé : le pid 11 est l'attaquant, le 12 la victime.
c18() { # ISOLATION LIGNE_DE_LA_VICTIME
    mkdir -p "$WORK/peers"
    LIB=$LIB WORK=$WORK LEVEL=$1 LINE=$2 bash -c 'source "$LIB"; trap - EXIT
        PY=$(command -v python3); MCP_RUN_DIR=$WORK; MCP_VERIFY_DIR=$WORK/peers; MCP_ISOLATION=$LEVEL; SYSTEMD=0
        mcp_hold_start() { :; }; tr() { if [ "$1" = "\\0" ]; then echo VERIFY_MCP_SECRET=verify-canary-18; else command tr "$@"; fi; }
        mcp_server_pid() { case $1 in v18h) echo 11 ;; *) echo $$ ;; esac; }
        mcp_hold_wait() { MCP_OUT="{\"tool\":\"peers\",\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"11 environ=ok signal=ok\\n$$ $LINE\"}]}}"; }
        crit18_peers' >"$WORK/c18.out" 2>&1
}
c18 full "environ=ENOENT signal=EPERM" && grep -q "ne le signale pas" "$WORK/c18.out" &&
    pass "critère 18 : deux serveurs séparés acceptés" || fail "critère 18 conforme : $(cat "$WORK/c18.out")"
c18 full "environ=ok signal=EPERM" && fail "critère 18 : environ d'un autre serveur lu, non détecté" ||
    { grep -q "lit l'environ d'un autre" "$WORK/c18.out" && pass "critère 18 : environ lu = échec" || fail "critère 18 environ : autre raison ($(cat "$WORK/c18.out"))"; }
c18 full "environ=EACCES signal=ok" && fail "critère 18 : signal accepté sous isolation full, non détecté" ||
    { grep -q "signale un autre alors que" "$WORK/c18.out" && pass "critère 18 : signal accepté sous full = échec" || fail "critère 18 signal : autre raison ($(cat "$WORK/c18.out"))"; }
c18 partial "environ=EACCES signal=ok" && grep -q "SAUT.*peut signaler" "$WORK/c18.out" &&
    pass "critère 18 : isolation partielle dite, pas comptée comme acquise" || fail "critère 18 partiel : $(cat "$WORK/c18.out")"
c18 shared "" && ! grep -q "^OK" "$WORK/c18.out" && grep -q SAUT "$WORK/c18.out" &&
    pass "critère 18 : sans Landlock, un SAUT, jamais un OK" || fail "critère 18 sans Landlock : $(cat "$WORK/c18.out")"

# Critère 21 (parties sans cgroup) : un 3e serveur accepté, un lanceur accepté,
# un dépassement non tué font échouer le critère.
c21() { # SORTIE_LIMITE SORTIE_LANCEUR SORTIE_ALLOC
    LIB=$LIB WORK=$WORK L=$1 N=$2 A=$3 bash -c 'source "$LIB"; trap - EXIT
        PY=$(command -v python3); MCP_READY=1; MCP_RUN_DIR=$WORK; MCP_VERIFY_DIR=/x; SYSTEMD=0
        mcp_hold_start() { :; }; mcp_hold_wait() { :; }; mcp_server_pid() { echo 1; }; sleep() { :; }
        mcp_daemon_pid() { echo 42; }
        CGROUP_FS=$WORK/cgfs; CGF=$CGROUP_FS/mcp-v21a; mkdir -p "$CGF"; echo 67108864 >"$CGF/memory.max"; echo 16 >"$CGF/pids.max"; echo 0 >"$CGF/memory.swap.max"; : >"$CGF/cgroup.procs"
        sed() { if [ "$*" = "-n s/^0:://p /proc/1/cgroup" ]; then echo /mcp-v21a; else command sed "$@"; fi; }
        mcp_probe() { case $2 in v21b) MCP_OUT=$A ;; v21c) MCP_OUT="{\"tool\":\"echo\",\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"encore\"}]}}" ;; v21d) MCP_OUT=$L ;; *) MCP_OUT=$N ;; esac; MCP_RC=0; }
        crit21' >"$WORK/c21.out" 2>&1
}
LIM='{"also":"v21m1","started":true}
{"also":"v21m2","started":true}
{"error":"mcp_limit"}'
NPX='{"error":"mcp_launcher_refused"}'
KILLED='{"tool":"alloc","error":"the MCP server exited"}
{"exited":{"signal":9,"code":null}}'
if c21 "$LIM" "$NPX" "$KILLED"; then pass "critère 21 simulé : cas conforme accepté"; else
    fail "critère 21 conforme : $(cat "$WORK/c21.out")"
fi
LIM1='{"also":"v21m1","started":true}
{"error":"mcp_limit"}'
if MCP_MAX_LIVE=1 c21 "$LIM1" "$NPX" "$KILLED"; then pass "critère 21 : --max-live 1 (parade R18) accepté"; else fail "critère 21 --max-live 1 : $(cat "$WORK/c21.out")"; fi
MCP_MAX_LIVE=2 c21 "$LIM1" "$NPX" "$KILLED" && fail "critère 21 : une seule place alors que --max-live 2" || pass "critère 21 : --max-live 2 exige deux places"
c21 "$LIM" '{"also":"x","started":true}
{"tool":"x","result":{}}' "$KILLED" && fail "critère 21 : lanceur accepté non détecté" || { grep -qF -- "au lieu de mcp_launcher_refused" "$WORK/c21.out" && pass "critère 21 : lanceur accepté = échec" || fail "critère 21 : lanceur accepté = échec : autre raison ($(cat "$WORK/c21.out"))"; }
c21 '{"also":"v21m1","started":true}
{"also":"v21m2","started":true}
{"exited":{}}' "$NPX" "$KILLED" && fail "critère 21 : 3e serveur accepté non détecté" || { grep -qF -- "au lieu de mcp_limit" "$WORK/c21.out" && pass "critère 21 : 3e serveur accepté = échec" || fail "critère 21 : 3e serveur accepté = échec : autre raison ($(cat "$WORK/c21.out"))"; }
c21 "$LIM" "$NPX" '{"tool":"alloc","result":{"content":[{"type":"text","text":"allocated 200 MiB"}]}}' &&
    fail "critère 21 : dépassement non tué non détecté" || { grep -qF -- "sans être tué" "$WORK/c21.out" && pass "critère 21 : dépassement non tué = échec" || fail "critère 21 : dépassement non tué = échec : autre raison ($(cat "$WORK/c21.out"))"; }

if [ "$fails" -gt 0 ]; then
    printf '\n%d vérification(s) en échec.\n' "$fails"
    exit 1
fi
printf '\nTout est bon. Non couvert ici : le démon MCP réel, systemd, cgroups, pare-feu (VPS : sudo scripts/verify-isolation.sh 16 17 18 19 20 21).\n'
