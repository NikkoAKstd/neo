# Troubleshooting

Look for your symptom by place: [the server](#the-server-does-not-start), [signing in](#the-web-interface), [the tools](#the-agents-tools), [the web and MCP](#web-code-and-mcp), [the terminal](#the-terminal), [an external harness](#an-external-harness-claude-code-uses-too-much-memory-or-cpu).

The `systemctl` and `journalctl` commands apply to a [Linux server](installation/vps-linux.md). On Kubernetes, read the logs with `kubectl -n neo logs deploy/neo -c neo`; in Docker Sandboxes, with `sbx exec -u root neo neo-sandbox logs`.

## Where to start

```bash
neo doctor                          # folder, configuration, database, model key
neo doctor --live                   # uses each account once: which one no longer answers?
neo config validate                 # does config.yaml load?
journalctl -u neo -n 50 --no-pager  # the server's log
```

## The server does not start

| Symptom | Cause | What to do |
|---|---|---|
| `Address already in use` | another program holds port 9119 | `sudo lsof -i :9119` to find it, or change `server.listen` (e.g. `127.0.0.1:9120`) |
| `unknown field` | unknown key in `config.yaml` | `neo config validate` names the key; see [refused keys](config.md#obsolete-or-refused-keys) |
| `Permission denied` on `/var/lib/neo` | wrong owner | `sudo chown -R neo: /var/lib/neo && sudo chmod 700 /var/lib/neo` |
| The installation stops on `/etc/sysusers.d/neo.conf: No such file or directory` | version 1.19.0 or earlier on a recent Ubuntu, which no longer has this folder | `sudo mkdir -p /etc/sysusers.d`, then install again |
| The model does not answer, missing key | the variable named by `api_key_env` is missing | add it to `.env` (by default `OPEN_ROUTER_KEY=…`), then restart |
| `neo config set llm.base_url …` changes nothing | at its first start, the server turns `llm:` into a named provider | set `providers.<name>.base_url`, `<name>` being the value of `default_provider` (`openrouter` if you changed nothing), then restart |
| `the database must be upgraded and could not be copied first` | no room for the copy made before an update | free some space (the size of `neo.db`), then restart; see [rolling back](migration.md#rolling-back) |
| The database is refused after going back to an older version | it was converted by a newer version | [rolling back](migration.md#rolling-back) |

## The web interface

| Symptom | Cause | What to do |
|---|---|---|
| "Access denied" | your login is not authorized | add it to `auth.allowed_logins`, then `sudo systemctl restart neo` |
| `http://127.0.0.1:9119` refuses access | expected: without Tailscale or an SSO, neo does not know who you are | open the address given by `tailscale serve status` |
| The page does not open | `tailscale serve` is not active | `tailscale serve --bg 9119` (never `funnel`) |
| Blank page or 404 | the interface is not installed | run `neo update --force` again, or `install.sh update --web-dir <folder>` |
| Saving a key answers "the vault key file … cannot be opened" | `vault.key_file` names a file that is missing, a link, or that the account of the server cannot read | the message gives the file and the reason: put your key back there, owned by that account (`neo` with systemd), mode 0600, then restart. Only if you never saved a key in the vault can you make a new one (`openssl rand -base64 32`): a new key does not open an existing vault |

## The agent's tools

| Symptom | Cause | What to do |
|---|---|---|
| `the tool daemon did not answer in time` | the tools service does not start, often because its disk is not mounted | `findmnt /var/lib/neo-tools`, `sudo mount /var/lib/neo-tools`, `journalctl -u neo-tools -n 20` |
| `shell_exec is disabled`; files work | kernel older than 5.14, or missing cgroup delegation | `sudo scripts/diagnose-vps.sh`; update the kernel |
| `npm install` or a build is killed; `the memory limit (256 MiB) was exceeded` | the limit neo sets on each command | [more memory for the commands](administration/isolated-tools.md#more-memory-for-the-commands) |
| A write fails, disk full | the tools' space is limited | `df -h /var/lib/neo-tools`; delete files, or ask the agent to do it |
| No domain name resolves | private DNS resolver | [DNS for the tools](administration/isolated-tools.md#3-dns-for-the-tools) |
| The agent finds nothing in a PDF | scanned pages, so no text | [install character recognition](documents.md#scanned-pdfs) |
| A command has no network | `tools.network` limits it | [network and packages](administration/network-and-packages.md) |

## Web, code and MCP

| Symptom | Cause | What to do |
|---|---|---|
| `web_search` is not offered | no usable provider | add the key (`TAVILY_API_KEY` by default) to `.env`, or choose another [provider](config/web-and-screen.md#web--web-tools) |
| `web_fetch` is not offered | `tools.enabled` is `true` but the daemon does not answer | start the daemon, or set `tools.enabled: false` (on a Mac, where there is none) |
| In the terminal, the agent says it has no files or commands | there is no tools daemon, and neo does not use your machine without being asked | `neo --tools local`: [what it does and does not protect](cli.md#tools-on-your-machine---tools-local) |
| `neo --tools local`: `execute_code` is not offered | no `python3` found; on a Mac, the one Apple shows only offers to install its developer tools | `xcode-select --install`, or `brew install python`, then a new conversation |
| `web_fetch` asks for each site | there is no tools daemon | [why, and how to be asked less](config/web-and-screen.md#web--web-tools) |
| Code mode: "A setting is missing on the server", or "cannot start /bin/sh with the network isolation the policy requires" | the tools service is not allowed to cut neo's git off from the network | [Allow the isolation](#code-mode-cannot-isolate-its-commands) |
| `tar: … Cannot open: Function not implemented` | the `tar` of Ubuntu 26.04 needs the `openat2` system call, which the protection of the tool service (`RestrictSUIDSGID=`) refuses | Code mode: update neo, which no longer uses `tar`. Commands of the agent: `python3 -m tarfile -e archive.tar folder` does the same work |
| "the installer failed: tar: …" when updating from Settings | version 1.14 or earlier: the server has no right to install itself | run `neo update` in a terminal, then [turn the button on](installation/vps-linux.md#from-the-web-interface) |
| `execute_code is unavailable` | Python is missing | `sudo apt install python3`, then `sudo systemctl restart neo-tools` |
| `MCP server unavailable` | missing variable, or the program does not start | `journalctl -u neo-mcp -n 50`; `sudo systemctl enable --now neo-mcp.socket` |
| An MCP tool does not appear | the conversation was opened before the change | open a new conversation |
| Certificate refused (`UnknownIssuer`) | self-signed certificate, or a company proxy that decrypts traffic | add the authority to the system (`/usr/local/share/ca-certificates/`, then `sudo update-ca-certificates`) and restart; or `SSL_CERT_FILE=/path/ca.pem` in the service's environment |

### Code mode cannot isolate its commands

neo unpacks the repository with a git that has **no network**, which requires the tools daemon to create a namespace. The installer allows it; a server installed before version 1.6.0, or with `--tools-namespaces deny`, forbids it. The Git panel has the same need.

From the archive's folder (`~/neo`):

```bash
sudo ./install.sh update --tools-namespaces allow
```

Then press **Check again** on the Code mode home, or **Retry** in the session. The update restarts neo: commands in progress are cut.

**What it costs**: the agent's commands can in turn create namespaces, a part of the kernel where flaws are regularly found. Their network access does not change. To do without Code mode and keep the ban: `--tools-namespaces deny`, which is kept across updates.

If the error remains, the kernel or the container forbids them too. `sudo scripts/diagnose-vps.sh` says which, in the section « Isolement des commandes ». On Debian: `sudo sysctl kernel.unprivileged_userns_clone` must be `1`.

## The terminal

| Symptom | Cause | What to do |
|---|---|---|
| `neo: command not found` | the installation folder is not in the `PATH` | `export PATH="$HOME/.local/bin:$PATH"` ([local machine](installation/local.md)) |
| `neo` starts a rain of code | another program has that name | `command -v neo`; ours is `/usr/local/bin/neo` or `~/.local/bin/neo` |
| The terminal's conversations do not appear in the browser | two different data folders | check that `NEO_HOME` is the same |
| An approval is refused automatically | the input is not a terminal | run the command in a terminal, or `--yolo` if you accept that no question is asked |

## Checking everything on a Linux server

From the archive's folder ([how to get it](installation/vps-linux.md#checking-that-it-works)):

```bash
systemctl status neo neo-tools neo-mcp --no-pager
curl -s http://127.0.0.1:9119/api/status
df -h /var/lib/neo /var/lib/neo-tools
sudo ./install.sh check
sudo scripts/diagnose-vps.sh            # what the machine offers or not
sudo scripts/verify-isolation.sh        # the isolation of the tools
```

## An external harness (Claude Code…) uses too much memory or CPU

The server starts harnesses as child processes, in the same systemd unit: their memory counts in the service's `MemoryMax`. By default:

- **a single harness at a time**: the following turns wait for their place;
- **low priority** (`nice 10`), so as not to starve the server;
- **Node heap capped at 256 MB** (`NODE_OPTIONS=--max-old-space-size=256`).

These values are set per harness in the Settings › System panel of external harnesses, under **Allocated resources** (memory of the Node heap, `nice` priority, maximum duration of a turn), or in `config.yaml`:

```yaml
providers:
  claude-code:
    limits: { memory_mb: 384, nice: 10, timeout_secs: 900 }
```

A `NODE_OPTIONS` defined in the provider's `env` wins over `memory_mb`. If the server is still tight, use a native model for everyday tasks and keep the harness for code.

## Installing a harness from the interface

In the same panel, the **Install (npm)** button (or **Update**) installs the CLI in `<data folder>/engines/<type>/` (`npm install --prefix`, without root rights or changes to the system); Kimi, which is not on npm, is installed in a Python venv from its GitHub repository. You need `npm` (or `python3` and `git`) in the service's `PATH`.

When `command` is empty or has the default name (`claude`…), the server uses this copy; an explicit path always wins. The harness's process gets this folder at the head of its `PATH`: its own commands (`which claude`) find the CLI. The native agent's tools (`shell`…) run in the tools daemon, another process that does not see the data folder: the CLI is not in its `PATH`, on purpose.

Deleting a harness erases its token from the vault; deleting the **last** harness of a type also removes `engines/<type>/` (a program installed outside neo, in the `PATH` or at an explicit path, is never touched).

## Still stuck?

Open an [issue](https://github.com/NikkoAKstd/neo/issues) with the version (`neo version`), the relevant logs and the output of `diagnose-vps.sh`. **First remove** keys, names and addresses.
