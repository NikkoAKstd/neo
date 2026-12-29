# In scripts and editors

Reading the answer from a program, replaying a failure, limiting a turn. [The CLI](../cli.md).

## JSON output and schema

With `-q`, `--output-format json` writes **a single object** to stdout at the end of the turn (notes stay on stderr); `stream-json` first writes a line `{"type":"init","session_id":…}`, then **one line per event** (`message_delta`, `tool_start`, `tool_complete`, `message_complete`, `compacted`, `error`…), then the same final object:

```json
{"type":"result","subtype":"success","is_error":false,"session_id":"…","result":"…",
 "usage":{"prompt_tokens":812,"completion_tokens":96,"cached_tokens":640},"tool_calls":2,"tool_errors":0,"duration_ms":4180}
```

`subtype`: `success`, `error`, `interrupted`, `schema_mismatch`, `budget_exceeded` (with `limit`: `rounds`, `tokens` or `cost`). `cost_usd` is added when the model declares `price_input` and `price_output`. `finish_reason: "length"` is added when the answer is incomplete: the model reached its [output limit](../config/models.md#modelsaliasmax_output_tokens--the-longest-answer).

`--json-schema` (inline JSON, or `@schema.json`) adds the instruction to the message, then extracts the answer, **validates** it and returns it in `structured_output`. Same subset of JSON Schema as `delegate_task` (`type`, `properties`, `required`, `items`, `enum`, bounds; no `$ref` or patterns). An answer that does not match gives `subtype: "schema_mismatch"` and exit code 1.

## Recovering from a failure

When a turn fails on a **temporary** problem (network cut, timeout, rate limit, 5xx error from the provider), `neo -q` exits with code **4** (the JSON output carries `"retryable": true`) instead of 1, and shows the command to replay: `neo --resume <session> --retry`. A refused key, a context that is too large or a forbidden model stay at code 1: replaying them would be useless.

`--retry` takes no message: it reads the end of the session. If the turn failed before any tool, the person's message is replayed as is (the partial answer is removed, nothing is sent twice). If tools have already acted, the history is kept and the model receives "Continue where you stopped." (the tools are not replayed). If the last turn ended normally, there is nothing to replay (error).

## Limits for a turn

`--max-turns N` (at most `tools.max_rounds`), `--max-tokens N` (prompt + answer, all the turn's calls) and `--max-budget-usd X` (from the model's `price_input` / `price_output`, in dollars per million tokens; refused without a price) stop the **tools** of a turn that has spent too much: the current call is refused, the model answers in plain text with what has been done, and the request exits with code **3**.

The limit is checked at the end of each call to the model: the last one can exceed it. Sub-agents' tokens do not count in these limits per turn (they count in the daily budget). Permanent limits (per turn, per day, per profile) are set in the `budget:` section of `config.yaml`: see [config.md](../config/spending.md#budget--spending-limits).

## `stream-json` input

`--input-format stream-json` (with `-q`) reads **one JSON line per message** on stdin and runs one turn per `user` message, in the same session: a script can thus drive a long session without restarting `neo`. Outputs follow `--output-format` (one result object per turn).

```json
{"type":"user","text":"Read README.md and summarize it"}
{"type":"interrupt"}
{"type":"approval_response","id":"…","decision":"once"}
{"type":"clarify_response","id":"…","answers":["blue"]}
```

When the turn needs an approval or an answer, the CLI writes to stdout a line `approval_request` / `clarify_request` carrying an `id`; answer with the matching message (without an answer, the request stays pending; 64 open requests at most). The end of stdin ends the session.

## Editors: `neo acp`

`neo acp` makes neo the agent of an editor (Zed, JetBrains, Neovim…) through the Agent Client Protocol; `neo acp install zed` or `neo acp install jetbrains` writes the editor's setting. Diffs, terminal, resuming conversations, modes, and what this mode does not isolate: [neo in your editor](../editors.md).
