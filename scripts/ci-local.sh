#!/usr/bin/env bash
# Les vérifications de .github/workflows/ci.yml, EN LOCAL (les crédits GitHub Actions sont réservés aux releases).
#
# Usage : scripts/ci-local.sh [--only ETAPE]... [--skip ETAPE]... [--full] [--keep-going]
#   étapes : fmt clippy test web vscode shell supply deny audit privileged
#   par défaut : fmt clippy test web vscode shell supply ; --full ajoute deny audit (si les outils sont là) et privileged (Linux,
#   cgroup v2 délégué, root ou sudo : le banc d'isolation)
#   --keep-going : continue après un échec et résume (sinon s'arrête au premier)
#
# Moins de disque (les binaires de test sont des dizaines) : pas de debug ni d'incrémental, comme le CI.
set -uo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$ROOT"
export CARGO_TERM_COLOR=${CARGO_TERM_COLOR:-always} CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0

ALL="fmt clippy test web vscode shell supply deny audit privileged"
ONLY=() SKIP=() FULL=0 KEEP=0
while [ $# -gt 0 ]; do
    case $1 in
        --only) ONLY+=("${2:?--only demande une étape}"); shift 2 ;;
        --skip) SKIP+=("${2:?--skip demande une étape}"); shift 2 ;;
        --full) FULL=1; shift ;;
        --keep-going) KEEP=1; shift ;;
        -h | --help) sed -n '2,/^set -uo/p' "${BASH_SOURCE[0]}" | sed '$d' | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "ci-local: argument inconnu : $1" >&2; exit 2 ;;
    esac
done
for s in ${ONLY[@]+"${ONLY[@]}"} ${SKIP[@]+"${SKIP[@]}"}; do
    case " $ALL " in *" $s "*) ;; *) echo "ci-local: étape inconnue : $s ($ALL)" >&2; exit 2 ;; esac
done

wanted() {
    local s=$1 x
    if [ ${#ONLY[@]} -gt 0 ]; then
        for x in "${ONLY[@]}"; do [ "$x" = "$s" ] && return 0; done
        return 1
    fi
    for x in ${SKIP[@]+"${SKIP[@]}"}; do [ "$x" = "$s" ] && return 1; done
    case $s in deny | audit | privileged) [ "$FULL" = 1 ] ;; *) return 0 ;; esac
}

step_fmt() { cargo fmt --check; }
step_clippy() { cargo clippy --workspace --all-targets -- -D warnings; }
step_test() { scripts/test-shard.sh 1 1; }
step_web() {
    (cd web && npm ci --no-audit --no-fund && npm run typecheck && npm test && npm run build) &&
        node scripts/screenshots/capture.mjs --check && node scripts/check-doc-links.mjs
}
# L'extension (editors/vscode) ; dans un vrai VS Code : test/vscode/run.mjs, à la main.
step_vscode() { (cd editors/vscode && npm ci --no-audit --no-fund && npm test); }
# Les tests des scripts de déploiement (sans réseau, sans root : faux sudo, faux GitHub…).
step_shell() {
    local rc=0 t
    echo "-- scripts/brand/build.mjs --check"
    node scripts/brand/build.mjs --check || rc=1
    for t in scripts/test-get.sh scripts/test-homebrew-formula.sh scripts/test-helm-chart.sh scripts/test-versions.sh scripts/test-ci-green.sh scripts/test-cli-wrapper.sh scripts/test-install-dry-run.sh scripts/test-migrate-from-hermes.sh scripts/test-diagnose-dns.sh scripts/test-build-on-vps-dry-run.sh scripts/test-sandbox-front.py; do
        [ -x "$t" ] || continue
        echo "-- $t"
        "$t" || rc=1
    done
    return $rc
}
# Paquets npm livrés et nomenclature des releases (docs/contributing/supply-chain.md) ; `npm audit` demande le réseau.
step_supply() { node --test scripts/supply-chain.test.mjs scripts/trials/trials.test.mjs scripts/connectors.test.mjs scripts/security-tests.test.mjs scripts/load/compare.test.mjs && node scripts/load/doc.mjs --check && node scripts/check-npm.mjs && node scripts/security-tests.mjs --check; }
step_deny() { command -v cargo-deny >/dev/null 2>&1 && cargo deny check || { echo "cargo-deny absent (cargo install cargo-deny) : étape sautée"; return 0; }; }
step_audit() { command -v cargo-audit >/dev/null 2>&1 && cargo audit || { echo "cargo-audit absent (cargo install cargo-audit) : étape sautée"; return 0; }; }
step_privileged() { [ "$(uname -s)" = Linux ] && scripts/linux-test.sh --privileged || { echo "Linux seulement : étape sautée"; return 0; }; }

FAILED=() RAN=()
for s in $ALL; do
    wanted "$s" || continue
    printf '\n\033[1m== %s ==\033[0m\n' "$s"
    if "step_$s"; then RAN+=("ok   $s"); else
        RAN+=("FAIL $s"); FAILED+=("$s")
        [ "$KEEP" = 1 ] || break
    fi
done
printf '\n'
printf '%s\n' "${RAN[@]}"
[ ${#FAILED[@]} -eq 0 ]
