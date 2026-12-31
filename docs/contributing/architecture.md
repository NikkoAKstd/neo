# Architecture

neo is an AI agent server. It talks to the models, keeps the conversations and has risky actions run by separate processes. This page describes its components, their boundaries and the path of a message.

## 1. Overview

```text
browser, phone, editor                  terminal
        │  WebSocket + REST                │  in the same process
        ▼                                  ▼
   neo-server ◄──── same assembly ─────► neo (CLI)
        │
        ├── models: OpenRouter, OpenAI, Anthropic, Ollama…
        ├── database: SQLite (default) or PostgreSQL
        │
        ├── /run/neo/tools.sock ──► neo-toolrunner   files, commands, web         (account neo-tools)
        └── /run/neo/mcp.sock ────► neo-toolrunner   stdio MCP servers            (account neo-mcp)
```

The repository:

| Folder | Content |
|---|---|
| `crates/` | the Rust code: eleven crates (§2) |
| `web/` | the web interface (Next.js, static export served by `neo-server`) |
| `editors/vscode/` | the VS Code extension |
| `deploy/` | installers, systemd services, Kubernetes, Docker Sandboxes |
| `scripts/` | checks, releases, screenshots, diagnosis |
| `site/` | the documentation site, built from `docs/` |
| `tests/contract/` | recorded exchanges that serve as a reference for the protocol |
| `docs/` | the documentation |

## 2. The crates

| Crate | Role |
|---|---|
| `neo-protocol` | JSON-RPC frames, error codes, events |
| `neo-core` | agent loop, `Tool` and `Approval` traits, approval policy, context, costs |
| `neo-tools` | client of the daemons, and the `neo-toolrunner` daemon (file confinement, cgroups, network) |
| `neo-store` | database, migrations, reading `config.yaml` |
| `neo-extensions` | skills, memory, MCP client |
| `neo-plugins` | discovering, analyzing and installing plugins; runs nothing |
| `neo-desktop` | screen, mouse and keyboard, for the agent's desktop and `neo computer share` |
| `neo-server` | assembles everything: REST routes, WebSocket, scheduled tasks, sub-agents, authentication |
| `neo-cli` | the `neo` binary; reuses the server's assembly |
| `neo-gate` | the sign-in page of the `docker compose` install: passkeys, sessions, invitations; depends on no internal crate |
| `neo-testkit` | fake model and contract checks, for the tests |

### Dependency rules

`crates/testkit/tests/architecture.rs` checks them at every test run:

- `neo-protocol` depends on no internal crate;
- `neo-core` only depends on `neo-protocol`;
- `neo-extensions` only depends on `neo-core` and `neo-protocol`;
- `neo-plugins` depends neither on `server`, `cli`, `tools` nor `extensions`;
- only `neo-cli` may depend on `neo-server`; no crate depends on `neo-cli`;
- `neo-testkit` is only used for tests.

The allowed graph:

```mermaid
graph TD
    protocol[neo-protocol] --> core[neo-core]
    protocol --> extensions[neo-extensions]
    protocol --> plugins[neo-plugins]
    protocol --> store[neo-store]
    protocol --> tools[neo-tools]

    core --> extensions
    core --> store
    core --> plugins

    extensions --> server[neo-server]
    store --> server
    plugins --> server
    tools --> server

    server --> cli[neo-cli]
```

```bash
cargo test -p neo-testkit workspace_dependency_rules
```

## 3. The path of a message

```mermaid
sequenceDiagram
    participant Client
    participant Server
    participant Model
    participant Daemon

    Client->>Server: prompt.submit
    Server->>Model: conversation + tools
    Model-->>Server: tool call
    alt risky action
        Server->>Client: approval card
        Client-->>Server: approval.respond (once, session, always or deny)
    end
    Server->>Daemon: exec, one JSON line on the socket
    Daemon->>Daemon: path confinement, cgroup, network
    Daemon-->>Server: result or error
    Server->>Model: result
    Model-->>Server: answer
    Server-->>Client: message.delta, then message.complete
```

The full contract, in French: [methods and routes](../fr/contributing/contract/README.md), [recorded shapes](../fr/contributing/contract/tier1.md).

## 4. Trust boundaries

The server holds the secrets. The actions driven by the model run elsewhere, under other accounts.

| Service | Account | What it does | Secrets |
|---|---|---|---|
| `neo.service` | `neo` | conversations, models, approvals | model keys, `.env`, vault |
| `neo-tools.service` | `neo-tools` | files, `shell_exec`, `execute_code`, web | none (allow-listed environment) |
| `neo-mcp.service` | `neo-mcp` | stdio MCP servers, one cgroup and one Landlock domain each | those of the configured MCP servers |
| `neo-engine.service` (optional) | `neo-engine` | external harnesses (Claude Code, Codex…) | their own credentials |

Layered defenses:

- **files**: `openat2` forbids leaving the workspace; `InaccessiblePaths=` hides the server's data;
- **network**: `IPAddressDeny=` cuts off the loopback, private networks and the tailnet; `tools.network` narrows each command further;
- **resources**: one cgroup per call, with bounded memory, processes and duration;
- **processes**: `ProtectProc=` and `ProcSubset=pid` hide the other services;
- **secrets**: written `${NAME}` in the configuration, resolved by the server, masked in the answers.

Threats, evidence and remaining risks: [threat models](../fr/contributing/security/README.md) (in French). Checking a real machine: `sudo scripts/verify-isolation.sh` (33 criteria, [how to use it](../administration/verify-isolation.md)).

## 5. Data

The data folder (`$NEO_HOME`, otherwise `~/.neo`) contains `config.yaml`, `.env`, the `neo.db` database, `skills/`, `memories/`, `profiles/` and `plugins/`.

- The database is SQLite by default. PostgreSQL is for [high availability](../high-availability.md).
- Migrations are in `crates/store/migrations/`; those of PostgreSQL in `postgres/`. They apply at startup, one way only.
- A setting made in the interface (skill, MCP server, tool set enabled) goes in the `extension_state` table. It wins over `config.yaml`.

## 6. Configuration

A single file, `config.yaml`, read at startup by `crates/store/src/config*.rs`. An unknown key stops the startup. A profile can replace keys in `profiles/<name>/config.yaml`, without ever widening its rights.

The **floor** is the list of sections that the agent's `config` tool cannot change, even with an approval: authentication, tools, network, approvals, plugins… A new key that affects security must be part of it.

Reference: [`config.yaml`](../config.md).

## 7. What is frozen when a session is created

1. the tools offered to the model;
2. the index of the enabled skills;
3. a snapshot of the memory;
4. the MCP tools of the enabled servers;
5. the profile's rights policy.

Changing a setting therefore only affects the **following** sessions. This is intended: the beginning of the prompt stays identical from one turn to the next, which preserves the providers' cache, and a session does not gain rights along the way.

Anything that changes from one turn to the next (recalled memory, plan mode, the notice of a limit) goes in `ChatRequest.notes`, written after the cached part, never in the system message: one changed character at the beginning makes the provider bill the whole conversation again at full price. `crates/core/tests/prompt_cache.rs` replays that cache and fails if a new note breaks it.

## 8. Code mode (`crates/server/src/code/`)

A code session is linked to a GitHub or GitLab repository, a branch and an environment. Its folder is disposable.

A repository is written `owner/name` (GitHub) or `gitlab:group/…/name` (GitLab), in the database as on the screen. `forge.rs` chooses the client from this name: `github.rs`, `pull.rs` and `issues.rs`, or `gitlab.rs`. An access carries its forge, and a repository of the other one is refused to it. The rest of the mode only knows common types.

| Step | Who does it |
|---|---|
| **Clone** | The server runs `git` in a temporary bare repository (the token is only in the environment of that `git`), then sends the result to the daemon, which unpacks it in a separate workspace (`c_…`) |
| **Work** | The agent commits in its shell, without access to the forge |
| **Push, PR** | The daemon returns a *bundle*; the server checks it object by object, refuses a commit that contains a secret of the environment, then pushes. The `code_remote` tool and the buttons go through the same path |
| **Following the PR** | `watch.rs`: a loop of the server reads the PR or MR every `code.watch.interval_s`; what is new becomes a turn of the agent, which reads the details with `code_review`. The turn's message never repeats a text from the forge; that text arrives through the tool, marked as untrusted. Only authors who can write to the repository are read |
| **Reviewing a PR** | `review.rs`: the clone takes `refs/pull/N/head` (or `refs/merge-requests/N/head`). The agent has `code_review` and `review_comments`, which only writes a draft in the database (`code_reviews`), and not `code_remote`. Each line is checked against the forge's diff. Sending is a call from the person (`code.review.send`): one *review* on GitHub, one discussion per comment on GitLab |
| **End** | The workspace is deleted, unless there is work not pushed and the person has not confirmed |

The environment (`e_…`) is the only thing kept: network (it narrows `tools.network`, never widens it), variables, script, package folder and `HOME`. Its secrets are in the vault; they join the commands' environment and are masked in the tools' output (value, base64, hexadecimal, URL). The masking is not a barrier against a command that deliberately transforms the value.

## 9. Sub-agents and scheduled tasks

| Subject | Details |
|---|---|
| **Delegation** | `delegate_task`: 1 to 5 tasks in parallel (`delegation.max_children`, 3 by default), a single level. A sub-agent has neither `delegate_task`, `clarify`, `execute_code`, the memory nor the MCP tools |
| **Dispatch** (Matrix mode) | `fan_out` (`crates/server/src/fan_out/`): up to 6 phases, one agent per item then per result, 6 at a time, 60 at most (`delegation.fan_out`); only offered if the person turned the mode on (session or message); only the synthesis of the last phase comes back. On the server, a run is saved as it goes (`fan_out/saved.rs`, tables `fan_out_runs` and `fan_out_agents`, until its report is delivered) and resumed at startup. Displayed name: `neo_core::fan_out::NAME` and `FAN_NAME` (`web/src/lib/fanOut.ts`); the identifiers stay `fan_out` |
| **Exploration** | `explore` (`crates/server/src/subagents/explore.rs`): a read-only sub-agent answers in the same turn; only its answer enters the conversation, its tokens count in it. Allowed in plan mode |
| **Custom agents** | `<data folder>/agents/*.md`: role, tools, model; named by `delegate_task {agent}` (see [`cli.md`](../cli/customize.md#custom-agents)) |
| **Approvals** | a sub-agent's card is displayed in the parent session |
| **Scheduled tasks** | each run is a `source: "cron"` session. A waiting card frees the slot, then expires (30 minutes by default) |

## 10. Memory

Limits of the services on a Linux server: 350 MB for the server, 400 MB for the tools, 288 MB for MCP. Their sum exceeds 1 GB: on a small machine, prefer MCP servers in HTTP, or `mcp.max_live: 1`.

Load tests: `crates/server/tests/soak_tools.rs` (Linux, privileged container).

## 11. Tests

| What | Command |
|---|---|
| everything CI checks | `scripts/ci-local.sh` |
| dependency rules | `cargo test -p neo-testkit workspace_dependency_rules` |
| daemon and confinement, on Linux | `scripts/linux-test.sh --privileged` |
| isolation on a real server | `sudo scripts/verify-isolation.sh` |

Details: [checks and releases](ci-cd.md).

## 12. Going further

- [Architecture decisions](../fr/contributing/adr/README.md) and [design notes](../fr/contributing/notes/README.md) (in French)
- [Installation](../installation/README.md) and [administration](../administration/README.md)
