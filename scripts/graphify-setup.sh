#!/usr/bin/env bash
# Installe graphify (si absent) et construit le graphe de code dans graphify-out/ (AST seul, sans LLM, ~20 s).
# Idempotent et sans échec bloquant : lancé au démarrage des sessions Claude Code (.claude/settings.json).
cd "$(dirname "$0")/.." || exit 0
command -v graphify >/dev/null 2>&1 || pip install -q graphifyy >/dev/null 2>&1 || exit 0
[ -d .git ] && graphify hook install >/dev/null 2>&1
[ -f graphify-out/graph.json ] || graphify update . >/dev/null 2>&1
exit 0
