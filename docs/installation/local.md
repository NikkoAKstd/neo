# Installing neo on your own machine (Mac, Linux)

**Who it is for**: you want neo in your **terminal** or your **editor**, without a server. It is also the fastest way to try it.

Your conversations, settings and keys live in one folder on your machine, `~/.neo`.

**What this mode does not give you**:

- **No isolated tools.** Conversation, memory and skills work in the terminal, but there the agent has no files and no commands. In an editor it has both, and they run **under your account**: read [what protects you](../editors.md#where-the-agent-works).
- **No scheduled tasks** unless `neo-server` is running.

For isolated tools on your own machine: [Docker Sandboxes](docker-sandboxes.md). To have everything all the time: [Linux server](vps-linux.md).

## What you need

- A Mac (Apple Silicon or Intel), or an `x86_64` or `arm64` Linux.
- An API key for a model, or a local model such as Ollama.

There is no Windows version: use [Docker Sandboxes](docker-sandboxes.md).

## Installing

### On a Mac

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash
```

The script checks the archive, then puts `neo` and `neo-server` in `~/.local/bin` and the web interface in `~/.local/share/neo/web`. For another folder: `| bash -s -- --prefix FOLDER`. If `~/.local/bin` is not in your `PATH`, it prints the line to add.

### On Linux

Without `--download-only`, the script installs the full service of the [server mode](vps-linux.md). For the CLI alone:

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
mkdir -p ~/.local/bin
install -m 0755 ~/neo/bin/neo ~/.local/bin/neo
```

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
```

## In your editor

VS Code, Zed, JetBrains and any ACP-compatible editor: [neo in an editor](../editors.md). For Zed, for example: `neo acp install zed`.

## Driving a neo installed elsewhere

If neo already runs on your server, the CLI can talk to it from your machine, with no local key or database:

```bash
neo --server https://neo.<tailnet>.ts.net
```

The conversation and the tools stay on the server. Both machines need Tailscale. Details: [remote server](../cli.md#remote-server--neo---server).

## The web interface on your own machine

`neo-server` serves the page, but lets nobody in without a verified identity: opening `http://127.0.0.1:9119` directly does not work. The machine needs Tailscale.

1. Add your Tailscale login to `~/.neo/config.yaml`:

   ```yaml
   auth:
     allowed_logins: ["you@example.com"]
   ```

2. Start the server (on a Mac, the installation put the interface here):

   ```bash
   NEO_WEB_DIR=~/.local/share/neo/web neo-server
   ```

3. Publish it in your tailnet, never with `funnel`:

   ```bash
   tailscale serve --bg 9119
   tailscale serve status        # the address to open
   ```

On a Linux installed with `--download-only`, the programs are in `~/neo/bin` and the interface in `~/neo/web`.

## Updating

- **Mac**: `neo update --check`, then `neo update`.
- **Linux, CLI only**: install again. Do not use `neo update`: it would install the full service.
- **From source**: `git pull`, then rebuild.

Back up first with `neo backup`.

## Rolling back

- **Mac**: `neo update --tag vX.Y.Z`.
- **Linux**: add `--tag vX.Y.Z` after `--download-only`.

An older version refuses a database already converted by a newer one. neo keeps a copy from before each conversion in `~/.neo/backups/upgrades/`: stop neo, set aside `neo.db`, `neo.db-wal` and `neo.db-shm`, and put the copy in place of `neo.db`. Or restore your backup: `neo restore <archive> --force`.

## Uninstalling

There is no script. Delete the files:

```bash
rm ~/.local/bin/neo ~/.local/bin/neo-server       # Linux, CLI only: neo alone
rm -r ~/.local/share/neo                          # the web interface (Mac)
```

Your data stays in `~/.neo`; delete that folder to erase everything, conversations and keys included.

## Next steps

- [The command line](../cli.md)
- [neo in an editor](../editors.md)
- [Configuring models and budgets](../config.md)
- [Troubleshooting](../troubleshooting.md)
