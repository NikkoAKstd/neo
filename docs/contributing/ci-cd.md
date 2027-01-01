# Checks and releases

The same checks run on your machine and on GitHub.

| What | When | Where |
|---|---|---|
| `scripts/ci-local.sh` | before each pull request | your machine |
| `ci.yml` | on each pull request and each merge on `develop` or `main` | GitHub |
| `pull-request.yml` | on each pull request: checks its title and target branch | GitHub |
| `release.yml` | stable version on each merge to `main`; release candidate from `develop` on demand | GitHub |
| `release-retry.yml` | every hour and by hand: runs a release again when GitHub had no Mac for it | GitHub |
| `site.yml` | on each merge on `main` that touches the documentation: publishes the site | GitHub |
| `security.yml` | every Monday and by hand: [all the security tests](security-tests.md), on their own; `ci.yml` runs them with the other tests | GitHub |
| `attest-files.yml`, `attest-image.yml` | called by a release: [sign and check](supply-chain.md) what it publishes | GitHub |
| `reproducibility.yml` | every month and by hand: builds the same commit twice and compares | GitHub |
| `trials.yml` | after each version, called by `release.yml`, and by hand: [installs and uses the published files](real-conditions.md) | GitHub |
| `connectors.yml` | every Wednesday and by hand: [neo with the real Slack, Teams and a real model](connector-tests.md), if test accounts are set | GitHub |
| `nightly.yml` | every night and by hand: endurance, memory and load | GitHub |
| `docker.yml` | by hand (*Actions › Run workflow*) | GitHub |

## Checking locally

```bash
scripts/ci-local.sh                     # fmt, clippy, test, web, vscode, shell, supply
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
| `supply` | licences and known flaws of the npm packages, list of components of the releases, matrix of the security tests |
| `deny`, `audit` | licenses and vulnerabilities (skipped if `cargo-deny` or `cargo-audit` is missing) |
| `privileged` | confinement of the tools daemon (Linux, cgroup v2), with the tests that need root |

On GitHub, `ci.yml` also checks the code specific to macOS, from Linux (`macos` job), and runs the tests of the database and the server on PostgreSQL. All the Rust tests, and those on PostgreSQL, are each shared between two machines (`scripts/test-shard.sh`); the `test` and `postgres` checks sum them up.

A test that lacks something on your machine (a browser, `Xvfb` and `xterm`, `tesseract`, user namespaces) prints `SKIP` and passes. The CI installs what they need and runs them again with `scripts/test-shard.sh --equipped`, where such a test fails instead. In a new test, use `neo_testkit::skip`: its file is then taken by itself.

`cargo test --workspace` runs all the tests. With [cargo-nextest](https://nexte.st) installed, `scripts/ci-local.sh` uses it, as the CI does: the files run together instead of one after the other, about twice as fast. A failing test is never tried again by itself.

**The same content is not tested twice.** When a CI run has already passed on exactly the same files, usually the one of the pull request that was just merged, the CI reuses its result: the *Summary* of the run names the earlier one, and the checks appear as skipped. Known flaws and licences (`deny`, `audit`, `supply-chain`) are always checked again, because they change without the code changing. A result can be reused for 7 days. In doubt, everything runs. To run everything anyway: *Actions › CI › Run workflow*.

On GitHub, the `security` check compiles nothing: it reads in the reports of the tests what became of each [security test](security-tests.md). One that is missing or skipped itself counts as a failure.

You need the version of Rust in `rust-toolchain.toml` and Node 22. `target/` can exceed 50 GB: see [`CLAUDE.md`](../../CLAUDE.md).

Tests of the database on PostgreSQL:

```bash
NEO_TEST_POSTGRES_URL='postgres://neo:neo@127.0.0.1:5432/neo?sslmode=disable' \
  cargo test -p neo-store -p neo-server
```

## Branches and versions

```
feat/…, fix/…  ──squash──▶  develop  ──merge commit──▶  main
                            v1.14.0-rc.1, rc.2…         v1.14.0
```

- **`develop`** receives every pull request. A merge publishes nothing. A **release candidate** is published on demand, at the end of each phase of the plan: *Actions › Release › Run workflow*, on `develop`, with `prerelease` ticked (nothing is published when only documentation, tests or checks changed since the previous one).
- **`main`** is what people install. Merging `develop` into it publishes the **stable version**.

Nobody writes a version number. `scripts/next-version.sh` works it out from the titles of the commits since the last stable version; the strongest one wins:

| Title | Version |
|---|---|
| `feat!: …`, or `BREAKING CHANGE: …` in the message | major: 2.0.0 |
| `feat: …` | minor: 1.14.0 |
| `fix`, `perf`, `refactor`, `security`, `revert`, `build` | patch: 1.13.1 |
| `docs`, `test`, `ci`, `chore`, `style` | nothing is published |

The number after `-rc.` goes up by itself, and starts again at 1 when the version it prepares changes. `neo update` never offers a release candidate. To try one:

```bash
neo update --tag v1.14.0-rc.1
```

The next stable version is then offered as usual.

The number is written in a commit that only the tag carries: on the branches, `Cargo.toml` keeps an older one. That commit also sets `release = true` there, and only then do the programs show the number as it is.

Built from a branch, they show `1.18.0-dev+4c56139`: the last stable version the code contains, then the commit (`scripts/build-version.sh`). `neo update` then offers only a later stable version. Without git or tags, for example from a source archive, the number of `Cargo.toml` is all there is: `1.13.0-dev`. `NEO_BUILD_VERSION` imposes another one.

## Publishing a stable version

Before: look at how the last release candidate behaved [in real conditions](real-conditions.md), at the end of its notes, and do the checks by hand listed there.

1. Open a pull request from `develop` to `main`, titled `Release X.Y.Z`.
2. Merge it with a **merge commit**, not a squash: the titles of the commits are what the version is computed from.

`release.yml` publishes the Linux archives (x86_64 and arm64), the macOS archives (Apple Silicon and Intel), the VS Code extension, `get.sh` and the checksums. Each file and each image leaves with the list of its components and a signature, which the run checks: see [Verifying a release](supply-chain.md). The notes are the titles of the commits, sorted by type.

Nothing is published before the CI of the same commit is green (`scripts/release-wait-ci.sh`), which takes a minute or two when the pull request has already tested the same content; the archives are built meanwhile. If the CI fails, nothing goes out: once it has been run again with success, use *Re-run failed jobs* on the Release run.

This is also the time to refresh what neo knows about the models, with `scripts/model-table/gen_efforts.py` (effort levels), `gen_vision.py` (models without vision) and `gen_prices.py` (prices): the server never fetches them by itself.

The extension is also published to the Visual Studio Marketplace (publisher `nikkoakstd`), for stable versions only. No token is stored: the Marketplace trusts this repository and the file `release.yml` ("Trusted Publishing"), so renaming that file stops the publication.

If it fails, run the `marketplace` job again by itself. The extension is called "Neo Agent" there: the Marketplace refuses a display name already in use, and "Neo" is.

It is published to [Open VSX](https://open-vsx.org/extension/nikkoakstd/neo-vscode) too, in the same way: the job `openvsx` stores no token, and Open VSX trusts this repository and `release.yml`. If it fails, run that job again by itself.

Stable releases also publish:

- the **Homebrew formula** (`scripts/homebrew-formula.sh`) to `<owner>/homebrew-tap`, when the secret `HOMEBREW_TAP_TOKEN` exists. With a Homebrew installation, `neo update` and the web interface point to `brew upgrade neo`.
- the **Docker Sandboxes kit** to `ghcr.io/<owner>/neo-sandbox` (`scripts/docker-sandbox-publish.sh`, built from the two Linux archives), to be made public once too.
- the **Helm chart** to `oci://ghcr.io/<owner>/charts/neo` (a second package to make public once).

The workflow also calls `docker.yml`, which pushes the Docker image to `ghcr.io/<owner>/neo` for amd64 and arm64; `latest` only follows stable versions. The package has to be made public once, by the owner, in its GitHub settings. `docker.yml` can still be run by hand.

### An urgent fix

1. Start a `hotfix/…` branch from `main` and open the pull request to `main`, with a `fix: …` title.
2. Merge: the patch version is published.
3. Open a pull request from `main` to `develop`, so that the fix is not lost.

### If a publication fails

Run the failed job again (*Actions › Release › Re-run failed jobs*). The other archives, the Docker image and the VS Code extension are added to a version that is already published: their failure does not block Linux x86_64. The signing jobs (`attest-*`) can be run again in the same way.

Everything is compiled at the same time, on one machine per system and architecture. macOS often waits for a machine: GitHub gives up after about fifteen minutes. `release-retry.yml` then runs the job again every hour, for 24 hours.

It only does so when nothing else failed, when no other release of the same branch is running or waiting, and as long as no later version has its macOS archives. To see what it would do: *Actions › Release retry › Run workflow*, with the box ticked.

To try the whole build without publishing anything: *Actions › Release › Run workflow*. The archives stay in the artifacts of the run, and the Docker image is built from them and started.

## Dependencies

Dependabot opens its pull requests on `develop` on Mondays: one per ecosystem for the minor and patch updates, one for each major update. Security fixes come without waiting. The version of Rust is changed by hand, everywhere at once: `rust-toolchain.toml`, the workflows and the `Dockerfile`.

## Building an archive yourself

```bash
scripts/package-release.sh              # Linux x86_64 (--target aarch64-unknown-linux-gnu : arm64)
scripts/package-release-macos.sh        # macOS
```

Compiling directly on the server: `deploy/build-on-vps.sh`, to run as root on that server. The script documents its options at the top of the file; the dry run is `--dry-run`. How to use it: [Linux server](../installation/vps-linux.md).

## The documentation site

`site/` turns `docs/` into a website, in English and in French. `site.yml` builds it and publishes it on GitHub Pages. Trying it locally: [`site/README.md`](../../site/README.md).

## Useful files

| File | Role |
|---|---|
| `scripts/ci-local.sh` | all the checks |
| `scripts/test-shard.sh`, `.config/nextest.toml` | the Rust tests, whole or shared between machines |
| `scripts/ci-green.sh` | tells whether this exact content has already passed the CI |
| `scripts/check-doc-links.mjs` | links, anchors, translations and vocabulary of the documentation |
| `scripts/screenshots/capture.mjs --check` | consistency of the screenshots |
| `scripts/next-version.sh` | computes the next version from the commit titles |
| `scripts/release-notes.sh`, `scripts/bump-version.sh` | release notes; writes the version in the files |
| `scripts/release-wait-ci.sh` | waits for the CI of the commit before publishing |
| `scripts/sbom.mjs`, `scripts/check-npm.mjs` | list of components of an archive; licences and known flaws of the npm packages |
| `scripts/security-tests.mjs` | matrix of the security tests: running them, or reading their results |
| `scripts/connectors.mjs` | [tests with Slack, Teams and API programs](connector-tests.md), with a table per provider |
| `scripts/trials/` | [trials in real conditions](real-conditions.md) |
| `scripts/check-pr.sh` | title and target branch of a pull request |
| `.github/dependabot.yml` | updates of the dependencies |
| `deploy/get.sh`, `deploy/install.sh` | installation and update |
