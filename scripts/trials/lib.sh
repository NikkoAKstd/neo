# shellcheck shell=bash
# shellcheck disable=SC2034 # variables lues par les scripts qui sourcent celui-ci
# Commun aux essais en conditions réelles (scripts/trials/*.sh) : une ligne par étape dans $TRIAL_REPORT
# (RÉSULTAT<tab>OÙ<tab>ÉTAPE<tab>DÉTAIL), que report.mjs met en tableau. RÉSULTAT : ok, failed ou skipped, jamais deviné.
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
WORK=${TRIAL_WORK:-$(mktemp -d)}
TRIAL_REPORT=${TRIAL_REPORT:-$WORK/report.tsv}
MODEL_PORT=18080
WHERE=${WHERE:?WHERE : le nom de cet essai dans le tableau}
mkdir -p "$WORK" "$(dirname "$TRIAL_REPORT")"
: >"$TRIAL_REPORT"

die() { printf '%s: %s\n' "$(basename "$0")" "$*" >&2; exit 1; }
# Ces scripts installent, purgent et désinstallent : jamais sur une machine qui sert.
[ "${NEO_THROWAWAY:-}" = 1 ] || die "réservé à une machine jetable : NEO_THROWAWAY=1 pour confirmer"
[[ ${1:-} =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-rc\.[0-9]+)?$ ]] || die "usage : $(basename "$0") vX.Y.Z[-rc.N] [vPRÉCÉDENTE]"
TAG=$1 VERSION=${1#v} PREVIOUS=${2:-}

row() { printf '%s\t%s\t%s\t%s\n' "$1" "$WHERE" "$2" "$(printf '%s' "${3:-}" | tr '\t\n' '  ' | cut -c1-300)" >>"$TRIAL_REPORT"; }
# try "Étape" commande… : la suite dépend de ce qui précède, donc un échec arrête tout. La dernière ligne sert de détail.
try() {
    local name=$1 log=$WORK/step.log rc=0
    shift
    printf '\n::group::%s\n' "$name"
    # Sans `if` ni `||` : ils désactiveraient `set -e` dans la fonction essayée.
    set +e
    (set -e; "$@") >"$log" 2>&1 </dev/null
    rc=$?
    set -e
    sed 's/^::/ ::/' "$log"
    printf '::endgroup::\n'
    if [ "$rc" != 0 ]; then
        row failed "$name" "$(grep -v '^[[:space:]]*$' "$log" | tail -1)"
        printf '::error::%s : %s\n' "$WHERE" "$name"
        tail -25 "$log"
        exit 1
    fi
    row ok "$name" "$(grep -v '^[[:space:]]*$' "$log" | tail -1)"
    printf 'ok      %s\n' "$name"
}
talk() { node "$HERE/talk.mjs" "$@"; }
model_start() {
    node "$HERE/fake-model.mjs" "$MODEL_PORT" >"$WORK/model.log" 2>&1 &
    MODEL_PID=$!
    trap 'kill "$MODEL_PID" 2>/dev/null || true' EXIT
    sleep 1
    kill -0 "$MODEL_PID" || die "le faux modèle ne démarre pas : $(cat "$WORK/model.log")"
}
wait_server() { # ORIGINE
    local _
    for _ in $(seq 60); do curl -fsS -o /dev/null --max-time 3 "$1/api/status" 2>/dev/null && return 0; sleep 1; done
    echo "le serveur ne répond pas sur $1"
    return 1
}
# Le serveur répond avant d'avoir joint le démon d'outils : une conversation ouverte entre les deux n'a pas d'outils.
wait_tools() { # ORIGINE
    local _
    for _ in $(seq 60); do curl -fsS --max-time 3 "$1/api/status" 2>/dev/null | grep -Eq '"tools":\{[^}]*"state":"available"' && return 0; sleep 1; done
    echo "les outils ne sont pas là : $(curl -fsS --max-time 3 "$1/api/status" 2>&1 | cut -c1-300)"
    return 1
}
is_version() { # ATTENDUE COMMANDE… : `neo X.Y.Z` ou `neo-server X.Y.Z`
    local want=$1 got
    shift
    got=$("$@" --version </dev/null | tr -d '\r' | awk '{print $2}')
    [ "$got" = "$want" ] || { echo "version $got, attendue $want"; return 1; }
    echo "$got"
}
