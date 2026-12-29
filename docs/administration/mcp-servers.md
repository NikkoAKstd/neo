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

What a stdio server sees: `PATH`, `LANG`, `HOME` (`/var/lib/neo-mcp/servers/<name>`) and its own `env`. It sees neither neo's data, nor the workspaces, nor your private network.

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

## 7. Checking

```bash
sudo ./install.sh check                              # service, account, folder
sudo scripts/verify-isolation.sh 16 17 18 19 20 21   # needs python3
sudo scripts/diagnose-vps.sh                         # section « Démon MCP »
```

`mcp_cgroup_failed` in `journalctl -u neo-mcp`: no stdio server will be able to start. You need a kernel 5.14 or later and cgroup delegation.

Then, in the interface: test the server (the list of its tools appears), enable it, open a new conversation and ask for an action. An approval card must appear.

## 8. Risks to know about

- **stdio servers share the same account** and can read each other's secrets. Do not put a doubtful server next to one that holds a precious token.
- Their access to the neo server is closed by the service's firewall alone.
- Forbidding launchers is a good habit, not a barrier: an interpreter (`python3`, `node`) can get around it.
- Their folder, `/var/lib/neo-mcp`, has no maximum size.
- Secrets are in clear in the service's memory while it runs.

Full analysis: [threat model of skills, MCP and memory](../fr/contributing/security/threat-model-skills-mcp-memory.md) (in French).
