# Trials in real conditions

After each release candidate and each stable version, GitHub installs **the published files** on new machines, the way a person would, and uses them. Nothing is compiled: what is tried is what people download.

## Reading the result

The result is at the end of the notes of [each version](https://github.com/NikkoAKstd/neo/releases), under *Tried in real conditions*, with a link to every step.

| Result | Meaning |
|---|---|
| ✅ passed | every step passed |
| ❌ failed | a step failed; the first one is named, and the following ones did not run |
| ⚠️ not run | the machine did not start or the trial stopped before its first step |

What was skipped is written next to the result ("not checked: …"). It is never counted as passed.

A failure does not remove the version: it is already published. **Look at the last release candidate before you publish a stable version.**

## What is tried

| Where | Steps |
|---|---|
| Linux server, x86_64 and arm64, fresh machine | the documented installation; the web page and a conversation; an approved command, run as another user; `install.sh check`; `neo doctor`; the [isolation](../administration/verify-isolation.md) of the tools; a backup and its check; complete removal, new installation, restoration |
| Linux server, x86_64 and arm64, update | installation of the previous stable version; update with `neo update`; the conversations are kept; a second agent gets its own account, with its files, closed to the other; [going back](../migration.md) to the previous version |
| [docker compose](../installation/docker-compose.md), on `localhost` | the documented install with the published image; refused without a passkey, by the IP address, and with a wrong code; the first account, with the code of the logs, which works once; a conversation and an approved command; the tools reach neither the server nor the sign-in page; someone invited does not see the conversations of others; containers recreated, nothing lost; a backup. The same trial runs on each image before it gets its tag |
| Kubernetes, in a throwaway cluster ([kind](https://kind.sigs.k8s.io)) | the published chart of the previous stable version, SSO variant; a conversation; the upgrade; the agent's files kept in a new pod; the tools moved to their own pod, and a subagent in a pod of its own; access refused without signing in; removal, with the data kept |
| Mac, Apple Silicon | `brew install`, `brew test`, `neo doctor`, a question in the terminal; the agent working in a folder with [`neo --tools local`](../cli.md#tools-on-your-machine---tools-local): a file, a command and a script, each approved, a Matrix run up to its report, then `Ctrl-C`, after which nothing it started is left; the web page and a conversation, `brew uninstall`; then the installation with `get.sh` |

The model is a small program that always gives the same answer (`scripts/trials/fake-model.mjs`): no key, no cost.

A release candidate has no Homebrew formula and no published chart. The formula is written by the same script and installed from a local tap; the chart is the one of the sources, with the published image.

The endurance test (`nightly.yml`) runs every night: 8000 turns, then ten connections at once. The memory grows until the caches are full, around turn 5000, then stays: the test fails beyond 15 MiB of growth after that, 100 MiB at rest or 150 MiB with ten connections. The load test runs with it: up to 100 people at once, compared with a stored baseline ([capacity](../capacity.md#measuring-again)).

## What is not tried

- **Tailscale** and a real identity provider: they need an account. The identity they pass on is simulated from the machine itself.
- **A real model**: the conversation, not the quality of the answers nor the API of each provider. [Another test](connector-tests.md) does it, with a test account.
- **docker compose with a real domain**: the certificate of Let's Encrypt, and a passkey in a real browser. The trial signs in with a key made by a script (`scripts/trials/passkey.mjs`).
- **Docker Sandboxes** (`sbx`), a phone, an Intel Mac: see the checks by hand below.

### Checks by hand

To do on the last release candidate, before a stable version. Write the date and the version when it is done.

| Check | Last done |
|---|---|
| [Docker Sandboxes](../installation/docker-sandboxes.md) on a Mac: creating the sandbox from the kit of the release, the web page, an approved command, the update of the kit | not written down yet |
| The web interface on a phone, through Tailscale: a conversation, an approval, a notification | not written down yet |
| [A message of a real person in Teams](connector-tests.md), answered and approved, with a public neo | not yet |
| [The CLI](../fr/contributing/cli-checks.md) in a real terminal (in French) | not yet |

## Starting a trial

- On any published version: *Actions › Real conditions › Run workflow*, with its tag.
- A pull request that changes `scripts/trials/` or `trials.yml` tries the last published version.
- On your side, only on a machine you can throw away: the scripts install, erase and uninstall.

  ```bash
  NEO_THROWAWAY=1 WHERE="My test server" SCENARIO=fresh scripts/trials/linux.sh vX.Y.Z vPREVIOUS
  ```

A published version cannot be corrected any more. A defect that is known and corrected for the next one is worked around in the script, and the result says so.
