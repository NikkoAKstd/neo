# Turns cut short, and going on with them

A long turn can be cut off by a restart, an update or a crash. neo writes down each turn as it goes, so that you can see what happened and go on, **without a command being run a second time behind your back**.

## What is recorded

For every turn of an agent, on the server or run by `neo` in the terminal or in an editor:

- its state: `running`, `completed`, `failed`, `cancelled` (you stopped it), `interrupted` (the server stopped it), `needs_reconciliation`, `resumed`, `abandoned` or `superseded` (the conversation went on without it);
- for every tool call: the tool, its state and a SHA-256 digest of its arguments. The arguments and results stay in the conversation, as before; **no secret and no payload is copied into the run journal**.

A call is marked as started, on disk, **before** its tool is invoked. If that cannot be written, the call is not made.

| State of a call | Meaning |
|---|---|
| `succeeded`, `failed` | it finished, its result is in the conversation |
| `not_run` | it never started |
| `interrupted` | it was cut off, but it only reads (files, search, web): calling it again changes nothing |
| `unknown_outcome` | it had started and nothing says whether it took effect |
| `reconciled_done`, `reconciled_not_done` | you checked |

Commands, file writes, MCP tools, delegation and everything that is not in the read-only list are treated as having an effect, whatever they declare about themselves.

## After a restart

Before anything else starts, the server looks at the turns that were still running. It writes the missing results into the conversation ("outcome unknown", "not run"), so that the model never takes an unknown call for one that did not happen. **It resumes nothing by itself.**

## Going on

In the web interface, a conversation whose last turn was cut off shows a card with its calls: say what happened to the unknown ones, then **Resume** or **Give up**.

![A turn cut off by a restart: what is known of its calls, and what you can do](assets/screenshots/web/chat-interrupted-en.png)

In a terminal (`neo --resume` and `neo --continue` say when a turn waits):

| Command | Effect |
|---|---|
| `neo sessions runs <ID>` | the last turns of the conversation and their calls |
| `neo sessions reconcile <ID> <CALL> --done` or `--not-done` (`--note` optional) | you say whether an unknown call took effect |
| `neo sessions resume <ID>` | the agent goes on, in this terminal |
| `neo sessions abandon <ID>` | nothing will be resumed |

The same, as JSON-RPC methods of the WebSocket API. `session.resume` returns an `interrupted_run` object when a turn waits for you.

| Method | Parameters | Effect |
|---|---|---|
| `run.list` | `session_id` | the last runs of the conversation and their calls |
| `run.reconcile` | `session_id`, `run_id`, `step`, `happened` (true or false), `note` (optional) | you say whether an unknown call took effect |
| `run.resume` | `session_id`, `run_id` | the agent goes on in the same conversation |
| `run.abandon` | `session_id`, `run_id` | nothing will be resumed |

A run with an unknown call cannot be resumed until you have reconciled it. There is no default answer.

Resuming is an ordinary turn of the same conversation:

- same tools and permissions, frozen with the conversation; same approval cards. Approvals you had given "for this session" are kept in memory only, so **you are asked again after a restart**;
- plan mode, if it was on, is on again;
- a call that you reported as done is refused if the agent asks for it again with the same arguments; a call that had succeeded before the cut is refused the first time, with an explanation;
- it is refused if the conversation changed since the run stopped.

## The terminal and the editor

A turn run by `neo` itself is written like one of the server. While its process lives, nobody takes it over: it holds a lock in `run-owners/` of the data folder. Once the process is gone (closed terminal, crash, kill), the next `neo` command, or the server, closes the run as cut off. With a database shared by several machines, a turn is only closed by the machine that ran it.

Scheduled and Kanban turns are recorded too but are not resumed by hand: their own scheduler decides to run them again.

## Guarantees and limits

- neo **does not offer exactly-once execution**. A command may have run when the server stopped; only checking the real state tells. That is what `unknown_outcome` says.
- The tool daemon is a separate process: a command may still be running there after the server is gone.
- The refusal of repeated calls compares tool and arguments. The same effect obtained another way (another command, another path spelling) is not detected.
- A tool that answers "error" may have partly acted; it is recorded as `failed`, as the model saw it.
- Not recorded: models served by an external harness (`engine-*`), which run their own tool loop.
- Sub-agents are covered by their parent's call (`delegate_task`, `fan_out`); they keep [their own records](cli/commands.md#conversations).
- The last 50 runs of each conversation are kept, and they are deleted with it.

## Storage

Two tables, `agent_runs` and `agent_run_steps` (database migration 101, SQLite and PostgreSQL), applied at startup. An older neo refuses a database that a newer one has migrated: take a [backup](migration.md) before downgrading. Turns run before the update have no record.
