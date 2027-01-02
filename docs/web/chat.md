# Chat

Talking to an agent in the browser. [All the pages about the interface](../web.md).

The first screen offers the agent and the project under the title, and the model under the input. The conversation is created when you send the first message.

![Chat: first screen, settings before writing](../assets/screenshots/web/chat-home-en.png)

![Chat: a conversation with an answer in Markdown (table, code)](../assets/screenshots/web/chat-conversation-en.png)

![Chat: a conversation, light theme](../assets/screenshots/web/chat-conversation-light-en.png)

**Welcome.** A person with no conversation yet is greeted once, whatever the browser they use: what neo does, the agents they can use, the company's message and contact, and one thing to try. When something is still to set up (a service to connect, a Slack or Teams account to link), it is listed too, with a link to *Settings › Integrations*. In personal mode, it also points to choosing a model and creating a project. *Help › Show the welcome again* opens it again.

![Welcome of a new person](../assets/screenshots/web/welcome-en.png)

## Adding something: the "+" button

**+** attaches an image or a file (or drop it on the conversation, or paste a screenshot). On a phone: **Take a photo**, **Photo library** (an iPhone's HEIC is converted to JPEG) and **Attach a file**. The same menu holds *Plan mode*, *Compare models*, *Learn from this conversation* and the shared space.

![Chat: the "+" menu attaches an image or a file and holds plan mode](../assets/screenshots/web/chat-plus-en.png)

![Chat on a phone: the "+" menu offers the camera, the photo library and files](../assets/screenshots/web/chat-mobile-plus-en.png)

## Setting the model: the model's button

The model's button *sets*: model, effort, speed and **autonomy** (ask / balanced / free: how much the agent asks before acting). An orange dot says that autonomy is "free".

![Chat: the model's button opens its settings](../assets/screenshots/web/chat-options-en.png)

**Reasoning effort.** The selector only offers the levels the model accepts and says what each one changes. A recent Claude or GPT has five or six, a DeepSeek three. *Automatic* lets neo take the middle level; an external harness (Claude Code, Codex…) then keeps its own. A model without reasoning has no selector. The full rule is in [config.md](../config/models.md#which-effort-is-sent).

![Chat: the effort selector](../assets/screenshots/web/chat-effort-en.png)

The bar's animation is chosen in Settings › Appearance › *Effort animation* (pixels by default, particles, chevrons, mountains, neurons or synthwave), with its colors. It freezes when the system asks for reduced motion.

![Settings: effort animation](../assets/screenshots/web/settings-effort-animation-en.png)

**The model's reasoning.** Some models publish their thinking before answering. By default it is **hidden**: while waiting, you only see "Thinking… 12 s". Settings › Appearance › *Model reasoning* keeps it *collapsed* (a line to open) or *shown*. The choice stays in the browser; everyone's default is set in the [configuration](../config/server.md#interface--what-the-web-interface-shows).

![Settings › Appearance: the model's reasoning, hidden by default](../assets/screenshots/web/settings-appearance-en.png)

## Commands and mentions

Typing `/` at the beginning of a message opens the list of the interface's commands, yours and those of the agent's skills: `/compact` (summarizes the context), `/new`, `/title <title>`, `/model [name]`, `/plan [on|off]`, `/matrix [on|off]`, `/yolo [on|off]`, `/undo`, `/skill` (rereads the conversation, remembers what matters and creates a skill if a procedure can be reused), `/help`. A command is never sent to the model, nor is an unknown `/word`.

![Chat: "/" opens the list of commands and skills](../assets/screenshots/web/chat-slash-en.png)

`@` at the beginning of a word offers the agents, then the recent conversations. An agent is inserted as `@name`; a conversation as a readable reference that the agent can find again with its session search. Nothing is sent or started until you confirm.

![Chat: list of @ mentions](../assets/screenshots/web/chat-mentions-en.png)

**Keyboard.** In an empty field, the up arrow brings back your last message; during a turn, Esc from the field stops the agent. `?` shows all the shortcuts. On a touch screen, Enter goes to the next line and the button sends.

## Approvals

For a file, the card shows what will be written (the content, or the lines removed and added); for a command, the command. It recalls what "For the session" and "Always" cover, and the time left before the automatic refusal. In the half second when a card appears, clicks and keys are ignored: a double click on the previous one does not approve the next.

**Files read.** The result of `read_file`, once the tool call is opened, is shown with the colours of the file's language and its line numbers in the margin: copying leaves them out.

**Search your conversations.** When no conversation holds every word of the search, those that hold all but one are shown, and the missing word is named (up to six plain words; a search with quotes, `OR`, `NOT` or `*` stays exact).

**How well it finds.** On a set of 20 questions in French and English (accents, plurals, endings, exact codes), 18 find their conversation first; the two misses are endings the search does not relate (`hire` for “hiring”, `translate` for “translation”). On 100,000 messages in SQLite, on a 4-core machine, a search takes about 50 ms, and about 120 ms for a word that nearly every message holds. Measured by `crates/store/tests/search_measure.rs`.

**Rate an answer.** (An administrator can turn this off with `interface.ratings: false`.) Under the final answer of a turn, in the Chat, Code and Oracle, two buttons say whether it was good or bad; for a bad one you can name why (wrong, incomplete, too long, not what was asked) and write a comment, which you and an export of your data keep. There is one rating per person and per answer: press again to take it back. Your ratings are part of your data export and erasure, and leave with the conversation. The agent does not see them. Administrators read counts per agent and model, without any conversation or name, in *Settings › Usage* (the share of good answers from 5 ratings) or at `GET /api/ratings`; *Export as JSON* (`GET /api/ratings/export`) gives each rating with its agent, model, reason and day, without name, conversation or comment. On a bad one, **Prepare a test case** asks what a good answer must contain and downloads a [`neo eval`](../cli/eval.md) file with your messages, the agent and the model: read it again, then keep it.

**Stop asking for what you always accept.** After you accept the same command three times, the next card suggests a rule: *Accept and stop asking for* `cargo test …`. Nothing changes until you press it. The rule is narrow:

- it only covers your own conversations, with that agent, in that folder;
- `…` stands for other names (a test, a package, a file of the folder), and only for common development tools (`cargo test`, `git diff`, `pytest`, `ls`…); any other command is covered to the letter;
- an option the rule does not show always asks, and so does a command that is dangerous, chained, redirected, or that installs packages;
- it never applies to a scheduled task, nor once the conversation has read outside content (web, e-mail).

A refusal starts the count again. Your rules, with how often each one was used, are at the bottom of Settings › **Agents**, where you can remove them. `approvals.suggest_rules: false` turns all this off ([config.md](../config.md)).

![Chat: after three times, the card suggests to stop asking](../assets/screenshots/web/chat-approval-rule-en.png)

When a conversation you are not looking at is waiting for an approval or an answer, a **banner** says so on every page, along with a badge on the Chat entry, the title of the browser's tab and, if the page is hidden, a notification if you turned them on. For an agent of a **room**, the banner names the room.

*Stop asking for approval in this conversation* (menu "…") turns the cards off; a *No confirmation* badge reminds you.

## Plan mode

In the **+** menu, *Plan mode* makes the conversation read-only: the agent explores, then submits a plan. It is displayed in a card with *Approve and run* (the agent acts) or *Keep planning* (with an optional comment). It needs the tools (`tools.enabled`). Not to be confused with *Approve the plan*, which reviews the list of steps.

![Chat: plan mode turned on in the options](../assets/screenshots/web/chat-plan-mode-en.png)

## Files modified by the agent

Menu "…" → *Files modified by the agent* (or "Review and restore" under an answer that changed files): the list of files the agent wrote, with each one's diff. A diff shows the real line numbers in the margin, before and after; copying the code does not take them.

- *Restore* returns to the state before the agent (the current state is kept first, so it can be undone).
- *Keep* removes the file from the list without touching it.
- **Commit these files…** stages these files, has the conversation's model write a message that you review, then commits. Never a push.

This relies on the tools daemon's snapshots: `tools.checkpoints.enabled` (off by default).

![Chat: files modified by the agent, diff and Restore / Keep](../assets/screenshots/web/chat-changed-files-en.png)

## Tabs, retries and drafts

- **Tabs**: as soon as you have opened two conversations, a row of tabs (six at most) lets you switch. A dot says where each one stands: pulsing for a turn in progress, orange when the agent is waiting for you, green for an unread answer.
- A file changed by the agent is shown as a diff in the detail of the tool, with the colours of its language.
- **Regenerate and edit**: under the last answer, *Regenerate* removes the exchange and sends your message again; the pencil on your last message puts its text back in the input.
- **Branch**: from an answer, or for the whole conversation (menu "…"), a copy opens with **its own files**, as they were at that point; the original does not move. A folder of the machine is not copied: both conversations work in it. A line says so, and names the files that could not be put back (`tools.checkpoints.enabled` keeps what that needs).
- **Retry**: when a turn ends with an error, the last message is sent again as is, without being doubled.
- **One conversation = one address**: reloading, the Back button, a bookmark and a notification bring you back to it. A queued message belongs to its conversation and never leaves elsewhere.
- **Archived conversations** open from the bottom of the list.
- **Unsaved changes**: every page with an editor asks before you leave a modified document. **Ctrl+S** saves in Files and Memory; if the agent has changed the file in the meantime, the save stops and asks you instead of overwriting.

![Chat: tabs of the open conversations](../assets/screenshots/web/chat-tabs-en.png)

**First visit.** If the model offered has no API key, the empty screen says so and lets an administrator paste it on the spot (it goes to the server's vault, then is tried). A refused account sees its identifier and what to add to `auth.allowed_logins`.

## Dictation

A microphone button records, then inserts the transcribed text into the message without sending it. It appears if the server declares [`routing.voice`](../config.md) (a transcription model), if the browser has a microphone and if the page is in HTTPS or on `localhost`. No key goes through the browser.

## The agent's browser and screen

With [`web.browser.enabled`](../config/web-and-screen.md#webbrowser--a-browser-for-the-agent), the agent opens pages in a real isolated browser, reads them and uses them. A card precedes each click, each input and each choice: it names the element and the site. Its screenshots arrive in the thread as artifacts.

When the agent uses a windowed program, the *Agent's screen* panel shows it live, next to the conversation. You can **take control**, make a gesture yourself, then give it back: [a screen for the agent](../computer-use.md). You can also [show it a task](../computer-use.md#showing-a-task), and it makes a skill of it.
