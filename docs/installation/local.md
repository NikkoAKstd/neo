# Installing neo on your own machine (Mac, Linux)

**Who it is for**: you want neo in your **terminal** or your **editor**, without a server. It is also the fastest way to try it.

Your conversations, settings and keys live in one folder on your machine, `~/.neo`.

**What this mode does not give you**:

- **No isolated tools on a Mac**; on Linux, they are [optional](#isolated-tools-on-linux). Without them, the agent has files and commands in an editor, and in the terminal if you ask for them with [`neo --tools local`](../cli.md#tools-on-your-machine---tools-local); they run **under your account**: read [what protects you](../editors.md#where-the-agent-works).
- **No scheduled tasks** unless `neo-server` is running.

The details for a Mac: [what works and what does not](#on-a-mac-what-works-and-what-does-not).

For isolated tools on a Mac or Windows: [Docker Sandboxes](docker-sandboxes.md). To have everything all the time: [Linux server](vps-linux.md).

## What you need

- A Mac (Apple Silicon or Intel), or an `x86_64` or `arm64` Linux.
- An API key for a model, or a local model such as Ollama.

There is no Windows version: use [Docker Sandboxes](docker-sandboxes.md).

## Installing

### On a Mac, with Homebrew

```bash
brew install nikkoakstd/tap/neo
```

Homebrew installs `neo`, `neo-server` and the web interface, for Apple Silicon and Intel, and `brew upgrade` keeps them up to date. Give the full name: the formula called just `neo` is another program, and the full name is enough for Homebrew 6 to accept this formula from a third-party repository.

It only has stable versions. For a release candidate or a given version, use the script.

### On a Mac, with the script

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash
```

The script checks the archive, then puts `neo` and `neo-server` in `~/.local/bin` and the web interface in `~/.local/share/neo/web`. For another folder: `| bash -s -- --prefix FOLDER`. If `~/.local/bin` is not in your `PATH`, it prints the line to add.

### On Linux

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --cli
```

As on a Mac, `neo` and `neo-server` go into `~/.local/bin` and the web interface into `~/.local/share/neo/web`, without `sudo`. Without `--cli`, the script installs the full service of the [server mode](vps-linux.md).

#### Isolated tools on Linux

The script then offers to install the isolated tools: the agent gets files, commands, `execute_code` and Code mode in the terminal too. `--tools` installs them without asking, `--no-tools` does not offer them; to add them later, run the command again with `--cli --tools`.

- **What it needs**: `sudo`, systemd, cgroup v2, a kernel 5.14 or later (Debian 12, Ubuntu 22.04 and later) and 2 GiB of disk.
- **What it installs**: one system service, `neo-tools`, the same as on a server. It runs the agent's commands under a separate account and starts at the first use. Your account alone can talk to it, so only one person per machine can use it.
- **What the agent sees**: a workspace of its own, not your files: your home folder is hidden from it. To give it a folder, add `-- --tools-root NAME:rw:/path` to the installation command, then follow [host folders](../administration/host-folders.md#3-permissions) from step 3.
- **In an editor**, neo uses them too, and therefore no longer works in the open folder. To keep it there: [`neo acp --tools editor`](../editors.md#where-the-agent-works).

### From source

For another architecture, or to change the code. You need Rust (the version in `rust-toolchain.toml`) and a C compiler.

```bash
cargo build --release -p neo-cli
install -m 0755 target/release/neo ~/.local/bin/neo
```

### Setting up the model

```bash
neo setup
```

This assistant asks for the provider, the key and the default model. The key goes into `~/.neo/.env`.

## Checking that it works

```bash
neo doctor                  # folder, configuration, database, model key
neo -q "hello" -Q           # one question, the answer alone
neo                         # the interactive conversation; /help lists the commands
neo --tools local           # the same, working in the current folder, without isolation
```

## In your editor

VS Code, Zed, JetBrains and any ACP-compatible editor: [neo in an editor](../editors.md). For Zed, for example: `neo acp install zed`.

## Driving a neo installed elsewhere

If neo already runs on your server, the CLI can talk to it from your machine, with no local key or database:

```bash
neo --server https://neo.<tailnet>.ts.net
```

The conversation and the tools stay on the server. Both machines need Tailscale. Details: [remote server](../cli/remote.md).

## The web interface on your own machine

`neo-server` serves the page, but lets nobody in without a verified identity: opening `http://127.0.0.1:9119` directly does not work. The machine needs Tailscale.

1. Add your Tailscale login to `~/.neo/config.yaml`:

   ```yaml
   auth:
     allowed_logins: ["you@example.com"]
   ```

2. Start the server:

   ```bash
   neo-server                                        # installed with Homebrew
   NEO_WEB_DIR=~/.local/share/neo/web neo-server     # installed with the script
   ```

3. Publish it in your tailnet, never with `funnel`:

   ```bash
   tailscale serve --bg 9119
   tailscale serve status        # the address to open
   ```

## On a Mac: what works and what does not

neo's isolated tools need a Linux kernel. On a Mac, what the agent can do therefore depends on where you talk to it from:

| | Terminal (`neo`) and web interface | Editor (`neo acp`, VS Code), or terminal with `neo --tools local` |
|---|---|---|
| Conversation, memory, skills, remote MCP servers (HTTP) | yes | yes |
| Reading and changing files, running commands | no | yes, in the folder, **under your account, without isolation** |
| Web search | yes, once a [provider](../config/web-and-screen.md#web--web-tools) is set | yes, once a provider is set |
| Reading a web page (`web_fetch`) | yes, one card per site | yes, one card per site |
| Artifacts, the agent's to-do list | no | yes |
| Sub-agents, Matrix mode | no | yes, in the folder |
| `execute_code` | no | yes, with a `python3` (Apple's developer tools or Homebrew), without isolation |
| Browser, Code mode | no | no |
| Local MCP servers (`command`) | no | no |

For web search without a key, set `web.search.provider: duckduckgo` in `~/.neo/config.yaml`; the other providers need one.

Do not set `tools.enabled: true` on a Mac: the tools daemon does not exist there, and the agent would lose the tools of this table while waiting for it.

The server has limits too:

- **Nothing starts it for you.** No `launchd` service is provided: `neo-server` runs as long as its terminal is open and the Mac is awake. Scheduled tasks, which only run there, stop with it and have no more tools than the web interface.
- **The web interface needs Tailscale**, even for you alone ([above](#the-web-interface-on-your-own-machine)).
- **An update started from the web interface stops the server**: start it again. With Homebrew, the interface points you to `brew upgrade neo`.

The other way round, a neo installed on a server can use your Mac's screen, as an experiment: [lending your computer](../computer-use.md#your-own-computer).

**Why neo does not confine these commands on a Mac.** On Linux, a command can be locked in with what the kernel offers every program. macOS has no equivalent that neo could rely on:

- `sandbox-exec` still exists, but Apple marks it as deprecated in its own manual and does not document its rules: a macOS update could loosen them without anything showing. Homebrew and Swift's build tool already use it, and a sandbox cannot be started inside another: under it, `brew install` or `swift build` can fail.
- The App Sandbox is made for signed applications that declare their needs in advance, not for arbitrary commands.
- Watching a program's accesses (Endpoint Security) requires an authorization that Apple grants case by case.

What is left is a virtual machine, which is what Docker Sandboxes gives. neo prefers to say that nothing is isolated rather than promise a protection it cannot guarantee.

**To lift these limits without leaving your Mac**: [Docker Sandboxes](docker-sandboxes.md), where neo runs in a small Linux virtual machine, with its isolated tools and a web page without Tailscale. Or keep neo on a [Linux server](vps-linux.md) and talk to it with [`neo --server`](#driving-a-neo-installed-elsewhere).

## Updating

- **Mac, with Homebrew**: `brew update && brew upgrade neo`. `neo update` does nothing here, and says so.
- **Mac, with the script**: `neo update --check`, then `neo update`.
- **Linux**: `neo update --check`, then `neo update`. It also updates the isolated tools if you have them, with `sudo`. From a version without `--cli`, run the [installation](#on-linux) again once: its `neo update` would install the full service.
- **From source**: `git pull`, then rebuild.

Back up first with `neo backup`.

## Rolling back

- **Mac, with Homebrew**: the formula only keeps the latest version. Uninstall it (`brew uninstall neo`), then install the old one with the script, adding `-s -- --tag vX.Y.Z` after `bash`.
- **Mac or Linux, with the script**: `neo update --tag vX.Y.Z`.

An older version refuses a database already converted by a newer one. neo keeps a copy from before each conversion in `~/.neo/backups/upgrades/`: stop neo, set aside `neo.db`, `neo.db-wal` and `neo.db-shm`, and put the copy in place of `neo.db`. Or restore your backup: `neo restore <archive> --force`.

## Uninstalling

With Homebrew: `brew uninstall neo`. Otherwise there is no script, delete the files:

```bash
rm ~/.local/bin/neo ~/.local/bin/neo-server
rm -r ~/.local/share/neo                          # the web interface
```

The isolated tools of a Linux are removed first, with the agent's workspace (`--purge`; without it, the workspace stays):

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
cd ~/neo && sudo ./install.sh uninstall --purge
neo config set tools.enabled false                # only if you keep neo
```

Your data stays in `~/.neo`; delete that folder to erase everything, conversations and keys included.

## Next steps

- [The command line](../cli.md)
- [neo in an editor](../editors.md)
- [Configuring models and budgets](../config.md)
- [Troubleshooting](../troubleshooting.md)
