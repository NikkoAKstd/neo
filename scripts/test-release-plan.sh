#!/usr/bin/env bash
# Test de scripts/release-plan.sh et scripts/bump-version.sh, sans réseau : liste de tags fournie, Cargo.toml copié.
set -u
ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
PASS=0 FAIL=0
pass() { PASS=$((PASS + 1)); printf 'ok   %s\n' "$*"; }
fail() { FAIL=$((FAIL + 1)); printf 'FAIL %s\n' "$*"; }
VER=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"/\1/p}' "$ROOT/Cargo.toml" | head -n1)

printf 'abc\trefs/tags/v0.0.1\n' >"$T/old"
out=$("$ROOT/scripts/release-plan.sh" --tags-from "$T/old"); echo "$out" | grep -q "^release=true" && echo "$out" | grep -q "^tag=v$VER" && pass "version sans tag : release" || fail "sans tag : $out"
printf 'abc\trefs/tags/v%s\n' "$VER" >"$T/has"
out=$("$ROOT/scripts/release-plan.sh" --tags-from "$T/has"); echo "$out" | grep -q "^release=false" && pass "tag existant : pas de release" || fail "tag existant : $out"
printf 'abc\trefs/tags/v%s^{}\n' "$VER" >"$T/peeled"
out=$("$ROOT/scripts/release-plan.sh" --tags-from "$T/peeled"); echo "$out" | grep -q "^release=false" && pass "tag annoté (^{}) reconnu" || fail "annoté : $out"
printf 'abc\trefs/tags/v%s0\nabc\trefs/tags/xv%s\n' "$VER" "$VER" >"$T/near"
out=$("$ROOT/scripts/release-plan.sh" --tags-from "$T/near"); echo "$out" | grep -q "^release=true" && pass "tags voisins (v${VER}0, xv$VER) ne comptent pas" || fail "voisins : $out"

# Cargo.toml illisible : refus. Le script lit celui de son dossier parent : copie de l'arbre minimal.
mkdir -p "$T/r/scripts"; cp "$ROOT/scripts/release-plan.sh" "$T/r/scripts/"
printf '[workspace.package]\nversion = "1.0; rm -rf"\n' >"$T/r/Cargo.toml"
"$T/r/scripts/release-plan.sh" --tags-from "$T/old" >/dev/null 2>&1; [ $? -eq 1 ] && pass "version étrange : refus" || fail "version étrange acceptée"
printf '[workspace.package]\nname = "x"\n' >"$T/r/Cargo.toml"
"$T/r/scripts/release-plan.sh" --tags-from "$T/old" >/dev/null 2>&1; [ $? -eq 1 ] && pass "version absente : refus" || fail "version absente acceptée"

# bump-version sur une copie (Cargo.toml seul ; cargo update sans effet ici : pas de Cargo.lock).
cp "$ROOT/scripts/bump-version.sh" "$T/r/scripts/"
printf '[workspace.package]\nversion = "1.2.3"\n\n[dependencies]\nfoo = { version = "1.2.3" }\n' >"$T/r/Cargo.toml"
(cd "$T/r" && PATH="$T/nocargo:$PATH" scripts/bump-version.sh minor >/dev/null 2>&1); grep -q '^version = "1.3.0"' "$T/r/Cargo.toml" && grep -q 'foo = { version = "1.2.3" }' "$T/r/Cargo.toml" && pass "bump minor : seule la version du workspace change" || fail "bump : $(cat "$T/r/Cargo.toml")"
(cd "$T/r" && scripts/bump-version.sh 1.3.0 >/dev/null 2>&1); [ $? -ne 0 ] && pass "bump vers la même version refusé" || fail "même version acceptée"
(cd "$T/r" && scripts/bump-version.sh "1.3.0; x" >/dev/null 2>&1); [ $? -ne 0 ] && pass "bump : valeur étrange refusée" || fail "valeur étrange acceptée"

printf '\n%d ok, %d échec(s)\n' "$PASS" "$FAIL"
[ "$FAIL" -eq 0 ]
