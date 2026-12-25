#!/usr/bin/env bash
# Test de scripts/next-version.sh, release-notes.sh, bump-version.sh et check-pr.sh, sans réseau : dépôt git jetable.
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
printf '[workspace.package]\nversion = "1.2.3"\n\n[dependencies]\nfoo = { version = "1.2.3" }\n' >Cargo.toml
printf 'neo-x = { version = "1.2.3", path = "../x" }\n' >crates/a/Cargo.toml
printf '{\n  "version": "1.2.3"\n}\n' | tee editors/vscode/package.json >editors/vscode/package-lock.json
cargo() { :; }; export -f cargo
scripts/bump-version.sh 1.3.0-rc.2 >/dev/null 2>&1
grep -q '^version = "1.3.0-rc.2"' Cargo.toml && grep -q 'foo = { version = "1.2.3" }' Cargo.toml && grep -q '"1.3.0-rc.2", path' crates/a/Cargo.toml && grep -q '"version": "1.3.0"' editors/vscode/package.json &&
    pass "bump : workspace et crates en rc, VS Code sans suffixe" || fail "bump : $(cat Cargo.toml crates/a/Cargo.toml editors/vscode/package.json)"
for bad in "1.2.3" "1.3.0; x" "1.3" "minor" "1.3.0-rc2" ""; do
    scripts/bump-version.sh "$bad" >/dev/null 2>&1 && fail "bump « $bad » accepté" || pass "bump « $bad » refusé"
done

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
