# Neo for VS Code

Chat with [neo](https://github.com/NikkoAKstd/neo) next to your code. Neo reads the folder, proposes changes as diffs, and asks before it edits a file or runs a command.

You need the `neo` program (1.2 or later) on the machine that holds the folder, with a model set up (`neo setup`, or **Neo: Set Up a Model...**).

- **Diffs**: a change opens in the diff editor before it is made. It is applied to what is in the editor, unsaved text included, then the file is saved; undo works.
- **Selection**: `Ctrl+Alt+N` (`Cmd+Alt+N` on a Mac) attaches the selected lines to the next message. A right click attaches a file.
- **Commands**: type `/` for neo's commands and your skills.
- **Modes**: ask for everything, accept edits, or plan only. The model and the effort are next to them.
- **Conversations**: the clock at the top opens an earlier one, or deletes it (everywhere in neo, after a confirmation). The terminal (`neo`) and the web interface have the same ones.
- **Matrix mode**: a switch under the message box spreads a large job over many agents; the panel draws one square per agent. The agents share your project folder, and each change or command asks you as usual.
- **Questions**: when neo asks, pick one or several answers, or write your own.

Matrix mode and these questions need a `neo` as recent as the extension; with an older one, they do not appear.
- **Images**: paste one, when neo has a model that sees (`routing.vision`).

## Settings

| Setting | |
|---|---|
| `neo.command` | the program: `neo`, or an absolute path if VS Code does not find it |
| `neo.arguments` | `["acp"]`; add `"--tools", "sandbox"` to keep the agent in neo's tool daemon, or `"--profile", "NAME"` to choose an agent |
| `neo.openDiffs` | open the diff editor by itself when neo asks to change a file |

## What protects you

Without the tool daemon, a command you allow runs under your account, with your files and your network: there is no sandbox. Neo's approval rules apply, its file tools do not leave the open folder, and the extension does not start in a folder you have not trusted. It opens no port and sends nothing itself: neo talks to the model you configured.
