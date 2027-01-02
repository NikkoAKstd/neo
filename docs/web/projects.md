# Projects, rooms and tasks

Grouping conversations, making agents work together, and planning. [All the pages about the interface](../web.md).

## Projects, shared spaces and rooms

![Projects: host folders and their conversations](../assets/screenshots/web/projects-en.png)

A project groups conversations around a working folder. When you create one, choose:

- **a folder of the host**, declared in `tools.roots` ([giving a folder](../administration/host-folders.md));
- **a folder managed by neo**: a shared space, which its conversations work in. Deleting the space deletes the project.

![New project: a host folder or a folder managed by neo](../assets/screenshots/web/project-new-en.png)

**Sharing.** Sharing a project only **shows** it. The right to a space's files is an invitation, given agent by agent in **Share**: no access, read-only, or read and write (which also means "can run commands"). The project's page shows who has access.

![A project linked to a shared space: who has access, and its rooms](../assets/screenshots/web/workspaces-en.png)

**Documents.** Drop PDFs or notes on the project's page: its conversations look for the answer there and cite the page. See [Asking your documents](../documents.md).

![Project: the documents dropped](../assets/screenshots/web/project-documents-en.png)

Each conversation has a "…" menu to move or delete it.

![Projects: a conversation's menu](../assets/screenshots/web/projects-delete-menu-en.png)

**Rooms.** Several agents answer each other through `@handle`. A room created from a space **follows its members**: an invited agent enters it, an excluded one leaves. A room whose members were chosen by hand does not follow; a banner points out the agent who joined the space.

![Rooms: several agents that answer each other through @handle](../assets/screenshots/web/rooms-en.png)

## Tasks

![Tasks: Kanban board](../assets/screenshots/web/kanban-en.png)

- **Four views**: *Columns*, *List* (sorted by priority; check lines to change several at once), *Week* and *Calendar* (drag a task to another day to change its due date).
- **Quick entry**: `Title !! @agent #label ^friday`. `!` to `!!!` is the priority, `@name` the agent, `#word` a label, `^day` the due date (a weekday, `2026-12-20`, `20/12`…). An unrecognized word stays in the title.
- **Chaining**: a task's page lists what it is waiting for and what follows. You can add a follow-up, or split it into sub-tasks, one per line (twenty at most).
- **Tools of the board**: state, active workers, orchestrator, default agent, automatic splitting, export and import. **Tools of a task**: write the spec, split with AI, estimate, work log, reassign, stop a run, attachments.

![Tasks: chaining and splitting](../assets/screenshots/web/kanban-task-chain-en.png)

![Tasks: List view](../assets/screenshots/web/kanban-list-en.png)

![Tasks: Week view](../assets/screenshots/web/kanban-week-en.png)

![Tasks: the board's tools](../assets/screenshots/web/kanban-tools-en.png)

![Tasks: a task's tools](../assets/screenshots/web/kanban-task-tools-en.png)

## Recurring tasks

In [enterprise mode](../enterprise.md#tasks-whose-name-they-work-in), each scheduled or board task shows whose name it works in; from there you choose who reads its results, hand it over or accept one offered to you.

![Recurring: scheduled tasks](../assets/screenshots/web/cron-en.png)

You choose the schedule (every day, some days, every month, every N hours, only once…) and read it back in plain words before saving; **Advanced** keeps the five-field cron. A task created here follows **your browser's time zone**; one created elsewhere keeps its own, displayed when it differs.

- A task can work in a **shared space**: its agent must be a member of it. Without a choice: the agent's private space.
- It can deliver its result to a room.
- It can also start when an address is called (GitHub, an alert, a form): [incoming webhooks](../webhooks.md).

### Check with a script, without a model

A task can run a script before, or instead of, calling a model. Put the file in `<data folder>/cron-scripts/` (a name ending in `.sh` or `.py`, at most 16 KiB, owned by the server's user or root, writable by no one else), then ask an agent to use it in a scheduled task, by its name:

| Option | What it does |
|---|---|
| `monitor` | the script runs first; if its output has not changed since the last time, the run is skipped and no model is called |
| `script` | its output is added to the task's instructions |
| `script` with `no_agent` | the script alone: its output is the result, and an empty one sends nothing |

The approval card shows the beginning of the script and the fingerprint of the file: a file changed since is not run, and the run says so. Scripts run isolated, under the network rules of the tools. `cron.agent.scripts` turns them off. The Recurring screen does not choose them yet.

The **Results** tab is the inbox of finished runs: unread ones are counted on the menu, **Answer** resumes the run's conversation.

![Recurring: results of the runs](../assets/screenshots/web/cron-inbox-en.png)
