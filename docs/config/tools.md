# Tools and approvals

What the agent may run, and when it has to ask. [All the sections](../config.md).

## `tools` — Isolated tools

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | **Turn the tools on** (files, shell, web, code). Requires an active `neo-tools.service`. |
| `socket` | `String` | `"/run/neo/tools.sock"` | Unix socket of the tools daemon |
| `root_socket` | `String?` | `null` | **Development only.** Socket of the **root** tools daemon (`neo-tools-root.socket`). See [root tools](../fr/contributing/security/root-tools.md) (in French) |
| `root_profiles` | `Vec<String>` | `[]` | **Development only.** Profiles whose shell and files run as **root** on the host (e.g. `[default]`). Empty: none. Requires `root_socket`; 8 profiles at most. Never changeable by the agent or by `config.set` |
| `approval_timeout_s` | `u32` | `300` | Time to answer a card (10..600) |
| `max_rounds` | `usize` | `50` | Tool rounds at most per turn (1..200) |
| `max_turn_s` | `u64` | `1800` | Maximum duration of a turn (s) before it is cancelled ("turn exceeded the maximum duration"), 60..14400: a protection, not a constraint. The time spent waiting for an approval or an answer does not count. Applied when the server restarts |
| `max_turns_share` | `usize` | `0` | The largest part of the slots one person may hold, in percent (0..100); `0`: all of them. With `max_turns_per_person` or a group's limit, the lower one applies; one slot at least. |
| `max_turns_per_person` | `usize` | `0` | Turns one person may have running at once (0..64); `0`: no limit. Their next ones wait while the others pass, and they are told it is their own limit. The server's own work is not limited. Applied when the server restarts. |
| `max_waiting_per_person` | `usize` | `0` | Messages one person may have waiting for a slot (0..1000); `0`: no limit of their own. Beyond, their new message is refused at once and they are told it is their own limit. |
| `max_concurrent_turns` | `usize` | `2` | Turns running at once on the whole server (1..64): the chat, the Kanban, scheduled jobs and rooms share these slots, a person's message first. A turn that waits for an approval or an answer gives its slot back. Applied when the server restarts. How to choose: [capacity](../capacity.md). |
| `max_waiting_turns` | `usize` | `100` | Messages that may wait for one of these slots (1..1000). Beyond, a new message is refused at once with an explanation, and nothing is written. Scheduled jobs and the other background turns have as much room of their own. Applied when the server restarts |
| `shell.timeout_s` | `u32` | `60` | Time limit of a shell command (1..300) |
| `shell.compact_output` | `bool` | `true` | Shortens the output of common commands (tests, builds, git…) before the model reads it, with rtk when it is installed. See [compact-output.md](../administration/compact-output.md) |
| `limits.memory_mb` | `u64` | `0` | Memory of one command, in MiB (64..1048576); beyond it the command is stopped. `0`: half of the memory of the tools daemon, 256 at least. Never more than the daemon has: [more memory for the commands](../administration/isolated-tools.md#more-memory-for-the-commands) |
| `limits.processes` | `u64` | `0` | Processes and threads of one command (16..32768). `0`: depending on the memory, 64 at least |
| `limits.cpu_percent` | `u64` | `0` | Processor time of one command, in percent of one core (10..25600; 200: two cores). `0`: half of the cores, one at least |
| `code_intel.enabled` | `bool` | `false` | Offers `code_intel`: where a name is defined or used, and syntax errors, from an index of the code. Read-only. See [code-intelligence.md](../code-intelligence.md) |
| `code_intel.language_server` | `bool` | `false` | Only where the tools run on your machine (`neo acp`, `neo --tools local`): ask rust-analyzer first. It may run code of the repository: trusted repositories only |
| `lazy` | `Vec<String>` | seven tools | Tools not described to the model at each call, which saves about 3,000 tokens: it finds them with `tool_search` when it needs them. By default `artifact_live`, `cronjob_manage`, `interview`, `session_search`, `send_message`, `skill_create`, `skill_manage`; `[]`: every tool is described |
| `allow.always` | `Vec<String>` | `[]` | Approvals granted for good (64 at most). Filled by "always" on a card; each key is worth one exact action, **including in scheduled tasks**, with nobody in front of the screen |

The agent does not have to read a long file whole: `read_file` can list what it defines (functions, types, sections, with their lines), then read only one of them. It works on Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, Ruby, PHP and Markdown, without a setting. On neo's own code, such a list is about 8 % of the size of the files.

What the tools send back is kept short, without a setting: a search writes the path of each file once, above its lines, and a file read again a moment later, unchanged, is answered by a line that says so (the agent gets the text again if it asks again, or if it has changed a file since).

`tools.share_socket` (`/run/neo-share/share.sock`, written by the installer): the [share folder](../administration/host-folders.md). Host folders (`tools.roots`): [host-folders.md](../administration/host-folders.md). Network and packages (`tools.network`, `tools.packages`): [network-and-packages.md](../administration/network-and-packages.md). One daemon per profile (`tools.profile_socket`): [isolated-tools.md](../administration/isolated-tools.md).

> The workspace quota (200 MiB per profile) is **not** in this file: it is `--quota-bytes` in the `neo-tools` service (see [isolated-tools.md](../administration/isolated-tools.md)).

## `approvals` — When to ask for approval

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `mode` | `String` | `manual` | `manual`: a card for each risky action. `smart`: a card only if a dangerous pattern is recognized. `off`: no card, except the safety floor |
| `deny` | `[String]` | `[]` | Commands always refused, without a card (patterns with `*`, 64 at most) |
| `allow` | `[String]` | `[]` | Commands always accepted (exact text or pattern), after the floor |
| `cron_mode` | `String` | `card` | For tasks with nobody in front of the screen: `card`, `smart`, `deny` (recommended) or `approve` |
| `suggest_rules` | `bool` | `true` | When someone keeps accepting the same command, suggest that they [stop being asked](../web/chat.md#approvals). `false`: the rules already accepted no longer apply either |

## Harnesses under a dedicated uid (`engines`)

By default, an external harness is started by the server, under its uid, and only an administrator can use it. The `engines:` section (reserved for a human: floor of the `config` tool, never changeable by the agent) runs it in a separate daemon, under the uid `neo-engine`, which sees neither the vault, nor the database, nor the server's sessions.

```yaml
engines:
  sandbox: true                              # default false: the harness runs in neo-toolrunner --engine
  socket: /run/neo/engine.sock       # default; under Kubernetes: /run/neo-engine/engine.sock
  allow_operators: false                     # true: operators (never readers) can use it too; requires sandbox
```

- With `sandbox: true`, the provider's `command:` is a **bare name** (`claude`) that the daemon looks for in its own folders; the CLI installed from the application (under the server's data) is not used. Install it for the uid `neo-engine` (see `deploy/neo-engine.service`).
- The working folder is a root declared **`rw`** to the daemon (`/etc/neo/engine-roots`, or `--root`) that matches the session's `cwd`, otherwise a private space per session. A `ro` root is refused to the harness.
- `limits.timeout_secs` is capped at 7200 s in this mode (0 means 7200 s); `limits.memory_mb` sets `NODE_OPTIONS` and the sub-cgroup takes four times that (at least 1 GiB).
- Installation: `sudo deploy/install.sh --engine` (VPS), `engine.enabled: true` of the Helm chart (Kubernetes). Threat model, limits and what has not been verified: [harnesses' threat model](../fr/contributing/security/threat-model-engine.md) (in French).
