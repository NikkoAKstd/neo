#!/usr/bin/env bash
# Les tests Rust, en entier ou par parts, pour les répartir entre plusieurs machines (ci.yml). Les fichiers de tests
# viennent de `cargo metadata` : un nouveau fichier est pris sans rien déclarer. La première part a aussi les tests des
# sources et de la documentation. Avec cargo-nextest s'il est installé (bien plus rapide), sinon avec `cargo test`.
#
# Usage : scripts/test-shard.sh PART TOTAL [CRATE...]        exemple : scripts/test-shard.sh 1 2 neo-store neo-server
#         scripts/test-shard.sh --list PART TOTAL [CRATE...]  les fichiers de tests de cette part, sans rien lancer
#         scripts/test-shard.sh --equipped [--list]           les fichiers dont un test se saute s'il lui manque un
#                                                             navigateur, un bureau… : ici, il échoue
# Sans CRATE : tout l'espace de travail.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
usage() { sed -n '6,10p' "$0" >&2; exit 2; }

nextest() { cargo nextest --version >/dev/null 2>&1; }
# Les tests choisis. Le premier argument est le profil de .config/nextest.toml.
run() {
    local profile=$1
    shift
    if nextest; then cargo nextest run --profile "$profile" "$@"; else cargo test --no-fail-fast "$@"; fi
}

if [ "${1:-}" = --equipped ]; then
    # Ceux qui appellent neo_testkit::skip : la liste ne peut pas en oublier un.
    names=$(grep -rl 'neo_testkit::skip' crates/*/tests --include='*.rs' | sed 's|.*/||; s|\.rs$||' | LC_ALL=C sort -u)
    [ "${2:-}" != --list ] || { printf '%s\n' "$names"; exit; }
    [ $# = 1 ] || usage
    args=()
    while read -r n; do args+=(--test "$n"); done <<<"$names"
    export NEO_REQUIRE_ALL_TESTS=1
    run equipped --workspace "${args[@]}"
    exit
fi

LIST=0
[ "${1:-}" != --list ] || { LIST=1; shift; }
[ $# -ge 2 ] || usage
PART=$1 TOTAL=$2
shift 2
{ [ "$PART" -ge 1 ] && [ "$PART" -le "$TOTAL" ]; } || { echo "test-shard: part $PART sur $TOTAL" >&2; exit 2; }

pkgs=(--workspace)
if [ $# -gt 0 ]; then
    pkgs=()
    for c in "$@"; do pkgs+=(-p "$c"); done
fi
# Un même nom dans deux crates ne compte qu'une fois : `--test NOM` lance les deux.
names=$(cargo metadata --no-deps --format-version 1 | jq -r --args '
    .packages[] | select(.name as $n | ($ARGS.positional | length) == 0 or ($ARGS.positional | index($n)))
    | .targets[] | select(.kind == ["test"]) | .name' "$@" | LC_ALL=C sort -u)
[ -n "$names" ] || { echo "test-shard: aucun fichier de tests dans $*" >&2; exit 1; }
mine=$(awk -v p="$PART" -v t="$TOTAL" 'NR % t == p % t' <<<"$names")
if [ $LIST = 1 ]; then printf '%s\n' "$mine"; exit; fi

args=()
[ "$PART" != 1 ] || args+=(--lib --bins)
while read -r n; do args+=(--test "$n"); done <<<"$mine"
rc=0
run ci "${pkgs[@]}" "${args[@]}" || rc=1
# nextest ne lance pas les tests de la documentation.
[ "$PART" != 1 ] || cargo test "${pkgs[@]}" --no-fail-fast --doc || rc=1
exit $rc
