# Sub-agents, memory and skills

What the agents share, remember and learn. [All the sections](../config.md).

## `delegation` — Sub-agents

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `max_children` | `u8` | `3` | Sub-agents running in parallel at most (1..5) |
| `max_rounds` | `usize` | `50` | Tool rounds at most per sub-agent (1..200) |
| `child_timeout_s` | `u64` | `600` | Longest a sub-agent may run, in seconds (60..14400), Matrix mode's included: beyond that it is stopped. Config floor (cost). Restart required |
| `llm_concurrency` | `usize` | `2` | Model calls sub-agents make at once, on the whole server (1..16); Matrix mode has its own limit, `fan_out.concurrency`. Time spent waiting counts in `child_timeout_s`. Config floor (cost). Restart required |
| `explore_rounds` | `usize` | `25` | Tool rounds of one `explore` (1..200), never above `max_rounds`. Config floor (cost). Restart required |
| `worktrees` | `bool` | `false` | A sub-agent can work in its own Git copy (*worktree*), with a card each time. Configuration floor |
| `fallback` | `bool` | `false` | A sub-agent on a model **cheaper** than its parent's (`routing.delegation`, a custom agent's `model:`) that **fails** (model error) or **loops** (reaches `max_rounds`) is started again **once** on the parent's model, from the same task. Its tokens count at each model's price (budget and Spending widget); not for a sub-agent with a worktree; never after an interruption or a timeout. Configuration floor (costs) |
| `fan_out.enabled` | `bool` | `true` | Offers **Matrix mode** (see below). `false`: it disappears from the web interface, the CLI and the tools |
| `fan_out.concurrency` | `u8` | `6` | Sub-agents of a dispatch working at the same time (1..16), in addition to `max_children` |
| `fan_out.max_agents` | `u16` | `60` | Sub-agents of a dispatch, all phases included (1..200); the items in excess are not processed, and the report says so |
| `fan_out.confirm_above` | `u16` | `25` | Beyond this number of agents, a card asks for your approval before starting (0..200; `0`: always) |
| `workflow.enabled` | `bool` | `false` | Offers the `workflow` tool: [graphs of dependent tasks](../workflows.md), each checked before the next one. Configuration floor (costs) |
| `workflow.max_tasks`, `max_depth`, `max_fan_out` | `u8` | `20`, `8`, `8` | Size of a graph: tasks, longest chain, tasks waiting for one (1..50, 1..20, 1..20) |
| `workflow.concurrency`, `max_retries` | `u8` | `3`, `2` | Tasks at work at once (1..8), further attempts a task may ask for (0..5) |
| `workflow.max_tokens`, `max_cost_usd`, `max_seconds` | `u64` | `2000000`, `0`, `3600` | What one run may spend: tokens, whole dollars (0: none of its own), working seconds |
| `workflow.auto_resume` | `bool` | `false` | At the start of the server, resume the runs it was cut in when nothing forbids it ([workflows](../workflows.md#resuming)) |

**Matrix mode** (dispatch to sub-agents, `fan_out` tool). The agent breaks work down into phases: one sub-agent per item ("review each of these files"), then one per finding if needed to check it, then a single one for the synthesis. Only the synthesis comes back into the conversation; the details stay with the sub-agents.

The tool is only offered to the agent if **you** wanted it: the session's switch (web interface: the model's button, under the effort; CLI: `/matrix` or `/effort`), or the words "Matrix mode" in your message, for that message only. Each agent is one more model call: `routing.delegation`'s cheap model and the daily budget apply. A single dispatch at a time per session; `max_children` does not limit it. These four keys are on the configuration floor (the agent cannot change them) and require a restart.

**Results.** Sub-agents started by `delegate_task` work in the background, and what they found comes back in the conversation as a new answer of the agent, once they are all done. One that finished waits at most a minute for the slower ones: past that, its result comes first.

A server that stops loses no result: the next one delivers those that were ready, and tells the agent which sub-agents were cut. The *Stop* button also stops the sub-agents of the conversation, and then nothing comes back.

**Resuming.** A sub-agent that was **interrupted** (including by a server restart), **failed** or **timed out** keeps its history: `delegate_task` action `continue` starts it again where it stopped, with its tools; a call left without an answer is reported to it as such. Nothing is started again by itself, except a Matrix mode dispatch, which [goes on after a restart](../web/sub-agents.md#matrix-mode).

Only the 50 most recent tasks keep a history, which is also what you see when you [follow a sub-agent](../web/sub-agents.md#following-a-sub-agent); it disappears with the session. A task that succeeded is not started again.

**Exploring.** To answer "where is this done?" or "how does this work?", the agent can hand the question to a read-only sub-agent (`explore` tool) that searches the files and returns only its answer with `file:line` references. What it opened does not fill the conversation. It runs on `routing.delegation`'s model and counts in `max_children`; its tokens count in the conversation's usage. A file `<data folder>/agents/explore.md` replaces it: see [custom agents](../cli/customize.md#custom-agents).

## `memory` — Persistent memory

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `memory_enabled` | `bool` | `true` | Turns `MEMORY.md` on (the agent's notes) |
| `user_profile_enabled` | `bool` | `true` | Turns `USER.md` on (the user's profile; one per person in [enterprise mode](../enterprise.md#memory-the-teams-and-each-persons)) |
| `memory_char_limit` | `u32` | `8000` | Character budget of the agent's memory (200..32000); ≈ 40 entries of 200 characters |
| `user_char_limit` | `u32` | `4000` | Character budget of the user's profile (100..16000) |
| `write_approval` | `bool` | `false` | `true` = asks for a card for `memory.add/patch/remove` |
| `review_interval` | `u32` | `6` | **Automatic memory**: every N turns of a conversation, a second call to the model (slot `skills_hub`, only the `memory` tool) rereads the exchange and the current memory and writes what is worth keeping (preferences, corrections, stable facts) without you having to ask; a note "Remembered — …" appears in the conversation. 0 = never (0..200). On the floor of the `config` tool. Writes go through the tool's safeguards again (limit, threat patterns, `write_approval`) |
| `consolidation.enabled` | `bool` | `false` | Periodic review: a model rereads `MEMORY.md` / `USER.md` and **suggests** a deduplicated, merged version. Reserved for humans (the `config` tool does not change it) |
| `consolidation.interval_days` | `u32` | `7` | Days between two reviews (1..90) |
| `consolidation.min_entries` | `u32` | `8` | A file with fewer entries is not reviewed (3..200) |

**Consolidating the memory.** The review (every `interval_days`, or on demand with the Memory page's button) sends the memory's text to the model of the routing's `skills` slot, without tools, and only accepts an answer that is **strictly shorter** and has no threat pattern. Nothing is written: the suggestion is a file `<data>/memory-proposals/<profile>/<memory|user>.json` that the Memory page shows (entries kept, removed, added).

*Apply* first saves the old text in `<data>/memory-backups/<profile>/`, then replaces the file; an outdated suggestion (the file has changed since) is refused (409) and deleted. REST: `GET /api/memory/consolidation`, `POST /api/memory/consolidation/run`, `POST /api/memory/consolidation/{profile}/{memory|user}/approve|reject`. There is one memory without `memory.per_profile`, one per profile with it.

## `semantic` — Search by meaning

Off by default. [What it does, with a fully local example](../documents.md#search-by-meaning). Configuration floor; restart required.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Search by meaning in the documents. `false`: no index, no call |
| `provider` | `String` | `""` | A name of `providers`, of the kind `openai-compatible`; `<base_url>/embeddings` is called |
| `model` | `String` | `""` | The embedding model, as the provider names it. Another one makes the index again |
| `send_to` | `String` | `""` | The machine that may receive **all the text** of the documents: the host of the provider's `base_url`, written again. Not needed for `localhost`. Nothing leaves while it is another one |
| `local_only` | `bool` | `false` | Refuses any model that is not on `localhost`, even the one `send_to` names |
| `exclude` | `[String]` | `[]` | Files and folders never indexed nor sent, at any depth, whatever the capitals and accents: `"*.csv"`, `"hr/"`, `"@legal/contracts"`. [What each rule does](../documents.md#what-must-not-leave) |
| `exclude_workspaces` | `[String]` | `[]` | Names of agents and shared workspaces: nothing searched there is indexed or sent |
| `exclude_marked` | `[String]` | `[]` | A document whose text bears one of these mentions (3 characters at least) is neither indexed nor sent |
| `query_prefix`, `document_prefix` | `String` | `""` | What some models want before a question and before a passage (`"query: "` and `"passage: "` for e5) |
| `max_tokens_per_day` | `u64` | `5000000` | The index stops at this total, all calls counted, and goes on the next day (UTC). `0`: no limit |
| `usd_per_million` | `f64` | `0` | Price of the model in dollars per million tokens, for the spending and the budgets |
| `timeout_ms` | `u64` | `3000` | How long a search waits for the model (200..20000); past it, the words answer |

## `skills` — Skills

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `true` | Turns the skills system on |
| `disabled` | `Vec<String>` | `[]` | Names of skills disabled by default (the app wins, through SQLite) |
| `index_max_bytes` | `u32` | `8192` | Budget of the skills index in the prompt (1024..32768) |
| `locked` | `[String]` | `[]` | Skills the interface cannot delete |
| `require_evaluation` | `bool` | `false` | A skill the agent writes or changes is served only once its [test cases](../skills.md#test-cases) pass |
| `model_review` | `bool` | `false` | A model with no tool reads each version the checks find nothing in, and can hold it for a person ([skills](../skills.md#the-life-of-an-agents-skill)) |

Skills are in `skills/` of the data folder (cannot be changed). Creation by the agent: see [what the agent writes by itself](../skills.md#what-the-agent-writes-by-itself). Hub and automatic sorting: see the [full example](../examples/config.example.yaml).

## `plugins` — Plugins

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `[String]` | `[]` | Plugins always on, that the interface cannot disable |
| `disabled` | `[String]` | `[]` | Plugins never on; this list always wins |
| `app_activation` | `bool` | `true` | The interface can enable and disable an installed plugin |
| `install.enabled` | `bool` | `false` | The interface can install from the sources in `install.sources`; an installed plugin arrives disabled |
| `clone_timeout_seconds` | `u64` | `300` | Time limit of each Git step of an installation (1..3600) |
