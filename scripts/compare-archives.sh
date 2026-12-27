#!/usr/bin/env bash
# Compare deux archives .tar.gz fichier par fichier et écrit le résultat en Markdown : la part identique, puis chaque
# différence. Mesure la reproductibilité des archives (reproducibility.yml) ; rend 0 même quand elles diffèrent.
#
# Usage : scripts/compare-archives.sh A.tar.gz B.tar.gz
set -euo pipefail
[ $# -eq 2 ] || { echo "usage : scripts/compare-archives.sh A.tar.gz B.tar.gz" >&2; exit 2; }
if command -v sha256sum >/dev/null 2>&1; then SUM() { sha256sum "$@"; }; else SUM() { shasum -a 256 "$@"; }; fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for i in 1 2; do
    [ -f "${!i}" ] || { echo "compare-archives : absent : ${!i}" >&2; exit 2; }
    mkdir "$work/$i"
    tar xzf "${!i}" -C "$work/$i"
    # Le fichier des sommes diffère dès qu'un fichier diffère : il ne compte pas.
    (cd "$work/$i" && find . -type f ! -path ./SHA256SUMS | LC_ALL=C sort | while IFS= read -r f; do
        printf '%s\t%s\t%s\n' "${f#./}" "$(SUM "$f" | cut -d' ' -f1)" "$(wc -c <"$f" | tr -d ' ')"
    done) >"$work/$i.list"
done
whole=no
cmp -s "$1" "$2" && whole=yes
awk -F'\t' -v whole="$whole" '
    NR == FNR { sum[$1] = $2; size[$1] = $3; next }
    { seen[$1] = 1; total++; bytes += $3
      if (!($1 in sum)) { diff[++n] = "| `" $1 "` | only in the second | " $3 " |" }
      else if (sum[$1] == $2) { same++; samebytes += $3 }
      else { diff[++n] = "| `" $1 "` | " size[$1] " | " $3 " |" } }
    END {
      for (f in sum) if (!(f in seen)) { total++; bytes += size[f]; diff[++n] = "| `" f "` | " size[f] " | only in the first |" }
      printf "### Two builds of the same commit\n\n"
      printf "- Archives identical, byte for byte: **%s**\n", whole
      printf "- Identical files: **%d of %d** (%.1f %% of the bytes)\n", same, total, bytes ? 100 * samebytes / bytes : 100
      if (n) { printf "\n| Different file | Bytes, first | Bytes, second |\n|---|---|---|\n"
        for (i = 1; i <= n; i++) print diff[i] }
    }' "$work/1.list" "$work/2.list"
