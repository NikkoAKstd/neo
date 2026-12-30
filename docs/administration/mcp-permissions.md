# Rights of MCP servers and tools

What an MCP server and its tools may do is written in the configuration, never in what the server says of itself: its descriptions and hints (`readOnlyHint`…) are shown, they grant nothing. This page is the whole model: what is granted by default, what wins when two rules disagree, and how to take a right back.

**Settings › MCP › Effective grants**, under each server, shows the result and the key that decides each line. `GET /api/mcp/servers` returns the same thing in `grants`. The names of secrets are shown, never their values.

![Settings: the grants of an MCP server](../assets/screenshots/web/settings-mcp-grants-en.png)

## What a server gets

| Capability | By default | Key |
|---|---|---|
| Exist | no server | `mcp.enabled`, `mcp_servers.<name>` |
| Run a program | refused for `npx`, `uvx`… | `command`, [launchers](mcp-servers.md#3-installing-a-stdio-server) |
| Files (stdio) | its own folder, `/var/lib/neo-mcp/servers/<name>` | [`files`](mcp-servers.md#folders-of-a-server): folders to read, folders to write |
| Other stdio servers | out of reach, [as far as the kernel allows](mcp-servers.md#8-isolation-between-servers) | `mcp.require_isolation: true` refuses a weaker kernel |
| Network (stdio) | the Internet, not your private network | `network: false` cuts it entirely |
| Secrets | none | `env`, `headers`: `${NAME}`, one by one |
| Ask the person a question | no | `elicitation` |
| Call the model | no | `sampling`, with a card each time |
| Time, memory, size of replies | 120 s, 128 MB, 50 KB | `timeout_s`, `mcp.call_timeout_s`, `mcp.memory_max_mb` |

A server declared by a **plugin** gets less: a card per call always, no OAuth, no question, no sampling, no folder to write, and no tool exempted from the card.

## What a tool gets

The first rule that applies decides:

1. `tools.exclude`: **off**, for everyone.
2. `tools.include` is not empty and does not name it: **off**.
3. `tools.ask`: a card **at each call**, unless cards are turned off for everything ([`approvals`](../config/tools.md#approvals--when-to-ask-for-approval)). « Always » is not offered, and what was granted earlier no longer counts.
4. `tools.allow`: **no card**.
5. otherwise the server's rule, `require_approval`: a card (the default), or none.

```yaml
mcp_servers:
  notes:
    command: /usr/local/bin/notes-mcp
    network: false            # nothing to reach, not even the machine itself
    files:
      read: [/srv/docs]       # the system folders and this one, nothing else
    tools:
      exclude: [wipe]         # nobody
      ask: [delete_note]      # a card each time
      allow: [search]         # never a card
```

A tool in both `ask` and `allow` makes the server unavailable, with the reason, until you choose. A tool that appears one day in the server follows rule 5, and a tool **changed** since its approval is held back until you approve it again.

## Who gets it

A tool reaches an agent when every level lets it through; each can only narrow the one before: the server and its tools, then `mcp.agent_tools.<agent>` (administrator), then `tools.mcp_tools` in the agent's own profile. An agent that declares its own `mcp_servers` has those and only those, and nobody else has them. Sub-agents get no MCP tool. Details: [per tool and per agent](../config/mcp.md#mcp-tools-per-tool-and-per-agent).

## Taking a right back

It applies **at the next call, even in a conversation already open**: neo judges the rights again at the moment of each call, after the card if there is one: the answer may have taken minutes. The agent is told that the tool is not granted; the refusal goes to the audit log (`mcp.tool.call`, `denied`, with the reason `server_off`, `server_gone`, `tool_off` or `not_this_agent`), and every change of a right is recorded too (`mcp.server.*`, `mcp.agent.tools`).

- A call **already running** ends normally or at its time limit; its result comes back. The next one is refused. To stop it at once, stop the turn.
- A right **added** reaches new conversations: an open one keeps its list of tools.
- A conversation, an agent or a list that cannot be read gives no right.

**Changing a secret** does not touch the configuration: replace its value in the interface (or `PUT /api/env`) and the server gets the new one at its next start, at once. A value written in `.env` wins over it and is read when neo starts: change it there, then restart neo. Then revoke the old one at its publisher.

## `network: false`

The program is started in an empty network namespace. It is for programs already installed: a launcher that downloads at each start is refused with it. The service must be allowed to create such a namespace:

```bash
sudo systemctl edit neo-mcp      # add the two lines below
```

```ini
[Service]
RestrictNamespaces=user net
```

Without it the server is **not started**, and says why; it never runs with the network by default. The cost: programs of this service can then create namespaces of their own, which exposes more of the kernel. If that is not acceptable, leave the service as it is and do not use `network: false`.

## What is not covered

- **On an old kernel**, stdio servers are less apart than said here: **Effective grants** shows it on the line *Isolation*, and [this table](mcp-servers.md#8-isolation-between-servers) says what is missing. Without isolation, do not put a doubtful server next to one that holds a precious token.
- The network is not granted host by host: a server has the Internet, or nothing.
- A remote server does what it wants with what it is sent. neo decides which calls leave, not what happens there.

## Servers you already have

Nothing changes for them: `network` is `true`, `files`, `ask` and `allow` are empty, `require_approval` keeps its value. Two things are stricter: turning off a tool or a server also applies to open conversations, and a stdio server no longer writes outside its own folder, [`/tmp` included](mcp-servers.md#after-the-update).

To tighten without breaking anything: read **Effective grants**, move the tools that write or delete to `ask`, put the ones that only read in `allow`, set `require_approval: true` back on the server, then try `network: false` on programs that have no need of it, and **Test**.
