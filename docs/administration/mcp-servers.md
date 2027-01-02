# MCP servers on the server

**MCP** (*Model Context Protocol*) is a standard for giving an agent new tools: GitHub, a database, a calendar… There are two kinds of MCP servers:

- **HTTP**: a remote service with an `https://` address. Nothing to install. **Prefer these.**
- **stdio**: a local program that neo starts and watches. It runs in a separate service, `neo-mcp`, under its own account.

The simplest way to add one: **Settings › MCP** in the interface. This page describes the setup by hand and what to know about the service. Everyday use is in [Skills, MCP and memory](../skills.md#2-mcp--model-context-protocol).

## 1. Enabling MCP

In `/var/lib/neo/config.yaml`:

```yaml
mcp:
  enabled: true
mcp_servers:
  github:                       # HTTP
    url: https://api.githubcopilot.com/mcp/
    headers: { Authorization: "Bearer ${GITHUB_TOKEN}" }
  time:                         # stdio
    command: /usr/local/bin/mcp-server-time
    args: ["--local-timezone", "Europe/Paris"]
    env: { LOG_LEVEL: info }
    require_approval: false     # only for a server that does nothing but read
```

Then `sudo systemctl restart neo`. The `neo-mcp` service is already in place, put there by the installer; it starts when first needed.

- `url`: `https` only, without redirects.
- `command`: the **absolute** path of a program.
- Every key: [`config.md`](../config/mcp.md#mcp_servers--defining-mcp-servers).

## 2. Secrets

A secret never goes into `config.yaml`. Write `${NAME}`, and put the value in `/var/lib/neo/.env`:

```bash
read -rs -p 'GITHUB_TOKEN: ' T; printf 'GITHUB_TOKEN=%s\n' "$T" | sudo -u neo sh -c 'umask 077; cat >> /var/lib/neo/.env'; unset T
```

Always go through `env:` or `headers:`. A token written in `args` or in the address would be displayed in clear in the interface. If the variable is missing, only that server is unavailable (`environment variable GITHUB_TOKEN is not set`).

## 3. Installing a stdio server

Install the program once, then give its path:

```bash
sudo npm i -g <package>
command -v <command>       # the path to put in `command`
```

`npx`, `uvx`, `pipx`, `bunx`, `pnpm` and `pnpx` are refused by default: they download code at each start. Two exceptions are possible:

- **an npm package with a fixed version** (`npx -y package@1.2.3`), added through *Settings › MCP › Add an npm server*;
- **all launchers**, if you accept the risk: `sudo ./install.sh install --mcp-allow-launchers` **and** `mcp.allow_launchers: true`.

What a stdio server sees: `PATH`, `LANG`, `HOME` (`/var/lib/neo-mcp/servers/<name>`), `TMPDIR` (`$HOME/tmp`) and its own `env`. It sees neither neo's data, nor the workspaces, nor your private network, nor [the other servers](#8-isolation-between-servers).

Two limits can bother some programs: `/proc/cpuinfo` and `/proc/meminfo` are hidden (in Node, `os.cpus()` is empty), and `os.networkInterfaces()` fails.

## 4. DNS

The service has the same firewall as the tools. If your DNS resolver is private, `sudo ./install.sh install --allow-resolvers` opens it for both. An opening made by hand for `neo-tools` has to be repeated for `neo-mcp`. See [DNS for the tools](isolated-tools.md#3-dns-for-the-tools).

## 5. Memory

At most two stdio servers run at the same time, with 128 MB each (`mcp.max_live`, `mcp.memory_max_mb`). An idle server is stopped after five minutes.

Together, the limits of `neo`, `neo-tools` and `neo-mcp` are a little over 1 GB. On a small server short of memory:

1. prefer HTTP servers;
2. otherwise, set `mcp.max_live: 1` in `config.yaml` and `--max-live 1` in the service's `ExecStart=` line (`sudo systemctl edit neo-mcp`).

If you also use `--mcp-allow-launchers`, put both options in **a single** systemd setting (`--max-live 1 --allow-launchers`): two settings that redefine `ExecStart=` do not add up.

## 6. When changes apply

- A server added or changed: *Settings › MCP*, then a **new** conversation; or `sudo systemctl restart neo`.
- An `mcp.*` setting: a restart is needed.

- A right taken away (server or tool off, agent limited): at the next call, **open conversations included**. See [rights of MCP servers and tools](mcp-permissions.md).

## Each person their own account

An OAuth server has by default **one** account for everyone: whoever authorizes it lends their mailbox, files or tickets to every person whose agent may use the server. In `enterprise` mode, have each person use their own:

```yaml
mcp_servers:
  tickets:
    url: https://tickets.example.com/mcp
    auth: oauth
    accounts: personal      # shared (default) | personal
```

- Each person connects and disconnects in *Settings › Integrations › My connections*. neo's vault is required; tokens are kept there, encrypted.
- A call uses the account of the conversation's owner, and only there. It is refused in rooms, in threads other people write in, in a conversation someone else (an administrator included) has written in until its owner writes again, and in work without an owner. A scheduled task uses its creator's account. There is never a fallback to a shared account.
- The list of the server's tools is learned when the first person connects. Your rights per tool and per agent apply to everyone.
- A disabled login's accounts are no longer used; erasing a person revokes and deletes their tokens. The audit log notes whose account was used, for which server and tool. In `enterprise` mode, an approval card of a connector says whose access will be used: the person's account, or the server's shared access.
- A host refused at sign-in is allowed by an administrator (`mcp.oauth.allowed_hosts`).
- Server log and Settings show one server; `client_credentials` and programs (stdio) stay shared.

A connector that takes a **token** rather than a sign-in (a forge, a deployment service): put `${PERSONAL_TOKEN}` in its header, and each person saves their own token in *My connections*.

```yaml
mcp_servers:
  forge:
    url: https://forge.example.com/mcp
    headers:
      Authorization: "Bearer ${PERSONAL_TOKEN}"
    accounts: personal
```

The token is kept in neo's vault, never shown again and hidden from the logs. Without it, a call is refused; there is no fallback to a shared token. neo tries it as soon as it is saved, and says what the connector answered if it does not accept it; it is kept either way. The account and rights it gives are not shown.

## Files a connector sends back

An image, a sound, a file or a resource that a tool returns is written to the conversation's workspace, under `connectors/<server>/`, and the agent gets its path (a short text file is also given as it is). A result longer than 50 KiB is cut for the agent, and the whole of it is kept in a file. The type comes from the content, the name is cleaned, nothing is opened or run, known secrets are masked in texts, and a file is at most 10 MiB (20 MiB per result). Without a workspace that can be written, the agent is told why. Links are not followed: the agent gets the name, type, size and address of a linked file, and can ask the connector for it. Nothing is shown in the conversation yet. In the web conversation, these files appear under the tool that got them: an image is shown, and each file can be downloaded.

## 7. Checking

```bash
sudo ./install.sh check                              # service, account, folder
sudo scripts/verify-isolation.sh 16 17 18 19 20 21   # needs python3
sudo scripts/diagnose-vps.sh                         # section « Démon MCP »
```

`mcp_cgroup_failed` in `journalctl -u neo-mcp`: no stdio server will be able to start. You need a kernel 5.14 or later and cgroup delegation.

Then, in the interface: test the server (the list of its tools appears), enable it, open a new conversation and ask for an action. An approval card must appear.

## 8. Isolation between servers

Each stdio server runs in a boundary of its own, set by the kernel (Landlock) before its first instruction. It needs no setting and no extra privilege. What the boundary holds back depends on the kernel, and neo says what it got:

| Level | Kernel | What another server can do to it |
|---|---|---|
| `full` | Linux 6.12 or later (x86-64, ARM64) | nothing below |
| `partial` | Linux 5.13 to 6.11, or another processor | stop it or send it a signal; not read its files, secrets or memory |
| `shared` | no Landlock | read its files, its secrets and its memory, stop it |

The level is shown in **Settings › MCP › Effective grants**, in the `isolation` field of `GET /api/mcp/servers` and in the log of the service (`journalctl -u neo-mcp`). `uname -r` gives your kernel; `cat /sys/kernel/security/lsm` must contain `landlock`.

With `full` or `partial`, a server:

- reads and writes **its own folder** only, and reads what the service account can read elsewhere (the system, its program), never the folder of another server;
- cannot read the environment, the memory or the open files of another server;
- cannot leave its limits of memory, CPU and processes, nor change those of another.

**To refuse a weaker level**, set `mcp.require_isolation: true`: a stdio server then starts only with `full`. By default it starts with what the kernel gives.

### Folders of a server

```yaml
mcp_servers:
  notes:
    command: /usr/local/bin/notes-mcp
    files:
      read: [/srv/docs]       # the system folders and this one, nothing else
      write: [/srv/notes]     # read and write
```

- `read` absent: everything the service account can read. `read: []`: the system folders only (`/usr`, `/etc`, `/opt`…). If the program lives elsewhere, add its folder.
- `write`: the service itself must be allowed to write there too: `sudo systemctl edit neo-mcp`, then `ReadWritePaths=/srv/notes` under `[Service]`, and give the folder to `neo-mcp`. Two servers that receive the same folder share it.
- A folder that does not exist, or that can never be granted (the one of another server, `/proc`, the cgroups), stops the start; the log of `neo-mcp` names it.
- Without Landlock, a server with `files` is **not started**.

### After the update

`/tmp` was shared by all the servers: they can still read it, no longer write to it. Programs that follow `TMPDIR` (almost all of them) use their own folder. For one that insists on `/tmp`, set `files: { write: [/tmp] }`. The files a server leaves in its `tmp` are not removed for it.

Where `/proc` shows all processes (systemd older than 247, a container of your own), a program started **by** a server cannot read its own `/proc/self`.

On Linux 5.13 to 5.18, a program cannot move a file from one folder to another by renaming it; most copy it instead.

### What the boundary does not do

- The servers keep the same account (`neo-mcp`). The boundary is that of the kernel: a flaw in it, or root on the machine, opens everything.
- A server that opens a Unix socket in a folder can be joined by another one that knows its path.
- A server can change the permissions or the dates of a file of the account that it can neither read nor write.
- The network is the same for all: open to the Internet, or cut by [`network: false`](mcp-permissions.md#network-false).

## 9. Risks to know about

- Their access to the neo server is closed by the service's firewall alone.
- Forbidding launchers is a good habit, not a barrier: an interpreter (`python3`, `node`) can get around it.
- Their folder, `/var/lib/neo-mcp`, has no maximum size.
- Secrets are in clear in the service's memory while it runs.

Full analysis: [threat model of skills, MCP and memory](../fr/contributing/security/threat-model-skills-mcp-memory.md) (in French).
