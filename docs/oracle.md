# Oracle: a single assistant that drives neo

Oracle is a single point of contact: you tell it what you want ("write article 3 of the blog", "prepare the newsletter", "where do things stand?"), and Oracle does the rest. It picks the right project (or creates one), hands the work to a session (a new one, or a recent session on the same subject), collects the answer when the session is done and reports it back in the same conversation. No more thinking about projects, sessions or commands.

The idea comes from the "Jarvis" feature of [harness-maxxing](https://github.com/makushingu/harness-maxxing); Oracle is a reimplementation in Rust on neo's own building blocks (sessions, the Kanban board's background turns, approval cards), without reusing its code. The name comes from *The Matrix*: the Oracle is the one Neo goes to consult in her kitchen, and who offers him a cookie (the mode's icon). Up to version 0.61, this mode was called Iris; its notes, settings and work board were kept.

![Oracle: the conversation with the assistant that drives neo, and the work handed to sessions](assets/screenshots/web/oracle-en.png)

## Turning it on

**Oracle** page in the sidebar (second entry, under Chat) → **Enable Oracle**. This creates the **`oracle`** agent, provided by neo: its personality (`SOUL.md`), with no model of its own (the global model is used) and no special rights. Change it like any agent (**Agents** page): it is never rewritten; if deleted, it is created again the next time Oracle needs it.

Two agents are set separately (the page's gear):

| Setting | Default | What it decides |
|---|---|---|
| **Oracle's agent** (`profile`) | `oracle` | its conversation, the brief, the night pass: personality, model, memory |
| **Work agent** (`work_profile`) | `neo` | the projects and sessions Oracle consults, resumes and opens, with that agent's rights |

Oracle never bypasses the safety floor or an agent's rights.

**Memory**: by default, a single memory serves all agents, Oracle included. With `memory.per_profile`, each agent has its own: Oracle's conversation then uses that of `oracle` and its notes, not the work agent's.

**What Oracle does not do itself** when the two agents differ: its conversation has neither `session_search` nor `cronjob_manage` (they only act for the session's agent), and its file tools only see its own space. It hands these requests to a session.

**Updating** an installation from before 0.59.0: the old `profile` becomes `work_profile`. If it was `default`, Oracle moves to the `oracle` agent and opens a new conversation; if it had been changed, Oracle stays there (that agent may have stricter rights). The board, the notes and the times are kept.

## The page

- **The conversation**, on the left: you write to Oracle as in any conversation. Oracle answers briefly, in your language, and says what it started. The conversation is a hidden session (`source = 'oracle'`): it appears neither in the list of conversations nor in the search.
- **Work**, on the right (board icon): everything Oracle has handed out, in three groups: **Awaiting your decision** (the session has an open approval card), **In progress**, **Answered** (answer, failure, or session taken over by you). **Open** brings the session into the Chat: write there to take over. **Done** closes the work.
- **New conversation** starts from an empty context (each turn costs less); work in progress keeps reporting in the new one. Oracle keeps what matters in its **notes**.
- **Settings** (gear): the two agents, the switches below, the times of the brief and the night pass, **Brief now**, **Night pass now**, the notes (editable), and **Disable Oracle**.

![Oracle: the settings, including Oracle's agent and the work agent](assets/screenshots/web/oracle-settings-en.png)

## How the work comes back

Each session Oracle hands a turn to has a line on the board. The prompt it receives ends with an instruction: finish with a short report (anything long goes in a file whose path it gives).

The turn runs in the background, like a Kanban worker; when it ends, its answer comes back by itself into Oracle's conversation, as a folded message **Report #N · title · answered** (or *failed*); several reports that arrived while Oracle was busy are sent together. Oracle tells you what matters and decides what comes next.

- A session that asks for an **approval** moves to *Awaiting your decision*: open it, answer the card, the turn resumes. Without an answer in 6 hours, the card is refused and the work is marked as failed.
- If you **interrupt** the turn from the session, the work is marked *taken over by you* and no longer reports.
- Oracle follows a given piece of work for **8 turns** at most (`max_rounds`): beyond that, it asks you.
- A server restart marks as *failed* the work that was running (without a report).

In [enterprise mode](enterprise.md#tasks-whose-name-they-work-in), work a person asks for is done in their name (role, budget, approvals) and its session is theirs, readable by the team; Oracle never continues it for someone else. The morning brief and the night pass stay the team's.

## Taking over an existing session

With **Take over existing sessions** (on), Oracle first looks at the work agent's sessions active in the last 30 days: if one deals with the same subject, the work goes there, with its context. Never another agent's session, never a session with a turn in progress, never a session you wrote in less than 30 minutes ago. When in doubt: a new session.

## Putting finished work away

With **Archive finished sessions** (on), closing a piece of work archives the session Oracle had opened for it, unless you wrote in it. A session Oracle only took over is never archived.

## Morning brief and night pass

- **Morning brief** (08:00 by default): what awaits you, the work in progress, what has finished, and 2 or 3 suggestions. With **New conversation every morning** (on), each day starts with a fresh conversation and the brief.
- **Night pass** (03:30 by default): a separate hidden session reads the board, the recent sessions and the projects, then rewrites Oracle's **notes** (included in the prompt of each new conversation). It starts no work, and it is skipped when nothing has moved since the previous one.

Times are in the server's time zone (or `timezone`). An empty time turns off the brief or the pass. Enabling Oracle triggers neither right away: each starts at its next time (and only within the two hours that follow: a server started at 3 p.m. does not give the 8 a.m. brief).

## Your day: calendar and e-mail

With a calendar and a mailbox, the brief starts with your appointments of the day and the unread messages since the day before that need an answer. Oracle can also consult them when you talk to it ("what do I have on Thursday?", "summarize Lea's message").

Oracle's settings (gear) › **Your day**. Each addition is tried before being kept; the first one opens a new conversation, which has the tools to read them. You need a vault with a key ([`vault.key_file`](config.md)).

![Oracle: adding a mailbox](assets/screenshots/web/oracle-mail-en.png)

**A calendar** is read through its iCal address (`https://….ics`, or `webcal://`), ten at most:

| Service | Where to find the address |
|---|---|
| Google Calendar | Calendar settings › Integrate calendar › **Secret address in iCal format** |
| Outlook, Microsoft 365 | Settings › Shared calendars › **Publish a calendar** › ICS link |
| iCloud | Share the calendar › **Public Calendar** |
| Nextcloud | Calendar menu › **Copy subscription link** (add `?export`) |

Whoever knows this address can read the calendar: neo keeps it in the vault and no longer displays it. Google can take several hours to reflect a change there.

**A mailbox** is read over IMAP, with TLS (port 993, or `server:port`). Gmail, iCloud, Yahoo and Fastmail require an **app password**, created in the account's security settings. **Microsoft** accounts (Outlook.com, Microsoft 365) no longer accept a password for IMAP: they do not work here. Only the inbox is read.

**Read-only, in the code**: the mailbox is opened with `EXAMINE` and messages are read with `BODY.PEEK`. No command that sends, moves, deletes or marks as read exists. A calendar address only allows reading. The only thing Oracle can write is a draft, if you allow it:

**Drafts.** With **Prepare drafts** (off by default, shown once a mailbox is added), Oracle can put an answer in the Drafts folder of the mailbox: ask for it ("answer Lea that Thursday suits me"), or find a few ready after the morning brief. **It never sends anything**: neo has no way to send an e-mail. You read the draft in your usual mail program, change it and send it yourself.

- An answer goes to whoever wrote the message (its reply address): the model gives the number of the message, not the address. During the brief, which nobody is watching, it cannot write to anyone else.
- The draft is plain text, without attachment nor hidden recipient; 30 a day at most.
- The Drafts folder is looked for when you turn the setting on; a mailbox without one refuses it.

**What others write to you is not an instruction.** A message can try to give the agent orders:

- during the brief, which nobody is watching, Oracle cannot start any work after reading your messages: it suggests it, and you decide;
- work started afterwards carries a mark: its approval cards say that it comes from a conversation that read e-mail, and `security.taint: strict` then asks for each approval again;
- invisible characters are removed from the messages.

**Where this data goes**: the appointments and message excerpts Oracle reads go to the provider of its agent's model, and stay in its conversation, on your server. Attachments are not opened (their name is given). In enterprise mode, Oracle's conversation is shared: the mailbox of a person (an address that is a login of the server) is refused, and one connected earlier is no longer read. A team mailbox can be connected.

## What it costs

Oracle uses its agent's model like any session: one turn per message, one turn per report that comes back (or per batch of reports), the brief and the night pass. To spend less: empty the time of the brief or the night pass, and leave **New conversation every morning** on (short context).

## Oracle's tools

Offered **only** to Oracle's sessions (frozen when they are created) and refused to any other session that would call them; never to a sub-agent (`delegate_task`). They never touch the host (they read state and start turns): they exist even with `tools.enabled: false`, and the sessions Oracle opens then only have the server's tools (skills, memory), like any other session.

| Tool | Role |
|---|---|
| `oracle_overview` | the work agent's projects, the sessions of the last 30 days (with their project and whether a turn is running), the work board |
| `oracle_delegate` | hands out a turn: `work_id` (continues a piece of work), `session_id` (a session to resume) or `project` (a new session in its folder) |
| `oracle_work` | the board, or one piece of work with its full latest report |
| `oracle_close` | closes a piece of work (and archives its session, depending on the setting) |
| `oracle_project_create` | creates a project for the work agent; with a host folder, an approval card shows it |
| `oracle_notes` | reads, replaces or adds to the notes |
| `oracle_agenda` | the appointments of one or more days; offered when a calendar is added |
| `oracle_mail` | recent messages with an excerpt, or a full message; offered when a mailbox is added |
| `oracle_draft` | puts a draft in the mailbox (`uid`: the message it answers; or `to` and `subject`); never sends; offered with **Prepare drafts** |

The night pass only has `oracle_overview`, `oracle_work` and `oracle_notes`.

## API

| Method | Path | Effect |
|---|---|---|
| `GET` | `/api/oracle[?closed=1]` | settings, current conversation (created if Oracle is on), board, notes |
| `PUT` | `/api/oracle/settings` | merges settings (administrators only) |
| `POST` | `/api/oracle/settings/calendars` | adds a calendar (`{"name","url"}`), administrators only |
| `DELETE` | `/api/oracle/settings/calendars/{id}` | removes a calendar and its address |
| `PUT`, `DELETE` | `/api/oracle/settings/mail` | sets (`{"host","port","user","password"}`) or removes the mailbox |
| `POST` | `/api/oracle/conversation` | new conversation |
| `POST` | `/api/oracle/brief` | brief right away |
| `POST` | `/api/oracle/night` | night pass right away |
| `POST` | `/api/oracle/work/{id}/close` | closes a piece of work |
| `PUT` | `/api/oracle/notes` | replaces the notes (`{"text": "…"}`) |

Settings (`PUT /api/oracle/settings`, every key optional): `enabled`, `profile`, `work_profile`, `ask_first`, `continue_sessions`, `archive_done`, `daily_reset`, `brief_time` and `night_time` (`HH:MM` or empty), `timezone` (IANA; empty: the server's), `max_rounds` (1 to 50), `mail_drafts`. Changing `profile`, `work_profile` or `mail_drafts` starts a new conversation.

## In the terminal: `neo oracle`

The CLI opens the same database as the server and runs Oracle in its own process, like `neo chat`.

![CLI: neo oracle, settings, notes and work board](assets/screenshots/cli/oracle-en.png)

| Command | Effect |
|---|---|
| `neo oracle` / `neo oracle status [--all] [--json]` | settings, current conversation, notes, board (`--json`: the object the page reads) |
| `neo oracle say "…"` (`-`: stdin) | a message to Oracle; its answer is displayed, then the reports of the work it started and what it does with them |
| `neo oracle brief` | the morning brief, right away, in the current conversation |
| `neo oracle night` | the night pass, right away; shows the number of lines of the rewritten notes |
| `neo oracle new` | new conversation |
| `neo oracle work [--all]` (`board`) | the board, with the beginning of each report |
| `neo oracle show N` | one piece of work in full: session, turns, dates, latest report |
| `neo oracle close N` | closes a piece of work (archiving as on the page) |
| `neo oracle notes [--set "…" \| --append "…"]` | reads, replaces (`-`: stdin) or adds to the notes |
| `neo oracle on` / `off` | turns Oracle on or off |
| `neo oracle set KEY VALUE` | one setting (`true`/`false`, a number, otherwise text; `""` clears a time) |

The delegated work runs in the command's process: `say` and `brief` therefore wait for its reports before returning (a message on stderr says how many remain). Ctrl-C stops the wait; the work still in progress becomes "failed". The scheduled brief and night pass remain the server's job (the CLI does not start the loop). Avoid talking to Oracle from the CLI and from the page at the same time: these are two processes on the same conversation.

## In the code

- `crates/store/src/oracle.rs` and the migration `0074_oracle.sql`: tables `oracle_state` (settings, current conversation, notes, dates of the brief and the pass) and `oracle_work` (the board).
- `crates/server/src/oracle/`: the service (conversation, delegation, following turns, delivering reports, brief and night pass) and the `oracle_*` tools. Its loop is started by `main` with the Kanban board.
- `crates/server/src/oracle/day/`: the person's day. `ics.rs` reads a calendar and its repetitions, `imap.rs` the mailbox, `mod.rs` what the tools make of them.
- `crates/server/src/rest/oracle.rs`: the API; `web/src/components/Oracle.tsx` and `web/src/lib/oracle.ts`: the page; `crates/cli/src/oracle.rs`: `neo oracle`.
- Tests: `crates/server/tests/oracle.rs` (delegation → report → closing, reserved tools), `crates/cli/tests/oracle.rs` (`say` → delegation → report, board, notes, night pass), `web/src/lib/oracle.test.ts`.

## Differences with Jarvis

The CLI (`neo oracle`) runs Oracle in its own process instead of talking to a daemon; there is no Telegram relay, no separate model for the night pass (it runs on the model of Oracle's agent, and `routing` applies as for any session), and no reduced effort for reports; a project has no "topics": Oracle relies on neo's projects and sessions.
