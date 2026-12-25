# Checks and releases

The same checks run on your machine and on GitHub.

| What | When | Where |
|---|---|---|
| `scripts/ci-local.sh` | before each pull request | your machine |
| `ci.yml` | on each pull request and each merge on `main` | GitHub |
| `release.yml` | on each merge on `main`: publishes if the version is new | GitHub |
| `site.yml` | on each merge that touches the documentation: publishes the site | GitHub |
| `nightly.yml`, `docker.yml` | by hand (*Actions › Run workflow*) | GitHub |

## Checking locally

```bash
scripts/ci-local.sh                     # fmt, clippy, test, web, vscode, shell
scripts/ci-local.sh --full              # adds deny, audit and the Linux isolation bench
scripts/ci-local.sh --only web          # a single step
scripts/ci-local.sh --keep-going        # goes to the end and sums up the failures
```

| Step | What it checks |
|---|---|
| `fmt`, `clippy` | Rust style and warnings |
| `test` | all the Rust tests, on SQLite |
| `web` | types, tests and build of the interface; consistency of the screenshots; links, translations and vocabulary of the documentation |
| `vscode` | the VS Code extension |
| `shell` | the installation scripts, without network or root |
| `deny`, `audit` | licenses and vulnerabilities (skipped if `cargo-deny` or `cargo-audit` is missing) |
| `privileged` | confinement of the tools daemon (Linux, cgroup v2) |

You need the version of Rust in `rust-toolchain.toml` and Node 22. `target/` can exceed 50 GB: see [`CLAUDE.md`](../../CLAUDE.md).

Tests of the database on PostgreSQL:

```bash
NEO_TEST_POSTGRES_URL='postgres://neo:neo@127.0.0.1:5432/neo?sslmode=disable' \
  cargo test -p neo-store -p neo-server
```

## Publishing a release

1. In the pull request, change the version:

   ```bash
   scripts/bump-version.sh patch        # or minor, major, X.Y.Z
   scripts/ci-local.sh
   ```

   This is also the time to refresh what neo knows about the models, with `scripts/model-table/gen_efforts.py` (effort levels), `gen_vision.py` (models without vision) and `gen_prices.py` (prices): the server never fetches them by itself.

2. Merge. `release.yml` reads the version in `Cargo.toml`. If the `vX.Y.Z` tag does not exist, it builds and publishes the release.

A release contains the Linux x86_64 archive, the macOS archives (Apple Silicon and Intel), `get.sh` and the checksums. A pull request that does not change the version publishes nothing.

By hand, from your machine: `scripts/release.sh vX.Y.Z` checks, creates the tag and pushes it; the same workflow publishes.

The Docker image is **not** built by a release: run `docker.yml` by hand.

## Building an archive yourself

```bash
scripts/package-release.sh              # Linux x86_64
scripts/package-release-macos.sh        # macOS
```

Compiling directly on the server: `deploy/build-on-vps.sh`, to run as root on that server. The script documents its options at the top of the file; the dry run is `--dry-run`. How to use it: [Linux server](../installation/vps-linux.md).

## The documentation site

`site/` turns `docs/` into a website, in English and in French. `site.yml` builds it and publishes it on GitHub Pages. Trying it locally: [`site/README.md`](../../site/README.md).

## Useful files

| File | Role |
|---|---|
| `scripts/ci-local.sh` | all the checks |
| `scripts/check-doc-links.mjs` | links, anchors, translations and vocabulary of the documentation |
| `scripts/screenshots/capture.mjs --check` | consistency of the screenshots |
| `scripts/bump-version.sh`, `scripts/release.sh`, `scripts/release-plan.sh` | version and publishing |
| `deploy/get.sh`, `deploy/install.sh` | installation and update |
