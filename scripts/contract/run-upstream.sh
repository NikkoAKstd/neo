#!/usr/bin/env bash
# Record the reference traffic of the Python hermes server (upstream v0.23.1).
#
# Starts a fake OpenAI-compatible LLM (fake_llm.py) and the headless upstream
# backend (`hermes serve`, the backend the desktop app spawns; no web UI build)
# on 127.0.0.1 with a throwaway HERMES_HOME and a throwaway password provider
# (HERMES_DASHBOARD_BASIC_AUTH_*), runs record.py, then tears everything down
# (trap: also on failure/interrupt). Never touches ~/.hermes or upstream/.
#
# Launch command taken from upstream docs/source (hermes_cli/subcommands/
# dashboard.py, website/docs/user-guide/features/web-dashboard.md):
#   hermes serve --host 127.0.0.1 --port N
# The auth gate only engages on a non-loopback bind or a non-loopback
# dashboard.public_url (hermes_cli/web_server_boundary.py), so
# HERMES_DASHBOARD_PUBLIC_URL=http://hermes.test:N turns it on while the
# socket stays on 127.0.0.1 (the native PKCE flow needs the gate).
#
# Python env (outside the repo, idempotent): WORK/upstream-venv (python 3.14: the
# core dependencies of pyproject.toml are only declared for >=3.14), installed
# from a copy of upstream/hermes-agent in WORK/hermes-src (upstream/ stays
# untouched) with `uv sync --frozen --extra web` (the committed uv.lock), plus
# `websockets` for record.py. `--extra mcp` (mcp==2.3.0, pinned by the lock) is
# needed by the MCP scenarios (upstream's MCP client). WORK defaults to $TMPDIR/hermes-contract-work.
#
# Usage: scripts/contract/run-upstream.sh   (env: WORK, RECORD_ONLY=a,b)
#
# Known quirk (undiagnosed): with RECORD_ONLY, the first LLM turn
# after a cold upstream start failed 2 runs out of 2 when tool_turn came first
# (provider "truncated" retry loop). In the default order (after
# session_create_prompt_stream) it works: use
# RECORD_ONLY=session_create_prompt_stream,tool_turn,... (then `git checkout`
# that file) or the full run.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
WORK="${WORK:-${TMPDIR:-/tmp}/hermes-contract-work}"
WORK="${WORK//\/\///}"  # macOS TMPDIR ends with '/': no '//' in the paths the server reports back
WORK="${WORK%/}"
VENV="$WORK/upstream-venv"
SRC="$WORK/hermes-src"
PIDS=()
HOME_DIR=""

# Job control: every background job below becomes the leader of its own process
# group (PGID == PID; portable, macOS has no setsid). The cleanup signals the
# whole GROUP, so grandchildren (e.g. the workers `hermes serve` forks) cannot
# survive the script.
set -m

cleanup() {
  trap - EXIT INT TERM
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill -TERM -- "-$pid" 2>/dev/null || true; done
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do wait "$pid" 2>/dev/null || true; done
  for pid in ${PIDS[@]+"${PIDS[@]}"}; do kill -KILL -- "-$pid" 2>/dev/null || true; done  # stragglers of the group
  [ -n "$HOME_DIR" ] && rm -rf "$HOME_DIR"
}
trap cleanup EXIT INT TERM

mkdir -p "$WORK"

if [ ! -x "$VENV/bin/hermes" ] || [ ! -x "$VENV/bin/python" ] || ! "$VENV/bin/python" -c 'import mcp' 2>/dev/null; then
  echo "== preparing the upstream python environment in $WORK"
  rm -rf "$SRC"
  mkdir -p "$SRC"
  rsync -a --exclude '/.git' --exclude node_modules --exclude /web --exclude /ui-tui \
    --exclude /website --exclude /apps "$ROOT/upstream/hermes-agent/" "$SRC/"
  (cd "$SRC" && UV_PROJECT_ENVIRONMENT="$VENV" uv sync --frozen --extra web --extra mcp --python 3.14)
  uv pip install --python "$VENV/bin/python" websockets
fi

free_port() { "$VENV/bin/python" -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
LLM_PORT="$(free_port)"
PORT="$(free_port)"
MCP_PORT="$(free_port)"
DEAD_PORT="$(free_port)"  # nobody listens here: the `deadhttp` MCP server is down
HOME_DIR="$(mktemp -d "$WORK/home.XXXXXX")"
mkdir -p "$HOME_DIR/run" "$HOME_DIR/cwd" "$HOME_DIR/user-home"
printf 'hello from the recorded file\n' > "$HOME_DIR/cwd/notes.txt"  # target of the read-only tool scenario
# MCP seeds: two skills (one in a category), two memory entries, MCP servers
# (`fake` stdio, `fakehttp` on the fake HTTP server, `broken` and `deadhttp`
# for the failure cases). Fake values only.
mkdir -p "$HOME_DIR/skills/demo" "$HOME_DIR/skills/research/notes-skill" "$HOME_DIR/memories"
cat > "$HOME_DIR/skills/demo/SKILL.md" <<'EOF'
---
name: demo
description: A demo skill used by the contract recordings.
tags: [demo, recorded]
---
# Demo

Say hello and mention the recorded contract.
EOF
cat > "$HOME_DIR/skills/research/notes-skill/SKILL.md" <<'EOF'
---
description: Take notes during research.
---
# Notes skill

Keep short notes.
EOF
printf 'Seed memory entry one\n§\nSeed memory entry two' > "$HOME_DIR/memories/MEMORY.md"
touch "$HOME_DIR/.no-bundled-skills"  # upstream's marker: only its few essential skills are synced, not the ~45 bundled ones
cp "$ROOT/scripts/contract/fake_mcp.py" "$HOME_DIR/fake_mcp.py"  # a path under the scrubbed temp dir
printf 'FAKE_TOKEN=fake-token-value\n' > "$HOME_DIR/.env"
cat > "$HOME_DIR/config.yaml" <<EOF
model:
  default: fake-model
  provider: custom
  base_url: http://127.0.0.1:$LLM_PORT/v1
  api_key: fake-key
mcp_servers:
  fake:
    command: $VENV/bin/python
    args: ["$HOME_DIR/fake_mcp.py", "--stdio"]
    env:
      FAKE_SECRET: fake-secret-value
  fakehttp:
    url: http://127.0.0.1:$MCP_PORT/mcp
    headers:
      Authorization: "Bearer \${FAKE_TOKEN}"
  broken:
    command: /nonexistent/mcp-server
  deadhttp:
    url: http://127.0.0.1:$DEAD_PORT/mcp
EOF

# Throwaway credentials, generated per run, never real secrets.
PW="$("$VENV/bin/python" -c 'import secrets; print(secrets.token_urlsafe(18))')"
SECRET="$("$VENV/bin/python" -c 'import secrets; print(secrets.token_hex(24))')"

"$VENV/bin/python" "$ROOT/scripts/contract/fake_llm.py" "$LLM_PORT" >"$WORK/fake_llm.log" 2>&1 &
PIDS+=("$!")
"$VENV/bin/python" "$ROOT/scripts/contract/fake_mcp.py" --http "$MCP_PORT" >"$WORK/fake_mcp.log" 2>&1 &
PIDS+=("$!")

# Nothing may leave the machine: a dead proxy for everything but loopback.
# Runs from an empty temp cwd and with a fake $HOME: no repository path, user name
# or local credential file (e.g. ~/.claude) reaches the server or the recordings.
cd "$HOME_DIR/cwd"
HOME="$HOME_DIR/user-home" HERMES_HOME="$HOME_DIR" HERMES_RUNTIME_DIR="$HOME_DIR/run" \
HERMES_DASHBOARD_PUBLIC_URL="http://hermes.test:$PORT" \
HERMES_DASHBOARD_BASIC_AUTH_USERNAME=recorder \
HERMES_DASHBOARD_BASIC_AUTH_PASSWORD="$PW" \
HERMES_DASHBOARD_BASIC_AUTH_SECRET="$SECRET" \
HTTP_PROXY=http://127.0.0.1:9 HTTPS_PROXY=http://127.0.0.1:9 ALL_PROXY=http://127.0.0.1:9 \
NO_PROXY=127.0.0.1,localhost,hermes.test \
  "$VENV/bin/hermes" serve --host 127.0.0.1 --port "$PORT" >"$WORK/upstream.log" 2>&1 &
PIDS+=("$!")

echo "== waiting for upstream on :$PORT"
for _ in $(seq 1 120); do
  if curl -fs "http://127.0.0.1:$PORT/api/status" >/dev/null 2>&1; then break; fi
  kill -0 "${PIDS[1]}" 2>/dev/null || { echo "upstream died; see $WORK/upstream.log" >&2; exit 1; }
  sleep 1
done
curl -fs "http://127.0.0.1:$PORT/api/status" >/dev/null || { echo "upstream not ready" >&2; exit 1; }
curl -fs "http://127.0.0.1:$LLM_PORT/v1/models" >/dev/null || { echo "fake llm not ready" >&2; exit 1; }

RECORD_LLM_BASE="http://127.0.0.1:$LLM_PORT" RECORD_HOME="$HOME_DIR" \
RECORD_BASE="http://127.0.0.1:$PORT" RECORD_USER=recorder RECORD_PASSWORD="$PW" \
RECORD_OUT="$ROOT/tests/contract/recorded" RECORD_SCRUB_PATHS="$(cd "$HOME_DIR" && pwd -P):$HOME_DIR:$WORK" \
  "$VENV/bin/python" "$ROOT/scripts/contract/record.py"
