#!/usr/bin/env bash
# Lance des tests cargo avec une sortie minimale : une ligne de bilan, plus les seuls tests en échec (et leur message).
# Usage : scripts/t.sh -p neo-store [--test nom] [filtre]   (mêmes arguments que `cargo test`)
#         scripts/t.sh --lint -p neo-core                    (clippy en plus, avertissements seuls)
set -u
export CARGO_PROFILE_DEV_DEBUG=${CARGO_PROFILE_DEV_DEBUG:-0} CARGO_INCREMENTAL=${CARGO_INCREMENTAL:-0}
cd "$(dirname "$0")/.."
if [ "${1:-}" = "--lint" ]; then
    shift
    out=$(cargo clippy -q "$@" --all-targets 2>&1) || true
    printf '%s\n' "$out" | grep -E '^(warning|error)' | sort | uniq -c | head -15
    echo "lint: terminé"
    exit 0
fi
out=$(cargo test -q "$@" 2>&1); code=$?
printf '%s\n' "$out" | grep -E '^error(\[|:)' -A6 | head -40
ok=$(printf '%s\n' "$out" | grep -E '^test result: ok' | sed -E 's/.* ([0-9]+) passed.*/\1/' | paste -sd+ | bc 2>/dev/null)
ko=$(printf '%s\n' "$out" | grep -E '^test result: FAILED' | wc -l)
printf '%s\n' "$out" | grep -E '^---- .* stdout ----' -A4 | grep -vE '^(stack backtrace|note:|--$)' | head -40
echo "tests: ${ok:-0} ok, ${ko} binaire(s) en échec (code $code)"
exit $code
