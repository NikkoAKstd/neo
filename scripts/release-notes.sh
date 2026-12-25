#!/usr/bin/env bash
# Notes d'une version, en Markdown : les titres des commits depuis TAG, rangés par type.
# Usage : scripts/release-notes.sh TAG [REF]   (REF : HEAD par défaut)
set -euo pipefail
FROM=${1:?usage : scripts/release-notes.sh TAG [REF]}
git log --no-merges --reverse --format='%s' "$FROM..${2:-HEAD}" | LC_ALL=C awk '
    function add(k, line) { if (!(k in text)) text[k] = ""; text[k] = text[k] "- " line "\n" }
    {
        s = $0; type = ""; scope = ""; bang = 0
        if (match(s, /^[a-z]+(\([^)]*\))?!?: /)) {
            head = substr(s, 1, RLENGTH - 2); s = substr(s, RLENGTH + 1)
            bang = head ~ /!$/
            type = head; sub(/[(!].*$/, "", type)
            if (match(head, /\([^)]*\)/)) scope = substr(head, RSTART + 1, RLENGTH - 2)
        }
        if (type == "release") next
        gsub(/@[A-Za-z0-9_\/.-]+/, "`&`", s) # `@types/node` est un paquet, pas un compte GitHub à prévenir
        line = (scope != "" && scope !~ /^deps/) ? "**" scope "**: " s : s
        if (bang) add("0", line)
        else if (type == "feat") add("1", line)
        else if (type == "security") add("2", line)
        else if (type == "fix" || type == "revert") add("3", line)
        else if (type == "perf") add("4", line)
        else if (scope ~ /^deps/) add("6", line)
        else add("5", line)
    }
    END {
        n = split("Breaking changes|New|Security|Fixed|Faster|Also|Dependencies", title, "|")
        for (i = 0; i < n; i++) if (i "" in text) printf "## %s\n\n%s\n", title[i + 1], text[i ""]
    }'
