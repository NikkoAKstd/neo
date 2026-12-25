#!/usr/bin/env bash
# Une part des tests de quelques crates, pour les répartir entre plusieurs machines (job `postgres` de ci.yml). Les
# fichiers de tests viennent de `cargo metadata` : un nouveau fichier est pris sans rien déclarer. La première part a aussi
# les tests des sources et de la documentation.
#
# Usage : scripts/test-shard.sh PART TOTAL CRATE...        exemple : scripts/test-shard.sh 1 2 neo-store neo-server
#         scripts/test-shard.sh --list PART TOTAL CRATE...  les fichiers de tests de cette part, sans rien lancer
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
LIST=0
[ "${1:-}" != --list ] || { LIST=1; shift; }
[ $# -ge 3 ] || { sed -n '6,7p' "$0" >&2; exit 2; }
PART=$1 TOTAL=$2
shift 2
{ [ "$PART" -ge 1 ] && [ "$PART" -le "$TOTAL" ]; } || { echo "test-shard: part $PART sur $TOTAL" >&2; exit 2; }

pkgs=()
for c in "$@"; do pkgs+=(-p "$c"); done
# Un même nom dans deux crates ne compte qu'une fois : `--test NOM` lance les deux.
names=$(cargo metadata --no-deps --format-version 1 | jq -r --args '
    .packages[] | select(.name as $n | $ARGS.positional | index($n)) | .targets[] | select(.kind == ["test"]) | .name' "$@" | LC_ALL=C sort -u)
[ -n "$names" ] || { echo "test-shard: aucun fichier de tests dans $*" >&2; exit 1; }
mine=$(awk -v p="$PART" -v t="$TOTAL" 'NR % t == p % t' <<<"$names")
if [ $LIST = 1 ]; then printf '%s\n' "$mine"; exit; fi

args=()
[ "$PART" != 1 ] || args+=(--lib --bins)
while read -r n; do args+=(--test "$n"); done <<<"$mine"
rc=0
cargo test "${pkgs[@]}" --no-fail-fast "${args[@]}" || rc=1
[ "$PART" != 1 ] || cargo test "${pkgs[@]}" --no-fail-fast --doc || rc=1
exit $rc
