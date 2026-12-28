#!/usr/bin/env bash
# Test de scripts/next-version.sh, release-notes.sh, bump-version.sh, release-commit.sh, release-wait-ci.sh, release-attach.sh,
# release-retry-macos.sh et check-pr.sh,
# sans réseau : dépôt git jetable.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.org GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.org
unset GITHUB_OUTPUT
PASS=0 FAIL=0
pass() { PASS=$((PASS + 1)); printf 'ok   %s\n' "$*"; }
fail() { FAIL=$((FAIL + 1)); printf 'FAIL %s\n' "$*"; }
c() { git commit -q --allow-empty -m "$@"; }
plan() { "$ROOT/scripts/next-version.sh" "$1" 2>&1 | tr '\n' ' '; }
expect() { # LIBELLÉ CANAL ATTENDU
    local out; out=$(plan "$2")
    case "$out" in "$3"*) pass "$1" ;; *) fail "$1 : attendu « $3 », obtenu « $out »" ;; esac
}
# Ce que fait release.yml : un commit « release: » sous le tag seulement, la branche ne bouge pas.
publish() { git checkout -q --detach && c "release: ${1#v}" && git tag "$1" && git checkout -q "$2"; }

mkdir "$T/g" && cd "$T/g" && git init -q -b main && c "neo"
expect "aucun tag : refus" rc "next-version: aucun tag"
git tag v1.13.0; git checkout -q -b develop
expect "rien de neuf : rien" rc "release=false tag=v1.13.0"
c "docs: page"; c "ci(deps): x"; c "chore: y"
expect "docs, ci et chore seuls : rien" rc "release=false tag=v1.13.0"
c "fix(web): bouton"
expect "fix : correctif, rc.1" rc "release=true tag=v1.13.1-rc.1 version=1.13.1-rc.1 previous=v1.13.0"
publish v1.13.1-rc.1 develop
expect "déjà publié : rien" rc "release=false tag=v1.13.1-rc.1"
c "ci: machines"; c "docs: page"; c "test: cas"
expect "ci, docs et test après une rc : rien, même si la stable est plus vieille" rc "release=false tag=v1.13.1-rc.1 version=1.13.1-rc.1 previous=v1.13.0"
expect "la même branche, en stable : publiée" stable "release=true tag=v1.13.1 version=1.13.1 previous=v1.13.0"
c "fix: autre"
expect "deuxième correctif : rc.2" rc "release=true tag=v1.13.1-rc.2 version=1.13.1-rc.2 previous=v1.13.1-rc.1"
for i in 2 3 4 5 6 7 8 9; do git tag "v1.13.1-rc.$i" v1.13.1-rc.1; done
expect "rc.10 après rc.9 (ordre numérique)" rc "release=true tag=v1.13.1-rc.10"
c "feat(cli): commande"
expect "feat : mineure, N repart à 1" rc "release=true tag=v1.14.0-rc.1 version=1.14.0-rc.1 previous=v1.13.0"
publish v1.14.0-rc.1 develop
git checkout -q main && git merge -q --no-ff -m "Merge pull request #9 from x/develop" develop
expect "merge sur main : stable, sans suffixe" stable "release=true tag=v1.14.0 version=1.14.0 previous=v1.13.0"
publish v1.14.0 main
expect "stable déjà publiée : rien" stable "release=false tag=v1.14.0"
git checkout -q develop
expect "develop après la stable : rien" rc "release=false tag=v1.14.0"
c "feat!: format"
expect "point d'exclamation : majeure" rc "release=true tag=v2.0.0-rc.1"
git reset -q --hard HEAD~1; c "fix: x" -m "BREAKING CHANGE: format"
expect "BREAKING CHANGE dans le corps : majeure" rc "release=true tag=v2.0.0-rc.1"
git reset -q --hard HEAD~1; c "build(deps): bump z" -m "BREAKING CHANGE: chez eux"
expect "rupture recopiée d'une dépendance : correctif" rc "release=true tag=v1.14.1-rc.1"
c "Un titre sans type"
expect "titre sans type : correctif" rc "release=true tag=v1.14.1-rc.1"
# Correctif urgent : main avance seule, puis revient dans develop.
git checkout -q main && c "fix: urgent"
expect "hotfix sur main" stable "release=true tag=v1.14.1 version=1.14.1 previous=v1.14.0"
publish v1.14.1 main
git checkout -q develop && git merge -q --no-ff -m "Merge main" main 2>/dev/null
expect "develop reprend au-dessus du hotfix" rc "release=true tag=v1.14.2-rc.1"

git checkout -q --detach v1.14.0; c "feat(web): recherche"; c "fix: \$(touch $T/pwned) \`id\`"; c "build(deps): bump @types/node"; c "docs: b"; c "feat(api)!: rupture"; c "release: 9.9.9"
notes=$("$ROOT/scripts/release-notes.sh" v1.14.0)
[ "$(printf '%s' "$notes" | grep '^## ' | tr '\n' ' ')" = "## Breaking changes ## New ## Fixed ## Also ## Dependencies " ] && printf '%s' "$notes" | grep -qF -- '- **web**: recherche' && printf '%s' "$notes" | grep -qF -- '- bump `@types/node`' &&
    ! printf '%s' "$notes" | grep -q 9.9.9 && [ ! -e "$T/pwned" ] && pass "notes rangées par type" || fail "notes : $notes"

# bump-version sur une copie minimale (pas de Cargo.lock : cargo update sans effet).
mkdir -p "$T/r/scripts" "$T/r/crates/a" "$T/r/editors/vscode"; cp "$ROOT/scripts/bump-version.sh" "$T/r/scripts/"; cd "$T/r" || exit 1
printf '[workspace.metadata.neo]\nrelease = false\n\n[workspace.package]\nversion = "1.2.3"\n\n[dependencies]\nfoo = { version = "1.2.3" }\n' >Cargo.toml
printf 'neo-x = { version = "1.2.3", path = "../x" }\n' >crates/a/Cargo.toml
printf '{\n  "version": "1.2.3"\n}\n' | tee editors/vscode/package.json >editors/vscode/package-lock.json
cargo() { :; }; export -f cargo
scripts/bump-version.sh 1.3.0-rc.2 >/dev/null 2>&1
grep -q '^version = "1.3.0-rc.2"' Cargo.toml && grep -qx 'release = true' Cargo.toml && grep -q 'foo = { version = "1.2.3" }' Cargo.toml && grep -q '"1.3.0-rc.2", path' crates/a/Cargo.toml && grep -q '"version": "1.3.0"' editors/vscode/package.json &&
    pass "bump : workspace et crates en rc, VS Code sans suffixe" || fail "bump : $(cat Cargo.toml crates/a/Cargo.toml editors/vscode/package.json)"
for bad in "1.2.3" "1.3.0; x" "1.3" "minor" "1.3.0-rc2" ""; do
    scripts/bump-version.sh "$bad" >/dev/null 2>&1 && fail "bump « $bad » accepté" || pass "bump « $bad » refusé"
done

sed -i.bak '/^release = /d' Cargo.toml
scripts/bump-version.sh 1.4.0 >/dev/null 2>&1 && fail "bump sans marqueur de release accepté" || pass "bump refusé si le marqueur de release manque"
grep -qx 'release = false' "$ROOT/Cargo.toml" && pass "les branches ne se disent pas release" || fail "Cargo.toml : release = true hors d'un tag"

# release-commit : deux jobs partis du même commit, à des moments différents, obtiennent le même.
cp "$ROOT/scripts/release-commit.sh" scripts/ && printf '[workspace.metadata.neo]\nrelease = false\n\n[workspace.package]\nversion = "1.2.3"\n' >Cargo.toml
git init -q . && git add -A && GIT_COMMITTER_DATE="2026-01-02T03:04:05+01:00" git commit -qm "feat: x"
git clone -q . ../r2
scripts/release-commit.sh v1.3.0-rc.1 >/dev/null 2>&1; sleep 1.1; (cd ../r2 && scripts/release-commit.sh v1.3.0-rc.1 >/dev/null 2>&1)
one=$(git rev-parse "v1.3.0-rc.1^{commit}") two=$(git -C ../r2 rev-parse "v1.3.0-rc.1^{commit}")
[ -n "$one" ] && [ "$one" = "$two" ] && [ "$(git describe --tags --dirty)" = v1.3.0-rc.1 ] && [ "$(git log -1 --format=%s)" = "release: 1.3.0-rc.1" ] &&
    pass "release-commit : même commit dans chaque job" || fail "release-commit : $one / $two"

# build-version : le tag n'est pas sur la branche, seul son commit « release: » manque.
bv() { "$ROOT/scripts/build-version.sh" 2>/dev/null; }
git checkout -q -b dev HEAD^ && git commit -q --allow-empty -m "feat: y"; sha() { git rev-parse --short=7 HEAD; }
bv && fail "build-version : une préversion prise pour base" || pass "build-version : aucun tag stable, refus"
git tag v1.2.9 HEAD^; git commit -q --allow-empty -m "release: 1.3.0"; git tag v1.3.0; git reset -q --hard HEAD^
[ "$(bv)" = "1.3.0-dev+$(sha)" ] && pass "build-version : la stable que la branche contient" || fail "build-version : $(bv)"
git checkout -q HEAD^; [ "$(bv)" = "1.2.9-dev+$(sha)" ] && pass "build-version : pas une version plus récente que le code" || fail "build-version, ancien commit : $(bv)"

# release-attach, avec un faux gh : la release apparaît au troisième essai, ou le job linux échoue.
mkdir "$T/bin"; : >"$T/f"; export T
cat >"$T/bin/gh" <<'GH'
#!/usr/bin/env bash
case "$1 $2" in
    "release view") echo x >>"$T/views"; [ "$MODE" = late ] && [ "$(wc -l <"$T/views")" -ge 3 ] ;;
    "release upload") echo "$*" >"$T/upload" ;;
    "api "*) [ "$MODE" != broken ] || echo failure ;;
esac
GH
chmod +x "$T/bin/gh"
attach() { rm -f "$T/views" "$T/upload"; MODE=$1 PATH="$T/bin:$PATH" GITHUB_REPOSITORY=o/r GITHUB_RUN_ID=1 ATTACH_DELAY=0 ATTACH_TRIES=5 "$ROOT/scripts/release-attach.sh" v1.0.0 "${2:-$T/f}" >/dev/null 2>&1; }
attach late && grep -q "release upload v1.0.0 $T/f --clobber" "$T/upload" && pass "release-attach : attend la release" || fail "release-attach : release en retard"
attach broken || [ "$(wc -l <"$T/views")" != 1 ] || [ -e "$T/upload" ] && fail "release-attach : job linux en échec" || pass "release-attach : s'arrête si le job linux a échoué"
attach never && fail "release-attach : release jamais créée" || pass "release-attach : abandonne si la release ne vient pas"
attach late "$T/absent" && fail "release-attach : fichier absent accepté" || pass "release-attach : fichier absent refusé"

# release-wait-ci, avec un faux gh : pas encore d'exécution, en cours, puis finie.
cat >"$T/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "$2" >>"$T/asked"
case "$MODE $(wc -l <"$T/asked")" in
    down*) exit 1 ;;
    *" 1") ;;
    slow*|*" 2") echo "in_progress  https://x/1" ;;
    *) echo "completed $MODE https://x/1" ;;
esac
GH
waitci() { rm -f "$T/asked"; MODE=$1 PATH="$T/bin:$PATH" GITHUB_REPOSITORY=o/r CI_DELAY=0 CI_TRIES=5 "$ROOT/scripts/release-wait-ci.sh" abc123 >/dev/null 2>&1; }
if waitci success && [ "$(wc -l <"$T/asked")" = 3 ] && grep -q 'ci.yml/runs?head_sha=abc123&event=push' "$T/asked"; then pass "release-wait-ci : attend la CI verte de ce commit"; else fail "release-wait-ci : CI verte"; fi
if waitci failure || [ "$(wc -l <"$T/asked")" != 3 ]; then fail "release-wait-ci : CI en échec"; else pass "release-wait-ci : s'arrête si la CI a échoué"; fi
waitci cancelled && fail "release-wait-ci : CI annulée acceptée" || pass "release-wait-ci : une CI annulée ne vaut pas une CI verte"
waitci slow && fail "release-wait-ci : CI jamais finie" || pass "release-wait-ci : abandonne si la CI ne finit pas"
waitci down && fail "release-wait-ci : GitHub muet" || pass "release-wait-ci : sans réponse de GitHub, rien n'est publié"

# release-retry-macos, avec un faux gh : $T/runs.json, $T/jobs-<exécution>.json, et les relances notées dans $T/rerun.
cat >"$T/bin/gh" <<'GH'
#!/usr/bin/env bash
case "$*" in
    "api -X POST repos/o/r/actions/runs/"*"/rerun-failed-jobs") echo "$4" | cut -d/ -f6 >>"$T/rerun" ;;
    "api repos/o/r/actions/workflows/release.yml/runs?"*) cat "$T/runs.json" ;;
    "api repos/o/r/actions/runs/"*"/jobs?per_page=100") cat "$T/jobs-$(echo "$2" | cut -d/ -f6).json" ;;
    *) echo "appel imprévu : $*" >&2; exit 1 ;;
esac
GH
run() { # ID BRANCHE ÉTAT CONCLUSION ÂGE_EN_HEURES
    jq -n --argjson i "$1" --arg b "$2" --arg s "$3" --arg c "$4" --argjson h "$5" \
        '{id: $i, head_branch: $b, status: $s, conclusion: $c, created_at: (now - $h * 3600 | todate)}'
}
job() { jq -n --arg n "$1" --arg c "$2" --argjson r "$3" --argjson s "$4" '{name: $n, conclusion: $c, runner_id: $r, steps: [range($s)]}'; }
jobs() { local f=$T/jobs-$1.json; shift; { job linux success 7 9; job homebrew skipped null 0; "$@"; } | jq -s '{jobs: .}' >"$f"; }
nomac() { job "macos (aarch64)" success 8 13; job "macos (x86_64)" cancelled 0 0; }
retry() { # LIBELLÉ ATTENDU [OPTION] ; exécutions sur l'entrée, par < <(…) : derrière un |, un échec ne serait pas compté
    jq -s '{workflow_runs: .}' >"$T/runs.json"; rm -f "$T/rerun"; : >"$T/rerun"
    if PATH="$T/bin:$PATH" GITHUB_REPOSITORY=o/r "$ROOT/scripts/release-retry-macos.sh" ${3:+"$3"} >"$T/out" 2>&1 \
        && [ "$(paste -sd' ' "$T/rerun")" = "$2" ]; then pass "release-retry-macos : $1"; else fail "release-retry-macos : $1 (relancé : $(paste -sd' ' "$T/rerun")) $(cat "$T/out")"; fi
}
broken() { nomac; job "try-linux / linux" failure 9 4; }
compile() { job "macos (x86_64)" failure 8 6; }
stopped() { job "macos (x86_64)" cancelled 8 6; }
jobs 1 nomac; jobs 2 nomac; jobs 3 broken; jobs 4 compile; jobs 5 stopped; jobs 6 true; jobs 7 job "macos (x86_64)" success 8 13
retry "sans machine Mac, relancée, sur chaque branche" "1 2" < <(run 1 main completed failure 2; run 2 develop completed failure 3)
retry "--dry-run ne relance rien" "" --dry-run < <(run 1 main completed failure 2)
grep -q "1 serait relancée" "$T/out" && pass "release-retry-macos : --dry-run dit ce qu'il ferait" || fail "release-retry-macos : --dry-run muet"
retry "publication complète : rien" "" < <(run 7 main completed success 2)
retry "annulée par une personne : rien" "" < <(run 1 main completed cancelled 2)
retry "trop ancienne : rien" "" < <(run 1 main completed failure 30)
retry "un autre échec en plus : rien" "" < <(run 3 main completed failure 2)
retry "la compilation Mac échoue : rien" "" < <(run 4 main completed failure 2)
retry "annulée en pleine compilation : rien" "" < <(run 5 main completed failure 2)
retry "aucune tâche en échec : rien" "" < <(run 6 main completed failure 2)
retry "une publication attend sur la branche : l'autre branche seule" "1" < <(run 9 develop pending "" 0; run 2 develop completed failure 1; run 1 main completed failure 2)
retry "une seule par branche, la plus récente qui s'y prête" "2" < <(run 3 develop completed failure 1; run 2 develop completed failure 3; run 1 develop completed failure 4)
retry "une version suivante a ses archives Mac : rien" "" < <(run 7 develop completed success 1; run 2 develop completed failure 3)
retry "un merge sans publication depuis : relancée quand même" "1" < <(run 6 main completed success 1; run 1 main completed failure 3)

ok() { "$ROOT/scripts/check-pr.sh" "$@" >/dev/null 2>&1 && pass "PR acceptée : $*" || fail "PR refusée : $*"; }
ko() { "$ROOT/scripts/check-pr.sh" "$@" >/dev/null 2>&1 && fail "PR acceptée : $*" || pass "PR refusée : $*"; }
ok "feat(web): search" develop feat/x
ok "fix!: format" develop fix/x
ok "build(deps): bump the cargo group across 1 directory with 3 updates" develop dependabot/cargo/x
ok "Release 1.14.0" main develop
ok "fix: urgent" main hotfix/x
ok "Back to develop" develop main
ko "feat: x" main feat/x
ko "Add search" develop feat/x
ko "feature: x" develop feat/x
ko "feat:x" develop feat/x

printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
