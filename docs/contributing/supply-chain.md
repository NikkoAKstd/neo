# Verifying a release

Every file and every image neo publishes comes with a list of what it is made of and a signed statement of where it was built. This page says how to check them, what they prove, and the rules that dependencies follow.

Releases published before this page existed (up to 1.18) only have a `.sha256`.

## Checking what you downloaded

You need [the GitHub CLI](https://cli.github.com), signed in (`gh auth login`), version 2.67 or later. Replace the version and the platform:

```bash
VERSION=v1.19.0 FILE=neo-$VERSION-x86_64-linux.tar.gz
gh release download "$VERSION" --repo NikkoAKstd/neo -p "$FILE*"

sha256sum -c "$FILE.sha256"                      # the download is whole
gh attestation verify "$FILE" --repo NikkoAKstd/neo \
  --signer-workflow NikkoAKstd/neo/.github/workflows/attest-files.yml
```

The second command must end with `Verification succeeded!` and name the repository. On macOS, use `shasum -a 256 -c`. The same command checks `neo-vscode.vsix` and `get.sh`.

An image or the Helm chart:

```bash
gh attestation verify oci://ghcr.io/nikkoakstd/neo:1.19.0 --repo NikkoAKstd/neo \
  --signer-workflow NikkoAKstd/neo/.github/workflows/attest-image.yml
```

Also `ghcr.io/nikkoakstd/neo-sandbox` and `ghcr.io/nikkoakstd/charts/neo`. A tag can move: in production, deploy the digest you checked (`ghcr.io/nikkoakstd/neo@sha256:…`, shown by the command).

**Without access to GitHub's API**, use the signatures attached to the release:

```bash
gh attestation verify "$FILE" --repo NikkoAKstd/neo --bundle "$FILE.sigstore.jsonl" \
  --signer-workflow NikkoAKstd/neo/.github/workflows/attest-files.yml
```

On a machine with no network at all, add `--custom-trusted-root trusted_root.jsonl`, a file made elsewhere with `gh attestation trusted-root > trusted_root.jsonl`.

A check that fails: do not install the file, and [report it privately](https://github.com/NikkoAKstd/neo/security/advisories/new).

## Reading what it is made of

| What | Where | Format |
|---|---|---|
| Archives, VS Code extension | `<file>.cdx.json`, next to the file | CycloneDX 1.6 |
| Images | in the image, one per architecture | SPDX |

```bash
gh attestation verify "$FILE" --repo NikkoAKstd/neo --predicate-type https://cyclonedx.org/bom   # the list is signed too
jq -r '.components[] | select(.scope == "required") | "\(.name) \(.version)"' "$FILE.cdx.json"
docker buildx imagetools inspect ghcr.io/nikkoakstd/neo:1.19.0 --format '{{json (index .SBOM "linux/amd64").SPDX}}'
```

In an archive's list, `required` is in the programs, `excluded` was only used to build them, `optional` is an npm package that may not have been installed. It errs on the side of too much: crates are resolved for the whole workspace, and the web interface is a static export that contains only part of its npm packages. An empty list for the VS Code extension is correct: it has no dependency.

## What this proves, and what it does not

- **The checksum** proves that the download is whole. It comes from the same place as the file, so it proves nothing about who made it.
- **The provenance** proves that the file came out of this repository's release workflow, and from which commit. The commit it names is the one that was merged; the tag points to its child, which only writes the version number.
- **The signer** is `attest-files.yml` or `attest-image.yml`, on their own machine. The jobs that compile, and so run the code of dependencies, have no right to sign. No key is stored anywhere: the identity lasts a few minutes and each signature is written in a public log.
- **None of it proves that the code is good.** A flaw merged into the repository is signed like the rest. Someone who controls the repository controls what is signed.

`neo update` and `get.sh` check the checksums, not the signatures: they do not require the GitHub CLI. For a server where that matters, check the archive yourself and install it from the file (`sudo ./install.sh update`).

The signature is attached a few minutes after the file. If it is missing for longer, its job failed: the release page of the workflow says so, and the job can be run again on its own.

## Rules for dependencies

Checked on every pull request; a failure blocks it.

| What | Rule | Written in |
|---|---|---|
| Crates: licences | permissive ones and MPL-2.0 only | `deny.toml` |
| Crates: known flaws, withdrawn versions | none | `deny.toml`, `cargo audit` |
| Crates: origin | crates.io only | `deny.toml` |
| npm packages shipped: licences | permissive ones only | `scripts/npm-policy.json` |
| npm packages shipped: known flaws | none that is high or critical | `scripts/npm-policy.json` |
| Versions | fixed by `Cargo.lock` and `package-lock.json`, with checksums | |
| rtk, shipped with the Linux archives | version and checksum fixed | `deploy/rtk/fetch.sh` |

```bash
cargo deny check && cargo audit
node scripts/check-npm.mjs
```

### Asking for an exception

1. First look for a way out: update, replace, remove, or turn off the feature that brings the package in.
2. Otherwise, add the exception in the file of the table, in a pull request of its own: the package or the advisory, **why it does not concern neo or why nothing better exists**, and for npm the date (`until`) when it must be looked at again, a year at most for a flaw.
3. The reviewer checks the reason, not only the syntax. A flaw that can be reached in neo is never excepted: it is fixed.

An npm exception that is past its date, or no longer used, fails the check. Those of `deny.toml` have no date: they are read again at each stable release.

## Reproducibility: measured, not promised

The archives are made so that they can be rebuilt identically: files sorted, dates taken from the commit, no owner, no name in the compressed header; the lists of components too. The compilation is not controlled as strictly (paths, build machine, version of the linker).

So neo does not claim that its builds are reproducible. It measures it: once a month, `reproducibility.yml` builds the same commit twice on two fresh machines and compares every file. The latest figure is in the summary of its [last run](https://github.com/NikkoAKstd/neo/actions/workflows/reproducibility.yml). By hand, with two archives of the same commit:

```bash
scripts/compare-archives.sh first.tar.gz second.tar.gz
```
