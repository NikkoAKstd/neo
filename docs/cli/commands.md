# Subcommands

`neo <command>`: everything that is not a conversation. [The CLI](../cli.md).

## Set up

| Command | Role |
|---|---|
| `neo setup` | step-by-step configuration, offered on the first run in a terminal |
| `neo config path` / `show` | path and content of `config.yaml` (secrets live in `.env`) |
| `neo config get <key>` | effective value (defaults included) of a setting (`tools.max_rounds`) or a whole section (`skills`); secrets are masked |
| `neo config set <key> <value>` / `unset <key>` | changes or removes ONE setting; an invalid value writes nothing |
| `neo config validate` | checks that `config.yaml` loads as it would at startup |

**`neo setup`** asks, in this order:

1. the provider: OpenRouter, OpenAI, Groq, a LiteLLM or Ollama gateway at the address of your choice, or a custom one;
2. the API key: masked input, Ctrl-C cancels, written to `.env` in 0600;
3. the default model;
4. the **options**, declined by default: approval mode, tools daemon, Python/Node environments, autonomous skills.

A summary follows, and nothing is written before you confirm. On a terminal the menu uses the arrows (↑↓, digits, Enter, Esc); elsewhere, numbers. `NO_COLOR` turns colors off, `NEO_ASCII=1` replaces Unicode glyphs with ASCII.

**`neo config set`** takes the dotted notation, for keys of the schema only; the value is read as JSON/YAML, otherwise as text.

- The resulting text must validate with the server's loader, otherwise nothing is written. The write is atomic, in 0600, and the previous version stays in `config.yaml.bak`.
- It says whether the change is taken live or at restart.
- No floor: the CLI belongs to the owner (the floor only protects against the agent).

## Conversations

![CLI: neo sessions list](../assets/screenshots/cli/sessions-en.png)

| Command | Role |
|---|---|
| `neo sessions list [-n N] [--all]` | recent sessions, in the machine's time (cron runs and board work excluded, as in the web interface; `--all`: archived ones included) |
| `neo sessions show <ID> [-n N]` | a session's latest messages |
| `neo sessions trace <ID> [TRACE] [--otlp]` | the [traces](../tracing.md) of a session, or one of them as a tree |
| `neo sessions trace <ID> --timeline <WORK> [--otlp]` | all that a run, a workflow, a Matrix run or a sub-agent went through, [restarts included](../tracing.md#work-that-outlives-its-trace) |
| `neo sessions runs <ID>` | the last turns and their calls; which one was [cut off](../runs.md) |
| `neo sessions reconcile <ID> <CALL> --done` \| `--not-done` | says whether a call of unknown outcome took effect |
| `neo sessions resume <ID>` \| `abandon <ID>` | goes on with the turn that was cut off, or gives it up |
| `neo sessions workflows <ID>` \| `resume <ID> --workflow <RUN>` | the [graphs of sub-agents](../workflows.md#resuming) of the conversation and their tasks, or resumes one |
| `neo sessions rename <ID> <title…>` | renames |
| `neo sessions delete <ID> [-y]` | deletes (asks for confirmation without `-y`); also deletes the tools' workspace, on a best-effort basis |

## Work with the agent

| Command | Role |
|---|---|
| `neo commit [INSTRUCTION] [-a] [-y] [--print] [-m MODEL] [-p PROFILE] [--server ADDRESS]` | writes the [commit message](code.md#commit-message-neo-commit) from the staged changes, shows it, and only commits with your agreement |
| `neo eval FILE.yaml [-m MODELS] [--json] [--yolo] [--keep] [--only TEXT]` (benchmarks: `--repeat`, `--jobs`, `--allow-commands`, `--no-sandbox`, `--allow-external`, `--out`) | runs [test cases](eval.md#test-cases--neo-eval): one message per case, in a fresh session, then checks on the answer and the tools called; code 0 if everything passes, 1 otherwise |
| `neo retention [--json]` | what this server keeps and for how long, and who is under a hold ([retention](../enterprise.md)); changes nothing |
| `neo export-agent <name> [--output FILE]` | writes one agent to `<name>.neo-agent.tar`, as the editor's [Export](../web/agent-editor.md); never overwrites |
| `neo preview-agent <file> [--json] [--diff]` | what such a file holds and would change here, and which models, folders and MCP servers are missing; writes nothing, code 2 when something is missing; `--diff` also shows the changed lines |
| `neo import-agent <file> [--update] [--model old=new]` | creates a NEW agent from such a file: persona, description, test cases and sub-agents; its rights, skills and assets are left out, and said. `--update` writes those files over the agent of that name; the files it replaced with another text are named and kept in its `before-import` folder. `--model old=new` (repeatable) writes a model of this server where the file names one it lacks |
| `neo agents new <name>` | creates `<data folder>/agents/<name>.md` from a commented template (never overwrites) |
| `neo agents` | lists the [custom agents](customize.md#custom-agents) of `<data folder>/agents/*.md` and the files it could not read (code 1 if there are any) |
| `neo skills list` \| `show` \| `accept` \| `deprecate` \| `revoke` \| `rollback` \| `evaluate` | the [skills the agent wrote](../skills.md#the-life-of-an-agents-skill): state, findings, history and decisions |
| `neo oracle [status\|say\|brief\|night\|new\|work\|show\|close\|notes\|on\|off\|set]` | [Oracle](../oracle.md#in-the-terminal-neo-oracle), the single assistant: talk to it (`say` waits for the reports of the delegated work), follow and close its work, its notes, its settings |
| `neo feed post TITLE [--status S] [--link URL]` | adds a free line to the Dashboard's activity feed (script, deployment, home-made alert); http(s) links only |

## Models and accounts

![CLI: neo doctor](../assets/screenshots/cli/doctor.png)

| Command | Role |
|---|---|
| `neo models` | the declared models: provider, context, price, effort levels |
| `neo models update` | downloads the model sheets ([models.dev](https://models.dev)): efforts, images, prices, context. `--file` reads a file already downloaded, `--reset` goes back to the built-in tables |
| `neo doctor` | read-only checks: folder, `config.yaml`, database and full-text index, the default model's key; code 1 if there is a failure |
| `neo doctor --models` | also asks each provider whether it still offers the declared models, and names the closest one to those that have disappeared |
| `neo doctor --network` | [checks the network](../network.md): every host this configuration needs (name, connection, certificate); `--export` only lists them |
| `neo doctor --live` | also [uses your accounts for real](#trying-your-accounts-neo-doctor---live): models, GitHub, GitLab, calendars, mailbox, voice; says what works and what the test cost |
| `neo logout <ADDRESS>` | forgets the sign-in kept for a [remote server](remote.md) behind an SSO |

## Backup and data

| Command | Role |
|---|---|
| `neo backup [-o FILE] [--with-secrets]` | `.tar.gz` archive of the data folder; the database is copied live (`VACUUM INTO`), `.env`, `vault.enc` and `mcp-tokens/` are only included with `--with-secrets`; never overwrites; read back before it is announced |
| `neo restore ARCHIVE [--force]` | restores into the data folder (empty, or set aside as `<folder>.avant-restauration-<date>` with `--force`); each entry is judged (no `..`, link or special file) and compared with the manifest of the archive; a failure changes nothing |
| `neo restore ARCHIVE --check` | says whether the archive can be restored: tried in a temporary folder, the data folder is not touched ([Disaster recovery](../recovery.md)) |
| `neo db copy-to-postgres` | copies the data folder's SQLite database into the empty PostgreSQL database of `database.url_env` (server stopped; see [`high-availability.md`](../high-availability.md)) |
| `neo db use-this-folder` | binds the PostgreSQL database to this data folder, after either was restored or moved (servers stopped; see [`high-availability.md`](../high-availability.md#the-folder-and-the-database-go-together)) |
| `neo import-home PATH [--dry-run] [--sessions] [-p PROFILE]` | carries over from hermes-agent's `~/.hermes` the skills (scanned, without overwriting) and the memory (if it is empty here); `--sessions`: conversations too, put in the profile of `-p`; neither cron nor secrets |

## Plugins and Studio

| Command | Role |
|---|---|
| `neo plugins` | text selector (outside a terminal: a message) |
| `neo plugins list` (`ls`) `[--enabled] [--user\|--no-bundled] [--plain] [--json]` | plugins and their state (`enabled`, `disabled`, `not enabled`) |
| `neo plugins show <name>` (`info`) | details of an installed plugin |
| `neo plugins capabilities [name]` | declared capabilities against granted ones |
| `neo plugins validate <folder> [--json]` | static admission checks (code 1 on failure) |
| `neo plugins doctor [target] [--ci]` | static checks of a plugin (path or identifier) |
| `neo plugins install <identifier> [--force] [--ref <sha40>] [--enable\|--no-enable] [--allow-removed] [--no-deps\|--yes-deps]` | installs from Git (`owner/repo[/folder]`, Git URL); never enables without `--enable` |
| `neo plugins remove <name>` (`rm`, `uninstall`) | removes the tree, its installation record and any trace in `config.yaml` |
| `neo plugins enable <name>` / `disable <name>` | writes `plugins.enabled` / `plugins.disabled` (canonical key) |
| `neo studio status [--json]` | what is installed of the Studio (draw.io, Mermaid, Excalidraw) |
| `neo studio install drawio\|mermaid\|excalidraw\|ffmpeg\|drawio-mcp [--from <file or folder>]` | downloads and verifies an editor of the [Studio](../web/studio.md), or draw.io's MCP server |

**`neo studio install`** takes draw.io's official release, or the official npm packages, verifies its pinned hashes (SHA-256 / SHA-512), then puts it into service under `<data folder>/studio/<editor>/`. `--from` reads a local `draw.war`, or a folder containing the npm `.tgz` files.

`drawio-mcp` installs draw.io's **MCP server** (`@drawio/mcp`, npm, Node ≥ 18.14 required) under `<data folder>/studio/drawio-mcp/`, then declares `mcp_servers.drawio` if it does not exist (`--from`: a local npm cache, `--offline`).

`neo plugins` covers reading, enabling, installing from Git and removing (`update`, `search`, `browse`, `check-updates` and `pack` do not exist). No plugin code is executed.

## Other programs

| Command | Role |
|---|---|
| `neo acp` | [Agent Client Protocol](scripting.md#editors-neo-acp) server on stdin/stdout, for Zed and JetBrains |
| `neo mcp serve [--only GROUPS] [--write] [-p PROFILE] [--server ADDRESS]` | lets [another agent](../mcp-serve.md) (Claude Code, Cursor, Codex…) read your conversations, memory, documents and tasks; with `--write`, add a task or a memory, with your agreement each time |
| `neo computer share --server ADDRESS [--only PROGRAMS] [--name NAME]` | [lends the screen](../computer-use.md#your-own-computer) of this machine to your conversations, until Ctrl-C |
| `neo computer check [--only PROGRAMS]` | says whether the screen can be seen, and which open programs would be lent |

## Program

| Command | Role |
|---|---|
| `neo update [--check] [--tag vX.Y.Z] [--force] [--download-only] [-- install.sh args]` | finds, downloads, verifies and installs the latest release |
| `neo completion bash\|zsh\|fish` | writes the [shell completion](#shell-completion-neo-completion) script |
| `neo version` | version |

**`neo update`** checks `.sha256`, then `SHA256SUMS`, with `deploy/get.sh`, embedded in the binary.

- **Linux**: it runs `sudo ./install.sh update`, so from an account with sudo (the wrapper runs it under YOUR account, not under `neo`).
- **macOS**: it replaces `neo` and `neo-server` in `~/.local`.
- **Private repository**: `GH_TOKEN` or `gh auth login`.

Not carried over from hermes-agent: `gateway`, `auth`, `model`, `kanban`, `profiles`, `worktree`, `web`. A tool that only calls `chat`, `sessions` and the [options](../cli.md#options-neo-and-neo-chat) is compatible; for the rest, use the app or edit `config.yaml`.

## Trying your accounts: `neo doctor --live`

`neo doctor` reads the configuration; `--live` uses the accesses. Run it after the installation, a change of key, or when something no longer answers.

![CLI: neo doctor --live](../assets/screenshots/cli/doctor-live-en.png)

| Tried | What is done |
|---|---|
| Each declared model | a one-line question, with a tool to call; `warn` if it answers without calling the tool |
| GitHub, GitLab | the account's name and the number of repositories |
| Calendars, mailbox | the appointments of the next 7 days, the number of unread messages |
| Voice | a sentence spoken then listened to again; one second of silence if there is only transcription |

Nothing is written anywhere, and nothing is sent without this command. The questions to the models are paid (less than a cent each, most of the time) and count in your spending. Not tried: image and video generation, which would cost more, external harnesses and MCP servers. Code 1 if a test fails. The same test is in the interface: Settings › System › Doctor.

## Shell completion: `neo completion`

Tab completes commands and their options:

```bash
# bash: in ~/.bashrc
source <(neo completion bash)
# zsh: in ~/.zshrc, after compinit
source <(neo completion zsh)
# fish
neo completion fish > ~/.config/fish/completions/neo.fish
```

Write the fish file again after an update; bash and zsh read the script each time they open.
