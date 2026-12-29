# Installing neo on a Linux server (VPS)

**Who it is for**: you have a Linux server and you want your agent available all the time, from a browser, a phone or a terminal. This is the most complete mode.

neo is installed as a service. You reach it through **Tailscale**, a private network between your devices: nothing is exposed to the Internet.

## What you need

- **A server** running a recent Debian or Ubuntu, `x86_64` or `arm64`, with systemd, cgroup v2 and a kernel 5.14 or later. Both are [tried at each version](../contributing/real-conditions.md) on Ubuntu 24.04 (arm64) and 26.04 (x86_64).
- **Root access** (or `sudo`).
- **Tailscale** installed and connected on the server and on your devices, with HTTPS enabled in your tailnet (your Tailscale network).
- **An API key** for the model. The installer asks for it without displaying it.
- **About 2 GB of disk** for the tools' workspace (adjustable).
- `python3` on the server, so that the agent can run code.

The installer checks these points and stops before changing anything if something essential is missing.

## Installing

1. On the server, run this command, replacing `EMAIL` with your Tailscale login:

   ```bash
   curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tailscale-login EMAIL
   ```

   The script downloads the latest version, verifies its checksum, then runs `install.sh`. To also check who built it: [Verifying a release](../contributing/supply-chain.md).

2. Answer the questions: confirmation, model key, Tavily key (optional, for web search).

3. At the end, the script prints a summary. Zero failures: it is installed.

**To see the plan without changing anything**:

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
cd ~/neo && sudo ./install.sh --dry-run --yes
```

**From a private copy of the repository**: the address above is then not public. Copy `deploy/get.sh` to the server and sign in with `gh auth login`, or provide `GH_TOKEN`.

### What the installer does

- It creates separate system accounts: `neo` (the server), `neo-tools` (the agent's tools), `neo-mcp` (the MCP servers), and one account for external harnesses.
- It puts the programs in `/usr/local/bin` and the web interface in `/usr/local/share/neo/web`.
- It creates a fixed-size disk for the tools (2 GB by default), so that the agent cannot fill the server.
- It installs and starts the services, enables the tools and adds your login to the authorized people.
- It declares in `config.yaml` the `gh` and `git` commands with credentials, which need a GitHub token that only you add (`--no-cli-credentials` to leave them out).
- It publishes the server in your tailnet with `tailscale serve`. It refuses to continue if **Tailscale Funnel**, which would open access to the whole Internet, is active.

It can safely be run again: what is already in place is not redone. `config.yaml` is saved (`config.yaml.bak-<date>`) before each change.

The installer's messages are in French; the quoted ones below are shown as they appear.

## Checking that it works

1. `tailscale serve status` shows the address. Open `https://<server>.<tailnet>.ts.net/` from one of your devices and send a message.
2. In the interface, ask: "list the files in your workspace, then create notes.md". An approval card must appear before the file is written.
3. Fetch the check scripts, then verify the installation and the isolation of the tools:

   ```bash
   curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
   cd ~/neo
   sudo ./install.sh check
   sudo scripts/verify-isolation.sh     # stops neo during the checks, then restarts it
   ```

   The second script tests the isolation on your machine. It must end with « Les 33 critère(s) demandés sont vérifiés. » (all 33 criteria verified). A line starting with `SAUT` means "not checked". Details: [Checking the isolation](../administration/verify-isolation.md).

## Updating

From an account that has `sudo`:

```bash
neo update --check      # is there a newer version?
neo update              # downloads, verifies, installs
```

Run it from a terminal: the service itself has no root access, so by default the web interface only announces new versions and says to run this command.

### From the web interface

To get an **Install** button in Settings › System, run this once:

```bash
neo update --force -- --ui-update
```

It turns on a small root service that does one thing: `neo update`. The server can only trigger it. It chooses neither the version, nor the repository, nor an option, and nothing it sends is read. What it costs: a compromised neo server could start the installation of the latest official version without you. Later updates keep this choice; `--no-ui-update` undoes it. If an update fails, the page says why, and the full log is in `journalctl -u 'neo-update@*'`.

### After an update

Configuration, keys, conversations, skills and memory are kept. If the services do not restart, the installer puts the previous programs back by itself. Then run `verify-isolation.sh` again.

Remember to make a backup first: see [Migration, backup and restore](../migration.md).

## Rolling back

Install a specific version:

```bash
neo update --tag vX.Y.Z
```

**Limit**: an older version refuses a database already converted by a newer one. You then also need to [restore a backup](../migration.md#backing-up-and-restoring) made before the update; conversations created since then are lost.

## Uninstalling

From the folder of the archive (`~/neo`, see above):

```bash
sudo ./install.sh uninstall            # removes services and programs, keeps your data
sudo ./install.sh uninstall --purge    # ALSO deletes data, keys, conversations and accounts
sudo tailscale serve reset             # removes the publication in the tailnet
```

`--purge` is final: you have to type `PURGER` to confirm. `tailscale serve reset` removes every `serve` publication on the machine, not only neo's.

## Installing without the GitHub release

### Building on your own machine

You need Rust (the version in `rust-toolchain.toml`) with the `x86_64-unknown-linux-gnu` target (or `aarch64-unknown-linux-gnu`, with `--target`), `zig`, `cargo-zigbuild`, and Node 20 or later for the web interface. The script says what is missing.

```bash
# on your machine, in the repository
scripts/package-release.sh
scp dist/neo-*-linux.tar.gz user@server:

# on the server
mkdir -p neo && tar xzf neo-*-linux.tar.gz -C neo && cd neo
sha256sum -c SHA256SUMS
sudo ./install.sh --tailscale-login EMAIL      # the first time
sudo ./install.sh update                       # the next times
```

Without `npm`, the archive does not contain the web interface, and the script says so.

### Building on the server

For a server already installed, with no build machine at hand. Run the command from a copy of the repository, preferably in `tmux`: the build is long.

```bash
sudo deploy/build-on-vps.sh --dry-run                    # the plan
sudo deploy/build-on-vps.sh --ref vX.Y.Z --then-update   # builds, then updates
```

The build runs in a memory-limited service, without access to neo's data or keys. The `neo` service is stopped meanwhile (`--no-stop` to avoid it). The web interface is not built here: build `web/out` on your machine, copy it, then pass `--web-dir <folder>` to `install.sh update`.

## Installer options

Put them after `sudo ./install.sh`, or after `--` with `get.sh` and `neo update`.

| Option | Effect |
|---|---|
| `--dry-run` | shows the plan, changes nothing |
| `--yes`, `-y` | does not ask the ordinary questions |
| `--tailscale-login NAME` | adds an authorized person |
| `--web-dir`, `--bin-dir` | takes the interface or the programs from these folders |
| `--tools-disk-size 2G`, `--tools-disk-path PATH` | size and location of the tools' disk |
| `--allow-resolvers` | opens the machine's private DNS resolvers to the tools ([why](../administration/isolated-tools.md#3-dns-for-the-tools)) |
| `--tools-root NAME:MODE:PATH`, `--clear-tools-roots` | gives the agent a [server folder](../administration/host-folders.md) |
| `--tools-network open\|allowlist\|deny`, `--tools-network-allow HOST`, `--clear-tools-network` | limits the [commands' network](../administration/network-and-packages.md) |
| `--tools-namespaces allow\|deny` | `allow` (default) lets neo cut its own git off from the network, which Code mode and the Git panel need; `deny` refuses it, and stays in place across updates ([what it costs](../troubleshooting.md#code-mode-cannot-isolate-its-commands)) |
| `--mcp-allow-launchers` | allows `npx`, `uvx`… for the [MCP servers](../administration/mcp-servers.md) |
| `--share-folder USER`, `--no-share-folder` | `~/neo-share`: folders you [lend to agents](../administration/host-folders.md#share-folder-lending-a-folder-without-sudo) without `sudo` |
| `--single-tools-daemon` | one tools daemon for all agents, instead of [one account per agent](../administration/isolated-tools.md#6-one-account-per-agent) |
| `--agent-homes USER`, `--no-agent-homes` | [a folder under `/home` for each agent](../administration/isolated-tools.md#the-agents-folders-under-home), readable by `USER` |
| `--engine` | a dedicated account for [external harnesses](../config/tools.md#harnesses-under-a-dedicated-uid-engines) |
| `--ui-update`, `--no-ui-update` | turns the [Install button](#from-the-web-interface) of the web interface on or off |
| `--cli-repo OWNER/REPO`, `--no-cli-credentials` | sets or refuses the agent's access to [commands with credentials](../administration/credential-commands.md) |

Without a terminal, keys are passed through the `NEO_LLM_KEY` and `NEO_TAVILY_KEY` variables, never as arguments.

## Where things are

| What | Where |
|---|---|
| Configuration, keys, conversations, skills, memory | `/var/lib/neo` (`config.yaml`, `.env`, `neo.db`, `skills/`, `memories/`) |
| The agent's workspaces | `/var/lib/neo-tools` (also under `/home` with `--agent-homes`) |
| The MCP servers' data | `/var/lib/neo-mcp` |
| Logs | `journalctl -u neo`, `-u neo-tools`, `-u neo-mcp` |

## If something goes wrong

- **"Access denied" in the browser**: your Tailscale login is not in `auth.allowed_logins`. Run `sudo ./install.sh --tailscale-login EMAIL` again.
- **The server does not start**: `journalctl -u neo -n 50`, then [Troubleshooting](../troubleshooting.md).
- **« … est un lien symbolique : refusé »** (a symbolic link was refused): the installer never touches a data folder replaced by a link. This happens with a very old installation whose state stayed in `/var/lib/private/neo`. Check where the link points, then, with the service stopped and a backup made:

  ```bash
  sudo systemctl stop neo
  sudo cp -a /var/lib/private/neo /root/neo-backup
  sudo rm /var/lib/neo                         # the link only
  sudo mv /var/lib/private/neo /var/lib/neo
  sudo chown -R neo: /var/lib/neo && sudo chmod 0700 /var/lib/neo
  ```

- **The tools' disk fails to mount**: see [The tools' disk](../administration/isolated-tools.md#2-the-tools-disk).

## Next steps

- [Managing the agent's tools](../administration/README.md): server folders, network, MCP servers.
- [Configuring models and budgets](../config.md).
- [The web interface](../web.md) and [the command line](../cli.md).
- For a team: [enterprise mode](../enterprise.md) and [high availability](../high-availability.md).
