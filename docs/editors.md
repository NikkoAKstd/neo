# neo in an editor

`neo acp` speaks the [Agent Client Protocol](https://agentclientprotocol.com) (JSON-RPC over stdin/stdout): the editor starts `neo` and sends it your messages; neo answers in the editor's agent panel. No server, no port, and the same data folder as the CLI: models, skills, memory, profiles, conversations.

## VS Code

![The VS Code extension: the diff of a change before you approve it](assets/editors/vscode.png)

The extension is in [`editors/vscode`](../editors/vscode/README.md): chat panel, native diffs, "Send Selection to Neo" (`Ctrl+Alt+N`, `Cmd+Alt+N` on a Mac), `/` commands, history. From the next stable version, it is on the Visual Studio Marketplace: search for "Neo Agent" by `nikkoakstd` in the Extensions view, or run `code --install-extension nikkoakstd.neo-vscode`; VS Code then keeps it up to date. For a release candidate, or an editor without the Marketplace, each release also attaches `neo-vscode.vsix`:

```bash
gh release download -R NikkoAKstd/neo -p neo-vscode.vsix
code --install-extension neo-vscode.vsix
```

From source: `cd editors/vscode && npm ci && mkdir -p ../../dist && npm run package`, then `code --install-extension ../../dist/neo-vscode.vsix`. If VS Code cannot find `neo`, give its path in the `neo.command` setting.

## Zed, JetBrains and others

You need `neo` on the machine and a configured model (`neo setup`). Then:

```bash
neo acp install zed          # adds neo to ~/.config/zed/settings.json
neo acp install jetbrains    # adds neo to ~/.jetbrains/acp.json
```

Only neo's entry is added or replaced: your comments and the rest of the file keep their bytes, and the file is not touched if it cannot be parsed. `--print` shows the entry without writing anything, `--file` points to another file. Options given before `install` are kept: `neo acp -m fast install zed`.

- **Zed**: agent panel, `+`, Neo. Zed has had no agent extensions since version 1.5.0: this setting is the intended way.
- **JetBrains**: AI Chat, list of agents, Neo (or "Add Custom Agent", which opens the same file).
- **Neovim and other ACP clients**: command `neo`, arguments `["acp"]`.
- **neo in a Docker sandbox**: the command is `sbx`, see [`docs/installation/docker-sandboxes.md`](installation/docker-sandboxes.md).

## Where the agent works

| `neo acp --tools …` | Files and commands |
|---|---|
| `auto` (default) | the tools daemon if it is enabled (`tools.enabled`), otherwise `editor` |
| `editor` | the folder open in the editor, on your machine: works on a Mac, without a daemon |
| `sandbox` | the tools daemon only; an error if it is not enabled |
| `none` | nothing: conversation only |

In `editor` mode, the agent has `read_file`, `list_dir`, `search_files`, `write_file`, `patch_file` and `shell_exec`, plus web search (if a key is set), skills, memory and the to-do list. It has no sub-agents, no `web_fetch` and no `execute_code`: they need the daemon.

**This mode isolates nothing.** A command you approve runs under your account, with your files and your network. What protects you:

- the same approval policy as everywhere (`approvals.*`, floor included): by default, a card for each write and each command;
- the file tools do not leave the open folder, symbolic links followed, and refuse credential files (`.env`, keys, `.git/config`…);
- commands receive neither the model keys nor the `NEO_*` variables when neo starts them. In the editor's terminal, they have the editor's environment.

## What the editor shows

- **Diffs**: the card for a change shows the diff before you approve. If the editor can read and write (`fs`), neo sees your unsaved text and writes to its buffer; otherwise it goes through the disk.
- **Terminal**: if the editor offers one, the command runs there and can be followed there; otherwise neo starts it.
- **Modes**: *Default* (one card per action), *Accept edits* (file changes go through without a card, commands do not), *Plan* (read-only until a plan is approved).
- **Settings**: model and reasoning effort.
- **`/` commands**: `/review`, `/init`, `/compact`, `/context`, `/usage`, `/status`, `/btw`, `/title`, `/retry`, `/yolo`, `/permissions`, `/skills`, `/agents`, `/mcp`, `/memory`, `/learn`, `/doctor`, and those of the enabled skills.
- **Conversations**: the editor's history lists those of the folder; opening one again replays it. They are also in the CLI and the web interface. Deleting one in the editor deletes it everywhere.
- **Images**: when `routing.vision` names a model that sees (`supports_vision: true`).
- The agent's to-do list becomes the editor's plan; the context used is displayed if the editor shows it.

Without a key for the model, the editor offers to run the setup (`neo acp --setup`), if it can open a terminal for it; otherwise it shows the error.

Limits: a question from the agent is answered with a single choice (it asks the others in its answer); the editor's MCP servers are not picked up (declare them in neo); no audio.

## ACP registry

Zed and JetBrains also install agents from the [ACP registry](https://agentclientprotocol.com/registry). `scripts/acp-registry.py FOLDER` writes neo's entry (`agent.json`, with the archives' checksums, and the icon) from a release's archives. neo is **not** published there: the registry needs a public repository and public archives, and a pull request opened by its owner.
