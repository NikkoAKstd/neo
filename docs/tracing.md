# Tracing a turn

When a turn is slow, expensive or goes wrong, its trace shows what happened, in order and as a tree: each model call, tool, approval, retry and sub-agent, with its duration and outcome.

```console
$ neo sessions trace 20260101_120000_a1b2
4f0c…  2026-01-01 12:00  9 spans  14.2s  ok

$ neo sessions trace 20260101_120000_a1b2 4f0c
neo.turn  14.20s
  chat openai/gpt-5  2.10s
  tool shell_exec  6.40s
    approval shell_exec  5.90s
  tool delegate_task  0.02s
    subagent 1  4.80s
      chat openai/gpt-5-mini  4.70s
  chat openai/gpt-5  1.30s
```

Clients of the WebSocket API use `trace.list {session_id}`, `trace.get {session_id, trace_id}` and `trace.timeline {session_id, id}`.

## Work that outlives its trace

A workflow, a Matrix run or a sub-agent may go on in another turn, or after neo restarted. Its trace cannot: the open spans were in the memory of the process that stopped. So neo writes down each **segment** of work before it starts, and what goes on with it gets a new trace **linked** to the one before. The timeline puts them end to end, under the id of the work, which never changes:

```console
$ neo sessions trace 20260101_120000_a1b2 --timeline wf_1c9e02d4
2026-01-01 12:00  turn 4f0c5b7a9d21  message  ok  3.1s  trace 4f0c5b7a
  2026-01-01 12:00  workflow wf_1c9e02d4  delegate  interrupted  end unknown  some spans are lost  trace 4f0c5b7a
  2026-01-01 12:00  subagent sa-0-7be1c3f0  delegate  interrupted  end unknown  some spans are lost  trace 4f0c5b7a
-- neo restarted --
2026-01-01 12:09  workflow wf_1c9e02d4  resume  ok  41.8s  trace 91d3a6e2
  2026-01-01 12:09  subagent sa-0-52aa90b7  resume  ok  38.0s  trace 91d3a6e2
2026-01-01 12:10  turn c7718e04b3f5  report  ok  2.4s  trace c7718e04
```

Give it any id you have: a trace, a [run](runs.md), a [workflow](workflows.md), a Matrix run, a sub-agent. With `--otlp`, every trace of the timeline comes in one document. In the web interface, a workflow that went through several passes shows them on its card.

| A segment says | |
|---|---|
| why it started | `message`, `queued` (a message that waited for the turn before), `resume`, `report` (the turn that reads results), `delegate`, `schedule`, `task` (Kanban), `follow_up`, `chat`, `api`, `room`… |
| how it ended | `ok`, `error`, `cancelled` (somebody stopped it), `interrupted` (neo stopped; the end is not known unless it had time to write it) |
| what it follows | `linked`; `missing`: there was earlier work but nothing was recorded of it (traces off, not sampled, conversation deleted, older neo); `expired`: it is older than what is kept |
| what is left of its spans | `complete`, `partial`, `none`, or `open` while it works |

**What is lost is said, never made up**: an interrupted segment has no end, and no span is invented for it.

A scheduled job or a Kanban task created by an agent is linked to the call that created it, and a task taken again to the attempt before. They run in conversations of their own: the link names the other conversation, whose timeline is read there. Messages queued behind a turn are in memory only: a restart loses them, unlike [the runs](runs.md).

## Identifiers

| Identifier | Meaning |
|---|---|
| trace id | one per turn; the same as the `run_id` of [the run](runs.md) |
| span id, parent id | the tree: a sub-agent hangs under the `delegate_task` or `fan_out` call that started it, an approval under its tool |
| `gen_ai.tool.call.id` | the call, as in the conversation and the run |
| `neo.session` | the conversation |
| `neo.work_id` | the durable id of a workflow, a Matrix run, a sub-agent or a Kanban task (`kanban:<task>`): the same after a restart |
| `neo.flow` | the first work of the chain, when it is not this one |
| `neo.cause`, `neo.origin` | why this segment started, and whether what it follows is `linked`, `missing` or `expired` |
| `neo.link.trace_id`, `neo.link.span_id` | the span it goes on with, in another trace; also an OpenTelemetry **link** in the export |
| `neo.after_restart` | what it goes on with was the work of another process |

| Span | Carries |
|---|---|
| `neo.turn` | model, tokens, number of tool calls, outcome |
| `chat <model>` | tokens (and those read from cache), cost, retries, fallback model |
| `tool <name>` | read-only or not; `via` for a call made by a script |
| `approval <name>` | the decision; its duration is the wait for you |
| `wait before a retry` | the attempt |
| `subagent <n>` | model, tokens, cost, outcome, whether it was run again on the parent's model |
| `workflow`, `Matrix` | a run: outcome, its agents under it |
| `output schema` | whether a structured answer fitted its schema |
| `compaction` | a summary of the context |
| `route model` | the choice of the model by `routing.auto`, and its duration |
| `memory review`, `skill review` | what neo does with a conversation after a turn, with its calls under it |

The calls made beside a turn (the title, a tool that asks a model) show in the same trace, and a review that runs after the turn joins the trace of the last one. A turn run by `neo` in a terminal is traced like one of the server, when the settings ask for traces.

Status: `ok`, `error`, or `cancelled` (stopped, neither a success nor a failure; exported to OTLP as `UNSET`). Cost is in billionths of a dollar (`neo.cost_nusd`), when the model has a price.

## Privacy

A span holds names, counts, durations and outcomes. **Never a message, an argument, a result, an error text or a secret**; there is no option to add them. Tool and model names are recorded as they are.

- The traces stay in your database. They leave the machine only if you set [`telemetry.otlp_endpoint`](config/operations.md#telemetry--traces-and-opentelemetry-export), and then go to that collector only.
- They are deleted with their conversation, and after `telemetry.retention_days` (7 by default). The segments too: they hold ids, times, causes and outcomes, no goal nor title.
- `telemetry.traces: false` stops the local record of spans. With a collector set, the segments are still kept, to link what neo sends after a restart. Without one, nothing is recorded; `telemetry.sample_percent: 0` stops tracing.
- On a shared server, a person reads the traces of their own conversations, like the conversations themselves.

## Not an audit log

Tracing is for understanding and measuring. It is sampled, bounded (`max_spans_per_trace`), written in the background and may lose spans under load (the log says so). What must be provable is in the [audit log](enterprise.md).

## Limits

- A model served by an external harness (`engine-*`) gives the `neo.turn` span and one span per tool the harness reports, not its model calls.
- A review asked for later, after the server restarted, has no turn to join: it is not traced.
- A collector never receives the spans that were open when neo was killed (the turn itself, for one): what it did receive of that trace has no root. The first span sent after the restart links to it.
- One trace in so many (`sample_percent`) is recorded; what goes on with a recorded one always is.
