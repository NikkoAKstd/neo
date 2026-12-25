# Giving another agent access to neo

Claude Code, Cursor, VS Code, Codex: when you work with another agent, it knows nothing of what you told neo. `neo mcp serve` lets it **read** that, through the [Model Context Protocol](https://modelcontextprotocol.io): "find what we decided in neo about the migration", "look up the notice period in the documents of my Home project".

![CLI: neo mcp serve --help](assets/screenshots/cli/mcp-serve.png)

With `--write`, it can also **add** a task, a comment or a memory, and [asks for your approval each time](#letting-it-add-tasks-and-memories).

## Connecting it

There is no service to start: the agent runs the command itself, and stops it when it stops.

**Claude Code**

```bash
claude mcp add --scope user neo -- neo mcp serve
```

**Codex**

```bash
codex mcp add neo -- neo mcp serve
```

**Cursor** (`~/.cursor/mcp.json`)

```json
{ "mcpServers": { "neo": { "command": "neo", "args": ["mcp", "serve"] } } }
```

**VS Code** (`.vscode/mcp.json`)

```json
{ "servers": { "neo": { "type": "stdio", "command": "neo", "args": ["mcp", "serve"] } } }
```

If the agent cannot find `neo`, give its full path (`command -v neo`).

### Your neo runs on a server

Add its address: the command runs on your machine and reads the neo over there, with **your** account.

```bash
claude mcp add --scope user neo -- neo mcp serve --server https://neo.<tailnet>.ts.net
```

- **Tailscale**: nothing else to do, as for [`neo --server`](cli.md#remote-server--neo---server).
- **Company SSO**: sign in once in a terminal first (`neo --server <address>`), then again every 12 hours. The administrator must have [opened these routes](installation/kubernetes-sso.md#opening-routes-beyond-the-sign-in-page).

## What the agent can read

| Group | Tools |
|---|---|
| `conversations` | `search_conversations`, `list_conversations`, `read_conversation` |
| `memory` | `read_memory`: `MEMORY.md` and `USER.md` |
| `documents` | `list_projects`, `search_documents`: the [passages of a project's documents](documents.md), with the file and the page |
| `tasks` | `list_tasks`, `read_task`: the task board |

**Nothing is written** unless you add `--write`: none of these tools changes neo, sends a message or calls a model.

## Letting it add tasks and memories

"Add a task in neo to call the plumber back", "remember in neo that I deploy on Fridays": add `--write` to the command.

```bash
claude mcp add --scope user neo -- neo mcp serve --write
```

| Group | Additional tools |
|---|---|
| `memory` | `remember`: one more line in `MEMORY.md` or `USER.md` |
| `tasks` | `add_task`: a task, which waits in "To do" unless you ask for an agent to take it; `comment_task`: a comment on a task |

**You approve each addition.** The agent cannot answer for you: its program (Claude Code, Cursor…) shows you the whole text, and nothing is written without your "accept". A refusal, a closed question or five minutes without an answer, and nothing is written.

- The program must be able to ask a question on behalf of an MCP server (the protocol's *elicitation*). If it cannot, the tool tells the agent so and writes nothing.
- Read before accepting, especially a memory: every new neo conversation starts with it.
- Nothing is changed or erased this way: these tools add, the rest is done in neo.
- Without `--server`, a task to be taken right away waits until neo's server runs.

## Limiting

| Option | Effect |
|---|---|
| `--write` | adds the tools that write, for the groups offered |
| `--only documents,tasks` | offers only these groups; the other tools do not exist for the agent |
| `-p work` | the conversations, memory and projects of this profile. By default: the `default` profile, never the others. The task board is shared by all profiles |

**What the agent reads goes to its model's provider.** This is the difference with neo, where you chose yours. If your memory or your conversations must not go there, limit with `--only`, or keep them in a separate profile. The keys and passwords neo recognizes are masked; do not count on it for the rest.

## Limits

- Searching documents needs the tools daemon (`tools.enabled`) and a project with a shared workspace or a folder open to neo ([documents](documents.md)). Without it, the tool says so.
- An answer is at most 40,000 characters, a message 6,000. `read_conversation` returns the latest messages and says how to read the earlier ones.
- A text to add is at most 2,000 characters: you must be able to read all of it before accepting.
- `neo mcp serve` speaks over standard input and output, not HTTP.

What protects your data, and what remains up to you: [threat model](fr/contributing/security/threat-model-mcp-server.md) (in French).
