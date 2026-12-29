# Running neo on a Linux server

These pages are for the person who has root access to the server. They assume neo is [installed](../installation/vps-linux.md).

| I want to… | Page |
|---|---|
| understand and adjust the agent's tools: limits, disk, DNS, web search, scheduled tasks | [Isolated tools](isolated-tools.md) |
| give the agent a folder of the server | [Host folders](host-folders.md) |
| limit the commands' network, allow `pip install` | [Network and packages](network-and-packages.md) |
| let the agent use `gh` or `git` with a token it never sees | [Commands with credentials](credential-commands.md) |
| connect local MCP servers | [MCP servers](mcp-servers.md) |
| shorten what the model reads of a command's output | [Shortened command output](compact-output.md) |
| check that the isolation holds on my machine | [Checking the isolation](verify-isolation.md) |
| update, back up, restore | [Migration and backups](../migration.md) |
| open neo to a team | [Enterprise mode](../enterprise.md), [high availability](../high-availability.md) |

## The services

| Service | Account | Role | Memory at most |
|---|---|---|---|
| `neo` | `neo` | the server: conversations, models, web interface | 350 MB |
| `neo-tools` | `neo-tools` | the agent's tools: files, commands, code, web reading | 400 MB |
| `neo-mcp` | `neo-mcp` | the local MCP servers | 288 MB |
| `neo-engine` | `neo-engine` | the [external harnesses](../config/tools.md#harnesses-under-a-dedicated-uid-engines), inactive without `--engine` | 768 MB |

`neo-tools`, `neo-mcp` and `neo-engine` only start when first needed.

## Three rules

- **The root account and you decide, not the agent.** Open folders, the network and MCP servers are set in files the agent cannot change.
- **When two settings disagree, the stricter one wins**, between `config.yaml` and the files in `/etc/neo`.
- **Run [the check](verify-isolation.md) again** after every update and after every change described here.

> **Tools as root.** A mode meant for development lets the agent work as root. It is closed by default and must not stay on a server in use: [what it opens and how to remove it](../fr/contributing/security/root-tools.md) (in French).
