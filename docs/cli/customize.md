# Your commands and your agents

A repeated instruction becomes a command, a role becomes an agent: one Markdown file each. [The CLI](../cli.md).

## Custom commands

An instruction you repeat becomes a command: one Markdown file per command, whose name is the file's.

```markdown
---
description: Write the notes of a release
argument-hint: <version>
---
Write the notes of version $1 from the commits since the previous version.
```

Saved as `commands/release-notes.md`, it is called with `/release-notes 1.3.0`: in the CLI (REPL and `neo -p`), the web chat, the app and the editors. The header is optional.

- **Where**: `~/.neo/commands/` (`$NEO_HOME/commands/`) for all your conversations; `.neo/commands/` at the root of a repository for that project only, in the CLI and the editors (to share in Git with the team). The project's wins, then yours, then the skill of the same name.
- **Arguments**: `$ARGUMENTS` receives everything after the name, `$1` to `$9` its words (quotes group several). Without a placeholder in the text, the arguments are added at the end.
- **Name**: 1 to 40 lowercase letters, digits and hyphens, starting with a letter; not that of a neo command (`help`, `new`, `model`…).
- The file is read again at each call, 64 KiB at most, symbolic links ignored. It is text for the model: nothing in it is executed, and the agent keeps its usual rights and approval requests. Read the commands of a repository you do not know before calling them.
- On the web: Settings → Skills → Custom commands (only administrators can write). The Git backup includes them.

A command `/skill-name [instruction]` of an enabled skill sends the skill's content to the model, as in the app.

## Custom agents

A file `<data folder>/agents/<name>.md` defines a **preset sub-agent** that `delegate_task` can name (`{"tasks":[{"goal":"…","agent":"reviewer"}]}`); the server and the CLI read them at each delegation (no restart) and the model sees their list in the tool's description.

```markdown
---
description: Reviews a diff without changing anything
tools: [file, web]        # read (files, no writing), file, terminal, web, search; default: all
max_rounds: 12            # tool rounds at most (1 to tools.max_rounds); default: the global setting
model: fast               # a model declared in config.yaml (or `auto`: routing by difficulty, see config.md); default: the sub-agents' one
---
You are a demanding reviewer. Look for bugs, not style. …
```

The body is the role, added to the sub-agent's prompt. An agent can only **remove** tools (never add any; the task's `toolsets` narrow them further); approvals, the hard floor and the profile's policy apply as to any sub-agent. The name (`[a-z0-9_-]`, 40 characters at most) is the file's unless there is a `name` key. Limits: 32 agents, 16 KB per file.

`neo agents` lists what is read and why a file is ignored; `neo agents new <name>` writes a template to fill in. An agent can also belong **to a profile**: `<data folder>/profiles/<profile>/agents/<name>.md` replaces the global agent of the same name for that profile. The model discovers them with `delegate_task {"action":"agents"}`.

The name `explore` is that of the built-in agent that [answers questions about the files](../config/agents.md#delegation--sub-agents) (tools `read`, 25 rounds): a file `explore.md` replaces it, for example to give it a cheaper `model:`.
