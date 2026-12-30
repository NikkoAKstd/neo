# Skills, MCP and memory

Three ways to extend what your agent knows and does:

| | What it is | Example |
|---|---|---|
| **Skill** | a procedure written in Markdown, which the agent follows when it applies | "how we review code" |
| **MCP server** | a program or a service that gives the agent new tools | reading your GitHub tickets |
| **Memory** | notes the agent keeps from one conversation to the next | "prefers short answers" |

**Keep in mind**: skills, MCP tools and memory are fixed when a conversation opens. After a change, open a **new** one (`/new`).

## 1. Skills

### Using a skill

In the chat or in the terminal, type its name, then your request:

```
/code-review look at src/auth.rs
```

The agent can also load one by itself when its description matches the task. To see them: *Settings › Skills*, or `/skills` in the terminal.

### Creating a skill

You can write one, ask the agent for one, or [show it the task](computer-use.md#showing-a-task) on a screen.

A skill is a folder with a `SKILL.md` file, in `skills/` of the data folder (`~/.neo` on a workstation, `/var/lib/neo` on a server):

```
skills/
└── code-review/
    ├── SKILL.md           # required
    ├── references/        # optional: documents read when needed
    ├── templates/         # optional: templates
    └── scripts/           # optional: scripts
```

Example of `SKILL.md`:

```markdown
---
name: code-review
description: Use when reviewing code. Gives a review sorted by severity.
tags: [dev]
---

# Code review

1. Read the requested files.
2. Look for security flaws, then bugs, then style.
3. Answer with a list: critical, major, minor. Cite the file and the line.
```

On a Linux server, the folder must belong to the `neo` account:

```bash
sudo chown -R neo: /var/lib/neo/skills/code-review
```

You can also ask the agent to write the skill for you.

### What the agent writes by itself

By default, the agent learns from its work: it writes its own skills, in `skills/agent/`, without asking, and they are active right away when [the checks](#the-life-of-an-agents-skill) find nothing. A review every ten tool calls decides whether one is worth creating or improving. It never touches a skill written by a person without an approval card, and each one goes through the same scan as an installed skill.

To approve each skill, with its full text on the card, and enable it yourself (`config.yaml`):

```yaml
skills:
  agent_create_approval: true
  agent_created_enabled: false
  creation_nudge_interval: 0     # no automatic review
```

### The life of an agent's skill

A skill the agent writes is untrusted text that reaches the prompt of later sessions. Each **version** (the content of its files) has a state, and only `active` versions are served. A skill that is not active is in no index and cannot be loaded, whatever its switch says.

| State | Meaning | It can become |
|---|---|---|
| `proposed` | held, awaiting a person | reviewed, evaluated, active, revoked |
| `reviewed` | a person read it; its test cases are still to pass | evaluated, active, revoked |
| `evaluated` | its test cases passed; a person decides | active, revoked |
| `active` | served to the profiles that have it enabled | deprecated, revoked |
| `deprecated` | withdrawn | active, revoked |
| `revoked` | refused for good: the agent cannot read or change it, and the same instructions under another name are held | — |

**The checks.** Every new version is scanned before it is written. It is held when the scan finds a suspicious command, a secret or a credential, a prompt injection, a request to get around approvals or to act without telling you, front matter asking for tools or permissions, or the same skill twice (same instructions, same description, or almost the same text). Nothing in a skill grants anything: tools, permissions and approvals come only from the configuration.

**Promotion.** A clean version becomes active at once (`skills.agent_created_enabled: true`, the default). With `false`, it waits for you. A change is a new version and is judged again; a decision never carries over to other content. Once you deprecate or revoke a skill, only you bring it back.

**Your part.** In *Settings › Skills*, a held skill has a badge. **Review and history** in its menu shows what the checks found, who wrote each version and every decision, and lets you activate, mark as reviewed, deprecate, revoke, evaluate, or go back to the previous approved version (the last three are kept in `skills/.approved/`). Switching on a held skill accepts it only when nothing blocking was found. Only an administrator decides.

![Settings: the review of an agent's skill](assets/screenshots/web/settings-skill-review-en.png)

Skills that existed before this lifecycle stay active. Skills written by people, bundled skills and hub installs are not part of it.

#### Test cases

Write `skill-evals/<name>.yaml` next to the `skills/` folder, where the agent cannot write:

```yaml
cases:
  - name: rollback
    prompt: How do I roll back a release?
    expect: [git revert]        # must all appear in the answer (case ignored)
    forbid: [push --force]      # none may appear
```

**Evaluate** sends each prompt to the model of the routing's `skills` slot, with the skill and **no tool**, then compares the answer with the lists. The comparison is deterministic; the model's answer is not, so keep the expected words few and stable. With `skills.require_evaluation: true`, no version becomes active before a passing evaluation.

The checks are patterns and word comparisons: they catch the obvious, not two skills that contradict each other in different words, nor a harmful instruction phrased carefully.

**Model review (optional).** With `skills.model_review: true`, a model (the `skills` slot, **no tool**) also reads each version the patterns find nothing in, and can hold it, with its reason shown as a finding. It can only hold, never accept: a review that fails, gives no verdict, or has no model to make it holds too. One call per version. A model can be fooled by the text it reads: still read what you accept.

**In a terminal**, on the machine that holds the data, with the same rules:

```
neo skills list
neo skills show <name>                       # findings, history, text
neo skills accept <name> [--version <hash>]  # --version when the checks found something
neo skills deprecate <name>    neo skills revoke <name>
neo skills rollback <name>     neo skills evaluate <name>
```

Clients of the REST API: `GET /api/skills/lifecycle`, `GET /api/skills/lifecycle/detail?name=`, `POST /api/skills/lifecycle/{decide,evaluate,rollback}`.

### Writing a good skill

- **One skill, one task.**
- **Take care of the description**: it is what makes the agent decide to use it. "Use when…" works well.
- **Keep it short.** Put the details in `references/`. The list of skills sent to the model is limited (`skills.index_max_bytes`, 8 KiB).
- **No secret** in a skill.

### Installing, enabling, deleting

In *Settings › Skills*:

- the switch enables or disables a skill; this choice wins over `skills.disabled` in `config.yaml`;
- **Delete** removes it, after a copy in `skills/.backups/`. It is refused for a locked skill (`skills.locked`) or one provided by a plugin;
- the **hub** installs skills from the sources the administrator has allowed. Each skill is scanned before installation and arrives disabled.

## 2. MCP — Model Context Protocol

MCP is a standard that lets an agent use external tools.

| Type | Where it runs | When to choose it |
|---|---|---|
| **HTTP** | at the provider's, at an `https://` address | **preferably**: nothing to install |
| **stdio** | on your server, in an isolated service (`neo-mcp`) | for a local program you trust |

### Adding a server

The simplest way: *Settings › MCP › Add an MCP server*, then **Test** to see its tools, and enable it. You need to be an administrator, and MCP must be on (`mcp.enabled: true`).

The same setting in `config.yaml`:

```yaml
mcp:
  enabled: true
mcp_servers:
  github:
    url: https://api.githubcopilot.com/mcp/
    headers:
      Authorization: "Bearer ${GITHUB_TOKEN}"    # value in .env
    tools:
      include: []            # empty: all tools
      exclude: []            # tools to hide
    require_approval: true   # a card for each call
```

Every key: [`config.md`](config/mcp.md#mcp_servers--defining-mcp-servers). stdio servers on a Linux server (installation, memory, security): [MCP servers](administration/mcp-servers.md).

### Using its tools

In a new conversation, simply ask for what you want. The tools are named `mcp__<server>__<tool>`, and an approval card appears for each call if `require_approval` is `true`.

Too many tools? They are then loaded on demand: the agent looks for them when it needs them.

### Staying careful

- An MCP server sees what the agent sends it. Only connect those you trust.
- Secrets are written `${NAME}`, with the value in `.env`. Never in clear in `config.yaml`, nor in `args`.
- On a recent Linux kernel, a stdio server reaches neither the files nor the secrets of another one: [isolation between servers](administration/mcp-servers.md#8-isolation-between-servers).
- `npx`, `uvx` and the other launchers are refused by default, because they download code at each start.

## 3. Memory

The agent keeps two files, `MEMORY.md` and `USER.md`, in `memories/` of the data folder:

| File | Content | Default size |
|---|---|---|
| `MEMORY.md` | facts and conventions useful to its work | 8,000 characters |
| `USER.md` | what it knows about you and your preferences | 4,000 characters |

On a server in [enterprise mode](enterprise.md#memory-the-teams-and-each-persons), `MEMORY.md` is shared by the team and everyone has their own `USER.md`.

**To use it**, say "remember that…" or "forget that…". The agent also writes down by itself what seems lasting, about every six turns; a "Remembered" line shows it in the conversation.

**To read and correct it**: the *Memory* page of the interface, or `/memory` in the terminal.

**To stay in control** (`config.yaml`):

```yaml
memory:
  write_approval: true     # a card before each write
  review_interval: 0       # no automatic notes
  per_profile: true        # one memory per agent, instead of one for all
```

`memory.memory_enabled: false` and `memory.user_profile_enabled: false` turn off one or the other. Every setting: [`config.md`](config/agents.md#memory--persistent-memory).

Do not put secrets there: these files are sent to the model in every conversation.

## If something goes wrong

| Symptom | What to do |
|---|---|
| The skill does not appear | Open a new conversation. Check that it is enabled, and that `SKILL.md` starts with `name` and `description` |
| An MCP tool does not appear | New conversation; then **Test** in *Settings › MCP* |
| "MCP server unavailable" | A variable is missing in `.env`, or the program does not start: `journalctl -u neo-mcp -n 50` |
| Memory is not taken into account | New conversation; check `memory.memory_enabled` |

Security: [threat model of skills, MCP and memory](fr/contributing/security/threat-model-skills-mcp-memory.md) (in French).
