# Workflows: dependent tasks between sub-agents

A **workflow** is a graph of tasks, each done by its own sub-agent. A task starts once the tasks it needs have completed **and passed their check**, and reads their deliverables. Independent tasks run together. One report comes back to the conversation at the end.

Off by default:

```yaml
delegation:
  workflow:
    enabled: true
```

Then ask in your own words ("plan this change, implement it, test it, then review it"). The agent sends the graph with the `workflow` tool and **a card shows it to you before anything starts**, on every run.

## When to use what

| Need | Tool |
|---|---|
| One or a few independent jobs | `delegate_task` |
| The same step on many items, then a synthesis | `fan_out` ([Matrix mode](web/sub-agents.md#matrix-mode)) |
| Steps that depend on each other, or branches that join, each to be verified | `workflow` |
| Work followed over days, assigned to people or agents | the [Kanban board](web/projects.md#tasks) |

## A task

| Field | Meaning |
|---|---|
| `id`, `goal` | Its name (`a-z`, `0-9`, `_`, `-`) and what its agent must do |
| `needs` | The tasks it waits for and reads |
| `agent`, `toolsets`, `context`, `worktree` | As for a sub-agent: [custom agent](cli/customize.md#custom-agents), narrower tools, extra context, own Git copy |
| `output_schema` | A simple JSON schema its final reply must fit |
| `check` | How its deliverable is verified (below) |
| `retries` | Further attempts after a failed one, told why it failed |
| `max_rounds`, `timeout_s`, `max_tokens` | Its budget: tool rounds, seconds, and the tokens after which it is not tried again |

### Checks

An agent saying it succeeded is not a check. **A task others wait for must have an `output_schema` or a `check`**; the graph is refused otherwise. A task nobody waits for may have none: the report then says it was *not checked*.

| Check | Passes when | Nature |
|---|---|---|
| `output_schema` | the reply is JSON that fits | deterministic |
| `expect` / `forbid` | the texts are all present / all absent (case ignored) | deterministic |
| `command` | the command, run in the session's folder, exits with 0 | deterministic |
| `review` | another agent, which can only read, approves the deliverable against your criteria | a model's judgment |

They run in this order and stop at the first failure. A `command` goes through the same approval, rules, hooks and isolation as a command the model runs: you may be asked. It cannot be combined with `worktree`.

## Example: plan, implement, test, review

```json
{
  "title": "Fix the date parser",
  "tasks": [
    {"id": "plan", "goal": "Find why ISO week dates fail to parse and list the changes to make",
     "toolsets": ["read"],
     "output_schema": {"type": "object", "properties": {"steps": {"type": "array", "items": {"type": "string"}}}, "required": ["steps"]}},
    {"id": "implement", "goal": "Apply the plan", "needs": ["plan"], "retries": 1,
     "check": {"command": "cargo build"}},
    {"id": "test", "goal": "Add tests for the ISO week dates", "needs": ["implement"], "retries": 1,
     "check": {"command": "cargo test"}},
    {"id": "review", "goal": "Summarise the change", "needs": ["test"], "toolsets": ["read"],
     "check": {"review": "Every step of the plan is done and nothing unrelated changed"}}
  ]
}
```

## Limits

A graph is checked before it starts: no cycle, and at most `max_tasks` tasks, `max_depth` in a chain, `max_fan_out` waiting for the same one.

A run spends at most `max_tokens`, `max_cost_usd` and `max_seconds` (see [`delegation`](config/agents.md#delegation--sub-agents)); a call may ask for narrower `limits`, never wider ones.

An agent starts with what the run (and its task, `max_tokens`) have left: once it has spent that, its tool calls are refused, it says in plain text where it stands, and the attempt fails. Agents at work at the same time each get what was left when they started, so together they may pass a limit by what the others spend meanwhile; the call that crosses it is paid.

The time limit cuts them too. The daily budgets apply too.

## Failure, cancellation, partial results

- A failed attempt is retried as many times as the task asked. Part of its changes may already be in place; the new attempt is told so.
- A task that fails for good **skips** what waits for it, directly or not. The other branches go on. With `fail_fast: true`, everything stops instead.
- `workflow` action `cancel`, or `workflow.cancel`, stops the agents at work; the report gives what completed. Interrupting the conversation cancels the run and sends no report.
- The status of a run is `completed`, `partial`, `failed`, `cancelled`, `limit` or `interrupted`.
- One workflow runs at a time in a conversation.

## Resuming

The graph and the state of each task are saved with the conversation (the 50 latest runs). `resume` (`workflow` action, or `workflow.resume`) runs again only what did not complete; `limits` may be given again. A task that was at work goes on from its own history when it can, and is told that a call without a result may or may not have taken effect.

After a restart a run is `interrupted`: the one of a server that stopped, or of a `neo` terminal or editor that is gone (a run another live process works on is left to it). **Nothing resumes by itself** unless `delegation.workflow.auto_resume` is `true` (default `false`). With it, the server resumes at its start the runs it can resume without a person:

- no task that was at work had a call with an effect (anything but reading) left without its result;
- a task with `worktree: true` starts over, so it must not have made any call with an effect at all;
- the conversation still exists and is not archived.

The others wait for you. Approvals stay what they are: with nobody there, a card expires and counts as a refusal. A `command` check may run a second time.

In the web interface, the last unfinished graph of a conversation shows above the message box: each task and what it waits for, with **Resume** or **Stop**.

![A graph cut on the way, in the web chat](assets/screenshots/web/chat-workflow-en.png)

In a terminal:

```
neo sessions workflows <ID>
neo sessions resume <ID> --workflow <RUN>
neo sessions trace <ID> --timeline <RUN>
```

The last one shows every pass of the run and [the restarts between them](tracing.md#work-that-outlives-its-trace).

## Permissions

The agents of a workflow are ordinary sub-agents: the tools of the conversation or fewer, the same approval cards, the same profile policy. None of them can start a sub-agent, a dispatch or another workflow.

## What is reused

| Piece | Where it comes from |
|---|---|
| Agents, their tools, approvals, time limit, history and usage | sub-agents (`delegate_task`) |
| Custom agents, `output_schema`, worktrees | the same |
| Background run, one report, cancellation with the conversation | as Matrix mode (`fan_out`) |
| The graph, checks, retries, limits and saved state | new, specific to workflows |

The Kanban board keeps its own tasks, parents and workers; a workflow does not create cards there.

## API

JSON-RPC, on a live session: `workflow.list {session_id}`, `workflow.cancel {session_id, run_id}`, `workflow.resume {session_id, run_id, limits?}`. The web interface shows the cards of the sub-agents and the graph.
