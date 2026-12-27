#!/usr/bin/env bash
# Test de scripts/homebrew-formula.sh, sans réseau ni Homebrew.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
PASS=0 FAIL=0
check() { local name=$1; shift; if "$@" >/dev/null 2>&1; then PASS=$((PASS + 1)); echo "ok   $name"; else FAIL=$((FAIL + 1)); echo "FAIL $name"; fi; }
not() { ! "$@"; }
A=$(printf 'a%.0s' {1..64}) B=$(printf 'b%.0s' {1..64})
echo "$A  neo-v1.2.0-aarch64-macos.tar.gz" >"$T/neo-v1.2.0-aarch64-macos.tar.gz.sha256"
echo "$B  neo-v1.2.0-x86_64-macos.tar.gz" >"$T/neo-v1.2.0-x86_64-macos.tar.gz.sha256"
F=$T/neo.rb
"$ROOT/scripts/homebrew-formula.sh" v1.2.0 "$T" >"$F"
check "somme arm64 sous on_arm" grep -A2 'on_arm' "$F"
check "les deux sommes" bash -c "grep -q $A '$F' && grep -q $B '$F'"
check "version sans v" grep -qF 'version "1.2.0"' "$F"
# shellcheck disable=SC2016 # le texte littéral attendu dans la formule
check "NEO_WEB_DIR reste prioritaire" grep -qF '"\${NEO_WEB_DIR:-#{opt_pkgshare}/web}"' "$F"
! command -v ruby >/dev/null || check "Ruby valide" ruby -c "$F"
check "préversion refusée" not "$ROOT/scripts/homebrew-formula.sh" v1.2.0-rc.1 "$T"
for a in aarch64 x86_64; do echo "$A  x" >"$T/neo-v1.3.0-rc.1-$a-macos.tar.gz.sha256"; done
check "préversion permise aux essais seulement" env NEO_FORMULA_PRERELEASE=1 "$ROOT/scripts/homebrew-formula.sh" v1.3.0-rc.1 "$T"
check "somme absente refusée" not "$ROOT/scripts/homebrew-formula.sh" v1.3.0 "$T"
printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
