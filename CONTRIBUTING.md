# Contributing to neo

English · [Français](CONTRIBUTING.fr.md)

Thank you for your interest! This guide covers how to contribute code, documentation and configuration.

---

## In short: reporting a bug or suggesting an improvement

- **Bug**: open an issue with the version (`neo version`), the relevant logs and the steps to reproduce it
- **Improvement**: open an issue with the use case and the alternatives you considered
- **Vulnerability**: do not open an issue, follow [`SECURITY.md`](SECURITY.md)

---

## Development environment

### Requirements
- **Rust**: the version in `rust-toolchain.toml` (installed through `rustup`)
- **Node.js 20+** (22 in CI) and `npm` (for `web/`)
- **Tailscale** (for real integration tests)
- **Optional tools**: `zig` and `cargo-zigbuild` (to build the Linux archive from another system), `cargo-deny`, `cargo-audit`

### Clone and build
```bash
git clone https://github.com/<your-fork>/neo.git
cd neo
cargo build --workspace           # debug
cargo test --workspace            # unit and integration tests
```

### Web interface (development)
```bash
cd web
npm ci
npm run dev                       # http://localhost:3000 (hot reload)
# Against a real server: see docs/web/extending.md, "Developing the interface"
```

---

## Contribution workflow

### 1. Fork and branch
```bash
git checkout -b feat/my-feature origin/develop
# or fix/my-fix, docs/my-page, chore/...
```

### 2. Atomic, signed-off commits
- One commit = one logical change
- Conventional message: `type(scope): description`
  - Types: `feat`, `fix`, `docs`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `style`, `revert`, `security`
  - Example: `feat(server): add timeout config for tool approvals`
- **Sign off**: `git commit -s` (DCO, Developer Certificate of Origin)

### 3. Local checks are required
```bash
scripts/ci-local.sh                    # everything CI checks
scripts/ci-local.sh --only fmt         # a single step
```

### 4. Push and pull request
```bash
git push origin feat/my-feature
```
Open the PR against **`develop`** and fill in the template.

**The title counts**: `type(scope): description`. It becomes the commit, the release note and the next version number (`feat` → minor, `fix` → patch, `!` → breaking change). CI checks it. [All the types](docs/contributing/ci-cd.md#branches-and-versions).

---

## Code rules

### Rust
- **Edition 2021**; `rust-toolchain.toml` is the reference
- `cargo fmt` (default style), no custom `rustfmt.toml`
- `cargo clippy` with `-D warnings` in CI
- **No `unwrap()`/`expect()` in production code**: handle the `Result` or `Option`
- **Doc comments** (`///`) on everything `pub`; `cargo doc --no-deps` must pass
- **Tests**: unit tests next to the code (`#[cfg(test)]`), integration tests in `tests/` or `crates/*/tests/`
- Code comments are mostly in French, the language the project started in. New comments can be in English or French

### Security (critical)
- **No hard-coded secret** (API keys, tokens, passwords): environment variables only
- **No `unsafe`** without a documented reason and a dedicated review
- **Isolation**: any code that runs user tools goes through `neo-toolrunner` (the isolated daemon)
- **Input validation**: any external data (configuration, API, tools) is validated as early as possible

### Configuration (`config.yaml`)
- The schema is validated at startup (`crates/store/src/config.rs`)
- New keys: add them to the schema, the page of their section under `docs/config/`, `docs/examples/config.example.yaml`, with sensible defaults
- **Never** put secrets in `config.yaml`: `.env` (0600) only

---

## Documentation

### Where to write
| Content | Location |
|---------|----------|
| Installing neo, one page per mode | `docs/installation/` |
| Configuring and checking a Linux server | `docs/administration/` |
| Using neo (web, CLI, skills, configuration, troubleshooting) | `docs/*.md` |
| Architecture, checks, releases | `docs/contributing/` |
| The French version of each page | `docs/fr/`, same file name |
| API and protocol contracts, threat models, architecture decisions, design notes (French only for now) | `docs/fr/contributing/` |

Indexes: [using neo](docs/README.md), [contributing](docs/contributing/README.md). Writing rules: [`docs/contributing/documentation.md`](docs/contributing/documentation.md).

### Standards
- **English first, French alongside**: a change to a page updates both versions
- Short sentences; terms are explained the first time they appear
- **No milestone, batch or phase number**: say what the thing does
- **Checked examples**: every command and every key comes from the repository
- **Images** go in `docs/assets/`; screenshots are **generated** by `scripts/screenshots`, never edited by hand

### Interface screenshots

The images of the web interface and the CLI used in `README.md` and `docs/` are regenerated with one command, from made-up data and a fake local model (nothing external):

```bash
cd scripts/screenshots && npm ci
node capture.mjs                  # everything; --only web/today for one image; --check to verify without running anything
```

**A pull request that changes how the interface looks** (screen, label, layout, theme, CLI command or output) **regenerates the screenshots concerned**, reviews the images and commits the PNG files **and** `docs/assets/screenshots/manifest.json`. CI checks that the manifest and the Markdown links agree (`capture.mjs --check`); it cannot tell whether an image is up to date: that is up to the author of the PR. Full instructions, adding a screenshot and limits: [`scripts/screenshots/README.md`](scripts/screenshots/README.md).

### Checking the documentation
```bash
node scripts/check-doc-links.mjs                 # links, anchors, English/French pairs
node scripts/screenshots/capture.mjs --check     # screenshots
```

### The documentation site

It is built from `docs/` by [`site/`](site/README.md) and published by GitHub Actions:

```bash
cd site && npm ci
npm run dev                       # http://localhost:5173
```

---

## Tests

### Running the tests
```bash
# All of them
cargo test --workspace

# One crate
cargo test -p neo-server

# Integration tests (some are #[ignore], e.g. soak and tools)
cargo test -p neo-server --test e2e_tools -- --ignored --nocapture

# Linux-only tests (tools daemon, cgroups), in a privileged container
scripts/linux-test.sh --privileged --release -p neo-server --test soak_tools -- --ignored --nocapture
```

### Writing tests
- **Unit**: in the same file, module `tests`
- **Integration**: `crates/<crate>/tests/*.rs` or `tests/*.rs`
- **End to end**: `crates/server/tests/e2e_*.rs`, marked `#[ignore]` if they need a server or cgroups
- **Property-based**: `proptest` is welcome for parsers and validators

---

## Releases and versions

- **SemVer**: `MAJOR.MINOR.PATCH`
- **Automatic**: the titles of the pull requests decide the next number; never change it yourself
- **`develop`** publishes release candidates on demand (`1.14.0-rc.1`), **`main`** stable versions. See [checks and releases](docs/contributing/ci-cd.md)
- **Linux archive**: `scripts/package-release.sh`

---

## Useful GitHub labels

| Label | Use |
|-------|-----|
| `good first issue` | A good place to start |
| `help wanted` | Help needed, or blocked |
| `documentation` | Documentation improvement |
| `security` | Security impact (strict review) |
| `breaking change` | Incompatible API or configuration |
| `needs triage` | New issue, not sorted yet |

---

## Code of conduct

This project follows the [Contributor Covenant v2.1](https://www.contributor-covenant.org/version/2/1/code_of_conduct/). By taking part, you agree to help keep the community inclusive and kind.

---

## Review

Sensitive files (installation, security, confinement, authentication) have an owner listed in `.github/CODEOWNERS`, whose review is requested.

---

## License

By contributing, you agree that your contributions are licensed under the **MIT license**, like the project.
