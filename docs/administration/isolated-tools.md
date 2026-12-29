# The agent's isolated tools

The agent never runs a command from the neo server. A separate program, the **tools daemon** (`neo-toolrunner`), does it under another Linux account, `neo-tools`. It sees neither your keys, nor your conversations, nor the configuration.

The [installer](../installation/vps-linux.md) sets all this up. This page explains what it did and what you can adjust.

## 1. What a tool can do

| Tool | What it does | Approval card by default |
|---|---|---|
| reading files, searching | in the agent's workspace | no |
| `write_file`, `patch_file` | writes in that workspace | yes |
| `shell_exec` | runs a command | yes |
| `execute_code` | runs a Python script, which can call other tools | yes, with the full code |
| `web_fetch` | reads a public page | no |
| `web_search` | searches the web | no |

An *approval card* is the request shown before the action. The rules are changed in [`config.md`](../config/tools.md#tools--isolated-tools).

**Workspace**: one folder per profile, shared by all its conversations. Deleting a conversation deletes no file. Deleting a profile deletes its folder; if that fails, the log says so (`tool workspace of deleted profile … not removed`).

**Limits**: neo limits the memory, the processes and the processor time of each command. By default a command gets half of the memory of the tools daemon, and never less than 256 MiB, 64 processes and one core. The service installed on a VPS has 400 MiB, 320 tasks and one and a half cores, so a command has 256 MiB there: [give it more](#more-memory-for-the-commands) to install or build a project. The file tools have a quota of 200 MiB per workspace.

To change that quota, edit the service's `--quota-bytes` value (it is **not** in `config.yaml`):

```bash
systemctl cat neo-tools          # copy the full ExecStart= line
sudo systemctl edit neo-tools    # under [Service]: an empty "ExecStart=" line, then the full edited line
sudo systemctl restart neo-tools
```

Keep the `--roots-file` and `--network-file` options of the original line: without them, the open folders and the network limit are no longer read.

### More memory for the commands

`npm install` with native modules, `next build` or `cargo build` need more than 256 MiB. The command is then killed, and its output says `the memory limit (256 MiB) was exceeded`. A process limit that is too low shows as `the process limit (64) was reached`.

**First, give memory to the tools daemon.** Each command then gets half of it, with nothing else to set:

| Installation | What to change |
|---|---|
| Linux server | `sudo systemctl edit neo-tools` (example below), then `sudo systemctl restart neo-tools`. With one daemon per profile: `neo-tools@.service`, then restart the daemons |
| Kubernetes | `tools.resources.limits.memory: 4Gi` in `values.yaml`, then `helm upgrade` |
| Docker sandbox | nothing: the commands share three quarters of the sandbox's memory |

```ini
[Service]
MemoryHigh=4G
MemoryMax=4400M
TasksMax=2048
CPUQuota=300%
```

Leave at least 1 GB to the server and the system. This example is also in the archive, `deploy/neo-tools.service.d/limits.conf.example`.

**Then, only if half does not suit you**, choose the limits of one command in `config.yaml` or in Settings › Configuration, and restart the server:

```yaml
tools:
  limits:
    memory_mb: 3072     # MiB; 0: automatic
    processes: 512
    cpu_percent: 200    # two cores
```

A command never gets more memory than the daemon has: raising `memory_mb` alone changes nothing on a VPS whose service still has 400 MiB. These limits apply to `shell_exec`, `execute_code`, `cli_run` and background processes. The agent cannot change them.

Also check the disk: a project's `node_modules` often weighs several hundred MiB ([the tools' disk](#2-the-tools-disk)). A command stops after `tools.shell.timeout_s` (300 s at most): a long installation runs better as a [background process](../config/tools.md#tools--isolated-tools).

## 2. The tools' disk

The quota only counts the file tools: a command can write more. So everything the daemon writes durably is on a **fixed-size** disk, mounted on `/var/lib/neo-tools`. When it is full, it hinders the agent, not the server. The service refuses to start if the mount is missing.

The installer creates it (2 GB, `--tools-disk-size` for another size). By hand:

```bash
sudo fallocate -l 2G /var/lib/neo-tools.img
sudo chmod 0600 /var/lib/neo-tools.img
sudo mkfs.ext4 -q -m 0 /var/lib/neo-tools.img
sudo install -d -m 0700 /var/lib/neo-tools
echo '/var/lib/neo-tools.img /var/lib/neo-tools ext4 loop,nodev,nosuid 0 2' | sudo tee -a /etc/fstab
sudo systemctl daemon-reload && sudo mount /var/lib/neo-tools
sudo chown neo-tools: /var/lib/neo-tools && sudo chmod 0700 /var/lib/neo-tools
```

`findmnt /var/lib/neo-tools` must show the image, including after the machine restarts.

**The mount fails?** Some servers are themselves containers (LXC, OpenVZ) and have no *loop* device. In that case, mount a small partition or a dedicated volume in the same place, with the same line in `/etc/fstab`. Otherwise: `sudo modprobe loop`, then `sudo dmesg | tail`.

### The agents' folders under /home

By default the agents work in `/var/lib/neo-tools`. They can have a home folder like a human user instead:

```bash
sudo apt-get install bindfs
sudo ./install.sh update --agent-homes YOUR_USER
sudo systemctl restart neo-tools
```

| Folder | Agent |
|---|---|
| `/home/neo` | the agent `neo` (the default one, `neo-tools` account) |
| `/home/neo-p-NAME` | the agent `NAME`, when it has its own daemon ([§ 6](#6-one-account-per-agent)) |

- The files stay on the tools' disk: nothing is copied or moved, and the size limit still applies.
- Each daemon sees only its own folder of `/home`.
- `YOUR_USER` reads these folders, **read-only**: it is a `bindfs` view, which changes no right on the files. To change a file, copy it, or use `sudo` under `/var/lib/neo-tools`.
- A folder of `/home` that already exists and is not empty is refused.
- `sudo ./install.sh update --no-agent-homes` goes back; no file is deleted.

Updates keep the setting.

## 3. DNS for the tools

The tools can reach the Internet, but not your private network. The service refuses:

- the machine itself (`127.0.0.0/8`, `::1`), and so the neo server's port;
- private networks (`10/8`, `172.16/12`, `192.168/16`, `fc00::/7`);
- link-local addresses (`169.254/16`, `fe80::/10`), and so the cloud provider's metadata;
- your tailnet (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`).

The only exception: systemd's local resolver (`127.0.0.53` and `127.0.0.54`).

As a result, if `/etc/resolv.conf` points to a **private** DNS resolver, the tools can no longer resolve any name. To find out, from the archive's folder (`~/neo`):

```bash
sudo scripts/diagnose-vps.sh      # section « DNS des outils »
```

If a resolver is reported, there are two solutions:

1. **Preferably**, use `systemd-resolved` or a public resolver: there is then nothing to open.
2. Otherwise, open that single address: `sudo ./install.sh install --allow-resolvers`. The opening also applies to the MCP servers. This is the case for MagicDNS (`100.100.100.100`), when Tailscale writes `/etc/resolv.conf` itself.

By hand, the equivalent is an `IPAddressAllow=<address>/32` line added with `sudo systemctl edit neo-tools`.

**What the installer refuses to open**: an address of the machine itself (`127.0.0.1` of a local `unbound` or `dnsmasq`), because it would give access to the neo server. **What it only opens after confirmation**: another device of the tailnet, and `169.254.x`. Think twice before opening `169.254.169.254`: on some clouds, this address also gives out the machine's credentials.

## 4. Web search and scheduled tasks

These settings go in `/var/lib/neo/config.yaml`, followed by `sudo systemctl restart neo`.

**Web search.** `web_fetch` works as soon as the tools are enabled. `web_search` needs a provider and, most often, its key:

```yaml
web:
  search:
    provider: tavily               # or brave, exa, searxng, duckduckgo
    api_key_env: TAVILY_API_KEY    # the NAME of the variable, never the key
```

The key goes into `/var/lib/neo/.env` (account `neo`, mode `0600`). To add it without leaving it in the terminal's history:

```bash
read -rs -p 'TAVILY_API_KEY: ' K; printf 'TAVILY_API_KEY=%s\n' "$K" | sudo -u neo sh -c 'umask 077; cat >> /var/lib/neo/.env'; unset K
```

**Scheduled tasks.** They only start by themselves if the scheduler is on:

```yaml
cron:
  enabled: true
  approval_timeout_s: 1800   # how long to wait for an approval before refusing
  retention_days: 30         # how long finished runs are kept
```

A task that asks for an approval holds the queue of scheduled tasks until you answer or the delay expires. Conversations go on meanwhile.

**Sub-agents.** `delegation.max_children` sets how many run in parallel (1 to 5, 3 by default).

## 5. Checking and monitoring

```bash
systemctl status neo neo-tools          # state and memory
journalctl -u neo-tools -n 50           # the daemon's log
sudo scripts/verify-isolation.sh        # from ~/neo
```

- "shell_exec is disabled" in the log: the kernel (5.14 at least) or the cgroup delegation is missing. File tools work, commands do not.
- "execute_code is unavailable": install `python3`, then `sudo systemctl restart neo-tools`.
- Failure at startup on `TemporaryFileSystem=/dev/shm`: your version of systemd refuses this line. In `sudo systemctl edit neo-tools`, under `[Service]`, reset `TemporaryFileSystem=` to empty, copy the original line without `/dev/shm`, and add `InaccessiblePaths=/dev/shm`. Then run the check again.

## 6. One account per agent

On a Linux server, each agent has its own tools daemon under its own Linux account (`neo-p-<name>`): the kernel keeps one agent from reading another's files. The `neo` agent (profile `default`) keeps the `neo-tools` account. A new agent gets its account on its first use of a tool.

**Updating an installation that had a single daemon.** `install.sh update` does the change once, with neo stopped for a moment:

- it creates an account for each existing agent;
- it moves each agent's folders (its workspace, the shared workspaces it owns, its code sessions) from `/var/lib/neo-tools/workspaces` to `/var/lib/neo-tools/profiles/<name>`; nothing is deleted;
- it adds `tools.profile_socket` and `tools.provisioner_socket` to `config.yaml` (copy kept as `config.yaml.bak-accounts`).

The single daemon stays, with a warning, if an agent's name is longer than 20 characters or `config.yaml` writes `tools:` on one line.

```bash
sudo ./install.sh update --single-tools-daemon   # keep one daemon for all agents (installation not yet split)
sudo neo-provision-profile --list
sudo neo-provision-profile --remove research     # removes the account AND its files
```

**What it costs.**

- Each active daemon has its own limits (400 MB of memory at most) and does not stop when idle.
- Agent names are limited to 20 characters, and at most 32 agents can have an account.
- A host folder opened with `--tools-root` is open to `neo-tools` only. To open it to an agent: `sudo setfacl -R -m u:neo-p-<name>:rwX <folder>` and `sudo setfacl -R -d -m u:neo-p-<name>:rwX <folder>`, then add a drop-in for `neo-tools@.service` as for `neo-tools`.
- A root service (`neo-provisioner`) creates the accounts when the server asks; its safeguards and its remaining risk are in the [threat model](../fr/contributing/security/threat-model-provisioner.md) (in French).

## 7. Risks to know about

- **The Internet stays open by default.** What a tool can read can leave for a public site, including in the address of a page read by `web_fetch`, which does not ask for approval. To limit the commands: [Network and packages](network-and-packages.md).
- **A command you approve has the daemon's rights.** With a single daemon (`--single-tools-daemon`, or an installation not yet split), a hostile command can read the other profiles' workspaces or stop the daemon. The service's limits protect the neo server.
- **A permanent authorization also applies to scheduled tasks**, so with nobody in front of the screen. Only put in `tools.allow.always` the exact actions you accept in that case.
- **The search provider sees your queries.**

**The full path of the workspace** (`/var/lib/neo-tools/…`) is not a secret: a command sees it, for example with `pwd`. The agent is told to use relative paths. When it still writes `cd <its own folder> && npm test`, neo removes this useless start before asking you: the card shows `npm test`, and an authorization already given for `npm test` applies.

Full analysis (in French): [threat model of the tools](../fr/contributing/security/threat-model-tools.md) and [of the web, code and scheduled tasks](../fr/contributing/security/threat-model-web-code-cron.md).
