# In the REPL

The conversation in the terminal: commands, files, keys, effort. [The CLI](../cli.md).

## REPL commands

![CLI: /help](../assets/screenshots/cli/help-en.png)

| Conversation | |
|---|---|
| `/new [agent]` | new conversation, with another agent if you name one |
| `/sessions [n]`, `/resume [id]` | recent conversations; `/resume` alone opens a list you can filter |
| `/fork [title]` | continues in a copy, the original does not move; the session's files are copied when possible (otherwise the CLI says why, and the copy shares the original's) |
| `/title [text]`, `/history [n]` | title; latest messages |
| `/btw <question>` | a side question: the answer comes from the conversation, without tools, and is not added to it |
| `/undo` | removes the last message and its answer; files stay as they are |
| `/retry` | runs a failed or interrupted turn again |
| `/copy [n]` | copies the last answer (or the n-th from the end) to the clipboard, through the OSC 52 sequence: the terminal has to accept it (tmux: `set -g set-clipboard on`); 56 KiB at most |
| `/export [file]` | writes the conversation in Markdown (`neo-<session>.md` by default), readable only by the account that runs `neo` (on a VPS, the service's: give a folder it can write to); never overwrites a file |
| `/clear`, `/quit` | clears the screen (the conversation continues); quits (Ctrl-D too) |

| Work | |
|---|---|
| `/code` | [Code mode](code.md#code-mode-code) |
| `/plan [on\|off\|request]` | [plan mode](../cli.md#plan-mode); `/plan <request>` turns it on and sends the request |
| `/matrix [on\|off]` | [Matrix mode](#effort-and-matrix-mode) |
| `/diff [file]` | what the agent changed, since its first write to each file (in a code session: since the start of the branch) |
| `/rollback [id]` | shows what would be undone, asks, then puts a file back in its state before a write; the state you leave is kept too |
| `/review [what]` | asks for a review of the changes, without modifying anything; `/review security` says what matters |
| `/init` | asks for an `AGENTS.md` for the folder (improves the existing one) |
| `/yolo`, `/permissions` | toggles approvals; the session's rules: approvals, folders, network |

| Model and context | |
|---|---|
| `/model [name]` | chooses the model; alone, a menu |
| `/effort [level\|auto]` | [how long it thinks](#effort-and-matrix-mode) |
| `/fast [on\|off]` | the provider's priority tier, if the model declares a `fast_tier` |
| `/context` | what fills the context window |
| `/compact [subject]` | summarizes the older part to make room; the summarized messages are replaced |
| `/usage` | the conversation's tokens and cost, and the share read from the provider's cache |

| neo | |
|---|---|
| `/status` | session, model, modes, context, folder |
| `/agents`, `/skills`, `/mcp`, `/memory` | agents and sub-agents; custom commands and those of the skills; MCP servers and their state; what neo remembers |
| `/learn` | rereads the conversation and keeps what is useful (memory, skill) |
| `/doctor`, `/help` | checks of the installation; the list |

`/diff` (outside a code session) and `/rollback` read the copies made before each write: they need `tools.checkpoints.enabled: true` (see [config.md](../config.md)). What a shell command changed is not in them.

Other agents' names work too: `/branch`, `/rename`, `/side`, `/rewind`, `/continue`, `/reset`, `/compress`, `/reasoning`, `/cost`, `/stats`, `/checkpoint`, `/restore`, `/allowed-tools`, `/checkup`, `/exit`, `/q`. A custom command or a skill named `review` or `init` comes before the command of the same name; for the others, the command wins.

![CLI: /status and /context](../assets/screenshots/cli/status-en.png)

## Files, images and commands in a message

![CLI: @file and !command](../assets/screenshots/cli/input-en.png)

| Type | Effect |
|---|---|
| `@path` | attaches the file to the message; **Tab** looks for it in the folder (`@greet` finds `src/greet.rs`), without the files ignored by Git; `@src/a.rs:10-20` only takes those lines, `@src/` attaches the listing of a folder |
| `@image.png` | attaches an image (PNG, JPEG, GIF, WebP); dragging the file onto the terminal works too. It needs a model that sees (`routing.vision`) |
| `!command` | runs it here, yourself, without a card; its output goes with your next message |

Each attached file is named under the message, with its size; so is one that is not attached, with the reason. Files that carry secrets (`.env`, keys, credentials) are **refused**. Limits: 100,000 characters per file, 300,000 per message, 8 images; a command's output is cut at 30,000 characters. An `@name` that is not a file stays text.

`!command` runs in the folder where `neo` was started, with your rights and outside any isolation; Ctrl-C stops it. The providers' keys are removed from its environment, so that a `!env` does not send them to the model. Each command has its own shell: `!cd` changes nothing for the next one.

`-q` interprets neither `@` nor `!`: the message is sent as is.

## Keys and small print

Ctrl-C interrupts the current turn (the partial answer is recorded as interrupted); a second Ctrl-C quits at once (code 130); at the prompt, Ctrl-C clears the line.

**Tab** completes commands, declared models, skills and `@files`; a mistyped command suggests the closest one.

While a model or a tool works, a line `thinking… 3s` (or `running shell_exec… 12s`) says so on stderr; it only appears on a color terminal, never with `-Q`.

On exit, the CLI shows the command that resumes the conversation.

The chat's options work before or after `chat` (`neo -p work chat -q "…"`); in front of another command, they are refused. A message without `-q` (`neo "hello"`) is not sent: the CLI shows the right way to write it.

## Effort and Matrix mode

![CLI: the effort selector](../assets/screenshots/cli/effort-en.png)

`/effort` alone opens a selector: an LED panel lit up to the chosen level, brighter as the effort rises. ←/→ (or a digit) change the level, `a` returns to *auto* (the model's middle level), `m` toggles Matrix mode, Enter confirms, Esc cancels. Only the model's levels are offered. `/effort high` sets it without opening the selector; outside a terminal, `/effort` shows the level and the list.

The animation follows the terminal: half blocks in 24 bits or 256 colors, shaded blocks in 16 colors, a fixed gauge `[####----]` with `NO_COLOR`, `TERM=dumb` or `NEO_ASCII=1`; it stops by itself after 45 s without a key.

`/matrix` turns on **Matrix mode** for the session (the prompt says so: `matrix ❯`): the agent can break work down between several sub-agents and only bring back the synthesis (see [web.md](../web.md) and [config.md](../config.md)). "Matrix mode" written in a message, `-q` included, applies to that message.

![CLI: a dispatch in progress](../assets/screenshots/cli/matrix-en.png)

The prompt comes back once the report is read. Meanwhile, one line per phase shows a sign per agent; Ctrl-C stops the agents and keeps in the conversation what is already done. A dispatch started from the terminal ends with it; one started on the server survives a restart. A delegation (`delegate_task`) still at work at the end of the turn is waited for in the same way.
