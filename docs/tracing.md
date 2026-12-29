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

Clients of the WebSocket API use `trace.list {session_id}` and `trace.get {session_id, trace_id}`.

## Identifiers

| Identifier | Meaning |
|---|---|
| trace id | one per turn; the same as the `run_id` of [the run](runs.md) |
| span id, parent id | the tree: a sub-agent hangs under the `delegate_task` or `fan_out` call that started it, an approval under its tool |
| `gen_ai.tool.call.id` | the call, as in the conversation and the run |
| `neo.session` | the conversation |

| Span | Carries |
|---|---|
| `neo.turn` | model, tokens, number of tool calls, outcome |
| `chat <model>` | tokens (and those read from cache), cost, retries, fallback model |
| `tool <name>` | read-only or not; `via` for a call made by a script |
| `approval <name>` | the decision; its duration is the wait for you |
| `wait before a retry` | the attempt |
| `subagent <n>` | model, tokens, cost, outcome, whether it was run again on the parent's model |
| `output schema` | whether a structured answer fitted its schema |
| `compaction` | a summary of the context |
| `route model` | the choice of the model by `routing.auto`, and its duration |
| `memory review`, `skill review` | what neo does with a conversation after a turn, with its calls under it |

The calls made beside a turn (the title, a tool that asks a model) show in the same trace, and a review that runs after the turn joins the trace of the last one. A turn run by `neo` in a terminal is traced like one of the server, when the settings ask for traces.

Status: `ok`, `error`, or `cancelled` (stopped, neither a success nor a failure; exported to OTLP as `UNSET`). Cost is in billionths of a dollar (`neo.cost_nusd`), when the model has a price.

## Privacy

A span holds names, counts, durations and outcomes. **Never a message, an argument, a result, an error text or a secret**; there is no option to add them. Tool and model names are recorded as they are.

- The traces stay in your database. They leave the machine only if you set [`telemetry.otlp_endpoint`](config/operations.md#telemetry--traces-and-opentelemetry-export), and then go to that collector only.
- They are deleted with their conversation, and after `telemetry.retention_days` (7 by default).
- `telemetry.traces: false` stops the local record; `telemetry.sample_percent: 0` stops tracing.
- On a shared server, a person reads the traces of their own conversations, like the conversations themselves.

## Not an audit log

Tracing is for understanding and measuring. It is sampled, bounded (`max_spans_per_trace`), written in the background and may lose spans under load (the log says so). What must be provable is in the [audit log](enterprise.md).

## Limits

- A model served by an external harness (`engine-*`) gives the `neo.turn` span and one span per tool the harness reports, not its model calls.
- A review asked for later, after the server restarted, has no turn to join: it is not traced.
- A sub-agent resumed after a restart is not linked to the earlier trace.
