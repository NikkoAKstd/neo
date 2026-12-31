#!/usr/bin/env bash
# Runs `cargo test --locked` in a Linux container, with the repository mounted
# read-only. The Linux-only tests of the tool daemon (openat2 confinement,
# end-to-end daemon) only run there.
#
# Usage:
#   scripts/linux-test.sh                      # cargo test --locked --workspace
#   scripts/linux-test.sh -p neo-tools      # any cargo test arguments
#   PLATFORM=linux/amd64 scripts/linux-test.sh # production arch (x86_64); needs
#                                              # the amd64 rust image, emulated
#                                              # on an arm64 host (slow)
#   scripts/linux-test.sh --privileged         # the tests that need root or a
#                                              # delegated cgroup, #[ignore]d
#                                              # elsewhere: confinement of
#                                              # shell_exec, execute_code and
#                                              # the MCP daemon, end-to-end
#                                              # test (real daemon)
#   scripts/linux-test.sh --privileged [args]  # `cargo test [args]` first
#
# --privileged is a local test-harness flag, never a deployment setting: the
# container runs privileged with its own cgroup namespace so the tests can
# create cgroup v2 sub-cgroups. The container's processes move into a
# `harness` child so its cgroup can enable `memory pids cpu` for its children
# (the "no internal processes" rule); the shell_limits tests then move into a
# cgroup of their own and set it up as the daemon does its delegated cgroup.
#
# Default platform: the host's own (fast, native). Nothing here depends on the
# architecture (rustix wrappers, no raw syscall numbers).
#
# The build cache and the cargo registry live in docker volumes, never in the
# repository's `target/` used by the host build. The container runs as root;
# tests that need a non-root uid say so.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=${IMAGE:-rust:1.94.1}
PLATFORM=${PLATFORM:-}

privileged=false
if [ "${1:-}" = "--privileged" ]; then
    privileged=true
    shift
fi

if ! docker info >/dev/null 2>&1; then
    echo "linux-test.sh: the docker daemon is not reachable" >&2
    exit 2
fi

plat_args=()
suffix=native
if [ -n "$PLATFORM" ]; then
    plat_args=(--platform "$PLATFORM")
    suffix=${PLATFORM//\//-}
fi

if [ $# -eq 0 ] && ! $privileged; then
    set -- --workspace
fi

common=(
    -v "$ROOT":/src:ro
    -v "neo-cargo-registry-$suffix":/usr/local/cargo/registry
    -v "neo-target-$suffix":/target
    -e CARGO_TARGET_DIR=/target
    -e CARGO_TERM_COLOR=never
    -w /src
)
# Settings that keep the build small (CI sets them: the integration test binaries fill a runner disk otherwise).
# NEO_REQUIRE_ALL_TESTS: a test that lacks something fails instead of skipping itself (second step only, below).
for v in CARGO_PROFILE_DEV_DEBUG CARGO_PROFILE_TEST_DEBUG CARGO_INCREMENTAL NEO_REQUIRE_ALL_TESTS; do
    if [ -n "${!v:-}" ]; then
        common+=(-e "$v=${!v}")
    fi
done

if ! $privileged; then
    # (the `+` form keeps macOS bash 3.2 happy with an empty array under `set -u`)
    exec docker run --rm ${plat_args[@]+"${plat_args[@]}"} "${common[@]}" \
        "$IMAGE" \
        cargo test --locked "$@"
fi

# Privileged: move every process of the container into `harness`, enable the
# controllers for the children of the container's cgroup, run the tests asked
# for, then the #[ignore]d confinement tests of shell_exec and execute_code
# (python3 comes with the rust image) and the end-to-end test of
# the tools (server + real neo-toolrunner, crates/server/tests/e2e_tools.rs).
exec docker run --rm ${plat_args[@]+"${plat_args[@]}"} "${common[@]}" \
    --privileged --cgroupns=private \
    "$IMAGE" \
    sh -c '
        set -e
        cg=/sys/fs/cgroup
        mkdir -p $cg/harness
        # (the `cat` listed itself and is gone by now: ignore what vanished)
        for p in $(cat $cg/cgroup.procs); do
            echo "$p" 2>/dev/null > $cg/harness/cgroup.procs || true
        done
        echo "+memory +pids +cpu" > $cg/cgroup.subtree_control
        # Every step runs, and the failures are reported together at the end (a failing first step must not hide
        # what the next ones would show).
        rc=0
        # Without NEO_REQUIRE_ALL_TESTS: this image has no desktop and no OCR, the `equipped` job of the CI does.
        if [ $# -gt 0 ]; then
            env -u NEO_REQUIRE_ALL_TESTS cargo test --locked --no-fail-fast "$@" || rc=1
        fi
        # One command, on the workspace: with `-p`, the features differ and neo-server is compiled again.
        # `browser` needs a Chromium, which the image lacks. Without the network, that test says SKIP; with
        # NEO_REQUIRE_ALL_TESTS set (CI), it fails.
        if ! command -v chromium >/dev/null; then
            { apt-get update -qq && apt-get install -y -qq --no-install-recommends chromium; } >/dev/null 2>&1 ||
                echo "linux-test.sh: chromium could not be installed" >&2
        fi
        cargo test --locked --no-fail-fast --workspace \
            --test shell_limits --test execute_code --test browser --test mcp_daemon --test e2e_tools \
            --test daemon_server --test share \
            -- --ignored || rc=1
        exit $rc
    ' sh "$@"
