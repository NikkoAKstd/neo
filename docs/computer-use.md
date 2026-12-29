# A screen for the agent (`computer`)

Some programs only have windows: an office suite, an image editor, business software. With the `computer` tool, the agent **looks at a screen and uses it like a person**: it clicks, types, scrolls and presses keys.

It has two possible screens, each turned off at first:

| | The isolated desktop | Your computer |
|---|---|---|
| **Where** | on the server, one per conversation | at your place, as long as `neo computer share` runs |
| **What it sees** | the conversation's workspace, public sites | your windows |
| **Your accounts** | none | the ones that are open |
| **Setting** | `computer.desktop.enabled` | `computer.share.enabled` |

To read or change a file, run a command or read a web page, the agent has faster and safer tools. The screen is for what those tools cannot do.

**You need a model that sees images.** neo refuses the tool to models it knows to be blind, and says so. If that is a mistake, declare `supports_vision: true` on the model.

## The isolated desktop

![The agent's screen, live next to the conversation: it fills in a table in a real spreadsheet](assets/screenshots/web/computer-en.png)

Ask, for example: "Open `sales.csv` in the spreadsheet and add a total row in bold".

### Watching, and taking control

The **Agent's screen** panel opens next to the conversation as soon as the agent uses the screen (on a phone, through its button at the top of the conversation).

- **Take control**: the mouse and keyboard are yours, the agent waits. This is how you sign in to a site, or finish a delicate gesture.
- **Give it back**: the agent looks at what has changed before continuing. Closing the panel, or leaving for more than a minute, also gives control back.
- **Close the screen**: all its programs stop. What is not saved is lost.

![The agent's screen on a phone, with the mouse and keyboard taken over by the person](assets/screenshots/web/computer-control-en.png)

### Showing a task

Some tasks are quicker to do than to explain. Do it once yourself on this desktop, and neo makes a [skill](skills.md#1-skills) of it.

1. In a conversation, **+**, then **Show a task**. Choose a program: the mouse and keyboard are yours.
2. Do the task as usual. neo keeps your gestures, and what was around each click.
3. **I am done** shows you the list. Remove the useless steps, hide what must stay with you, say what the task is for, then **Make a skill of it**.

The agent looks at the pictures, asks you what it does not understand, and writes the skill. It names what is on the screen ("the Save button"), never a position: a window that moved does not matter.

![The agent's screen: the steps the person has just shown, to read again before sending them](assets/screenshots/web/computer-demo-en.png)

- **Nothing leaves before you send it.** Until then the gestures are only in the server's memory. They go when you give up, or when the server restarts.
- **A text that looks like a password is hidden at first.** Read the others again: neo does not recognise them all. After a text you hide or remove, the pictures are left out too, since it could be read in them; you can put one back after looking at it. The other pictures show what was on the screen, a name or an amount included.
- 60 gestures at most. What is typed in one go counts as one.
- This is for the isolated desktop only: neo never records what you do on [your own computer](#your-own-computer).

### What needs your approval

Opening a program, clicking, dragging, typing, pressing a key and closing a window. "For the session" applies to **this whole desktop**: it is isolated, and one card per click would no longer be read. Looking, scrolling, waiting and switching windows ask for nothing.

The tool is not offered to sub-agents, and what is written on the screen is treated as data, never as an instruction.

### What this desktop contains

- The windowed programs installed on the tools daemon's machine. The agent sees the list.
- The files of the conversation's workspace. A file saved there is visible to the other tools, and to you.
- Access to public sites through the same filtering proxy as the browser: `web.policy` and `tools.network` apply.
- A home folder that is empty at first and erased on closing. No account, no password, no file of the server.

A desktop is entitled to 2 GiB of memory. A daemon opens two at a time at most, and closes one that is no longer used (`computer.desktop.idle_s`, 15 minutes).

### Installation

Linux, tools daemon under systemd. Install the virtual display and the programs you want:

```bash
sudo apt install xvfb libreoffice-calc libreoffice-writer gimp
sudo install -D -m 0644 deploy/neo-tools.service.d/desktop.conf.example /etc/systemd/system/neo-tools.service.d/desktop.conf
sudo systemctl daemon-reload && sudo systemctl restart neo-tools
```

The drop-in allows the namespaces that isolation needs, and raises the daemon's memory. Then, in the configuration:

```yaml
computer:
  desktop:
    enabled: true
```

Restart the server: the **Doctor** in the settings (or `neo doctor`) says whether a desktop opens, and how many programs it offers. The Docker image and the Kubernetes deployment ship neither Xvfb nor these programs.

## Your own computer

Lend your screen, mouse and keyboard to **your** conversations for the time of a task: filling in business software, sorting messages, picking up a table open at your place.

The server has to accept it, once and for all:

```yaml
computer:
  share:
    enabled: true
```

Then, on your computer:

```bash
neo computer check                                       # what would be lent, without sending anything
neo computer share --server neo.<tailnet>.ts.net         # lend it, until Ctrl-C
neo computer share --server … --only Firefox,Numbers     # lend only these programs
```

![CLI: neo computer share](assets/screenshots/cli/computer-share-en.png)

Then ask in a conversation, from anywhere: "On my computer, in Numbers, add the December column".

### What the agent sees and touches

- **It asks.** A first card to see the screen, then one per program it wants to use. "For the session" applies to that program, in that conversation. The program's name comes from your computer, not from the model.
- **Some windows stay black**, and any click there is refused: password managers, the system's keychains and password prompts, neo's own web page (it could approve its own requests there).
- **Terminals and the system settings** too, unless you name them with `--only`.
- **With `--only`**, everything else is black.
- **System shortcuts** (switching windows, starting a program, locking) are refused. You open the programs, it uses them.

These rules are applied **on your computer**, just before each gesture: if another window has come to the front, nothing is done.

### Staying in control

- **Move the mouse**: the pending action is not done, and the agent looks at the screen again once you stop.
- **Ctrl-C** in the terminal, or **Stop** in the conversation: the current gesture is interrupted.
- The terminal shows each gesture. It counts the characters typed, without showing them.

### Before you lend it

- **Your accounts are open.** A click in your mailbox is a click by you. The agent is told to ask before sending, buying, publishing or deleting, but only the card protects you: grant "for the session" only to programs you would leave to it.
- **The images of your screen go to the model**, at its provider, and stay in the conversation as long as it refers to them. Close what must not be seen, or use `--only`.
- **A code editor often contains a terminal**: lending it amounts to lending a terminal.
- Only one conversation at a time uses the computer (it is free for another one 5 minutes after its last gesture); scheduled tasks and sub-agents have no access to it.
- neo's page is recognized by its window's title. To be safer, answer the cards from your phone.

### Systems

| | |
|---|---|
| **Linux, X11 (Xorg) session** | supported |
| **Linux, Wayland session** | refused: Wayland lets no program see or drive the screen this way. Choose an "Xorg" session when you log in |
| **macOS** | experimental. Allow your terminal in System Settings › Privacy & Security, under *Screen Recording* and *Accessibility*, then start it again. Only the main screen is shown |
| **Windows** | no |

What is protected, and what is not: [threat model](fr/contributing/security/threat-model-computer.md) (in French).
