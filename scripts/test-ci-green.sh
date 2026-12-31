#!/usr/bin/env bash
# Test de scripts/ci-green.sh, sans réseau : dépôt git jetable et faux gh. Une réponse de trop, et du code non testé passe.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.org GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.org
export GITHUB_REPOSITORY=o/r GITHUB_EVENT_NAME=push GITHUB_OUTPUT="$T/out" GITHUB_STEP_SUMMARY="$T/summary" T
FAIL=0

mkdir "$T/g" "$T/bin" && cd "$T/g" && git init -q && echo a >a && git add a && git commit -qm "neo" || exit 1
TREE=$(git rev-parse 'HEAD^{tree}')
# Le faux gh sert $T/artifacts.json, $T/run-ID.json et $T/commit-SHA.json, et refuse le reste.
cat >"$T/bin/gh" <<'GH'
#!/usr/bin/env bash
[ "$1 $3" = "api --jq" ] || exit 1
case $2 in
    "repos/o/r/actions/artifacts?name=ci-green-"*"&per_page="*)
        name=${2#*name=}; jq --arg n "${name%%&*}" '.artifacts |= map(select(.name == $n))' "$T/artifacts.json" | jq -r "$4" ;;
    repos/o/r/actions/runs/*) jq -r "$4" "$T/run-${2##*/}.json" ;;
    repos/o/r/git/commits/*) jq -r "$4" "$T/commit-${2##*/}.json" ;;
    *) exit 1 ;;
esac
GH
chmod +x "$T/bin/gh"

artifacts() { jq -n --args '{artifacts: [$ARGS.positional[] | split(" ") | {name: .[0], expired: (.[1] == "expired"),
    workflow_run: {id: (.[2] | tonumber), repository_id: 1, head_repository_id: (.[3] | tonumber)}}]}' "$@" >"$T/artifacts.json"; }
run() { # ID CHEMIN ÉTAT RÉSULTAT DÉPÔT COMMIT
    jq -n --arg id "$1" --arg path "$2" --arg status "$3" --arg conclusion "$4" --argjson from "$5" --arg sha "$6" \
        '{path: $path, status: $status, conclusion: (if $conclusion == "" then null else $conclusion end), repository: {id: 1},
          head_repository: {id: $from}, head_sha: $sha, html_url: "https://example.org/runs/\($id)"}' >"$T/run-$1.json"
}
commit() { jq -n --arg t "$2" '{tree: {sha: $t}}' >"$T/commit-$1.json"; }
# La bonne réponse, que chaque cas abîme d'un seul endroit.
good() { artifacts "ci-green-$TREE ok 7 1"; run 7 .github/workflows/ci.yml completed success 1 aaa; commit aaa "$TREE"; }
expect() { # LIBELLÉ ATTENDU
    local got
    : >"$T/out"
    PATH="$T/bin:$PATH" "$ROOT/scripts/ci-green.sh" >/dev/null || got="code $?"
    got=${got:-$(tail -n +2 "$T/out" | paste -sd' ')}
    if [ "$got" = "$2" ] && [ "$(head -1 "$T/out")" = "tree=$TREE" ]; then echo "ok   $1"; else
        FAIL=1; echo "FAIL $1 : attendu « $2 », obtenu « $got »"
    fi
}
YES="reuse=true run=https://example.org/runs/7"

good; expect "le même contenu, déjà vert : réutilisé" "$YES"
grep -q 'https://example.org/runs/7' "$T/summary" && echo "ok   l'exécution réutilisée est nommée" || { FAIL=1; echo "FAIL l'exécution réutilisée est nommée"; }
good; run 7 .github/workflows/ci.yml@refs/heads/x completed success 1 aaa; expect "chemin suivi d'une référence" "$YES"
good; GITHUB_EVENT_NAME=workflow_dispatch expect "lancement à la main : tout tourne" reuse=false
artifacts; expect "aucune preuve" reuse=false
good; artifacts "ci-green-$(printf '%040d' 1) ok 7 1"; expect "preuve d'un autre contenu" reuse=false
good; artifacts "ci-green-$TREE expired 7 1"; expect "preuve expirée" reuse=false
good; artifacts "ci-green-$TREE ok 7 2"; expect "preuve d'un fork" reuse=false
good; run 7 .github/workflows/ci.yml completed success 2 aaa; expect "exécution d'un fork" reuse=false
good; run 7 .github/workflows/other.yml completed success 1 aaa; expect "autre workflow" reuse=false
good; run 7 .github/workflows/ci.yml completed failure 1 aaa; expect "CI en échec" reuse=false
good; run 7 .github/workflows/ci.yml in_progress "" 1 aaa; expect "CI relancée, pas finie" reuse=false
good; commit aaa "$(printf '%040d' 2)"; expect "partie d'un commit au contenu différent" reuse=false
good; rm "$T/commit-aaa.json"; expect "commit introuvable" reuse=false
good; rm "$T/run-7.json"; expect "exécution introuvable" reuse=false
good; rm "$T/artifacts.json"; expect "API en panne" reuse=false
good; echo '<html>' >"$T/run-7.json"; expect "réponse illisible" reuse=false
good; artifacts "ci-green-$TREE ok 6 1" "ci-green-$TREE ok 7 1"; run 6 .github/workflows/ci.yml completed cancelled 1 aaa
expect "une mauvaise preuve n'en cache pas une bonne" "$YES"
exit $FAIL
