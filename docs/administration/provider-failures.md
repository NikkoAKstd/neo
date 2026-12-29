# When a provider fails

A provider that limits, stalls or breaks must not cost you the turn, nor be paid twice for nothing. This page says what neo does with each failure, in what order, and where to see it. Settings: [`fallback`](../config/providers.md#fallback--fallback-models-and-rate-limits), [`providers`](../config/providers.md#providers--model-providers).

## Each failure

| Failure | Nature | Another key | Fallback model | Tried again on the same model |
|---|---|---|---|---|
| `rate_limit`: HTTP 429 | passes | yes | yes | `rate_limit_retries` times: when the provider says, else after 5 s then 15 s |
| `server_error`: HTTP 5xx, or an "overloaded" error sent in the stream | passes | no | yes | `transient_retries` times |
| `network`: unreachable, cut | ambiguous | no | yes, and the whole provider is avoided | `transient_retries` times |
| `timeout`: nothing within `timeout_s`, HTTP 408 | ambiguous | no | yes | once: each try costs the whole delay again |
| Stream cut **before** its first word | ambiguous | no | at the next try | `transient_retries` times |
| Stream cut **after** its first word | ambiguous | no | no: the next call avoids the model | never: what had come is kept, "continue" resumes |
| `auth`: HTTP 401, 403 | permanent | yes | only if `on` includes `auth`: a fallback must not hide an expired key | never |
| `context_exceeded` | permanent | no | only if `on` includes it, to a larger window | never: the context is [compressed](../config.md) |
| Other 4xx, unreadable answer, model refused by the profile | permanent | no | no | never |
| Output limit reached | not a failure | no | no | the model is asked to go on |

**Ambiguous** means that the provider may have worked, and billed, without the answer arriving. neo only counts what a provider reports: a call lost this way shows on its invoice, not in neo.

**No tool is ever run twice by a retry.** A tool starts once the whole answer has been received; what is tried again is a call of which nothing was received.

## In what order

1. **The next key** of the provider (`api_key_envs`), at once.
2. **The fallback models** of the model asked for, at once, `max_switches` at most. Those that cannot answer are skipped: at rest after a failure, a declared window smaller than the request, no image or no tool when the request has some. What neo does not know about a model never excludes it. `order: cheapest` goes from the cheapest to the dearest instead of following the list.
3. **The same request again**, later: 1 s, 2 s, 4 s…, part of which is drawn at random so that conversations that failed together do not come back together. When the provider names a time (`Retry-After` in seconds or as a date, `retry-after-ms`, `x-ratelimit-reset-*`), that time wins. Beyond `rate_limit_max_wait_secs`, the turn stops with the error.

When every model of the list has failed, the turn stops: they are not all asked again.

At most, a call is sent `(1 + max_switches) × (1 + tries)` times, whatever happens.

## At rest

A model that fails, when it opens or in the middle of an answer, is avoided for `cooldown_secs`, or as long as its provider asked, ten minutes at most. Then it is tried like any other; a success clears it. If everything in the list is at rest, everything is tried anyway: neo never refuses a request on its own account. This memory is not kept when the server restarts, and a model without a fallback is never avoided.

## Stopping

*Stop* applies at once, during a wait as during a call: the connection to the provider is closed, nothing further is sent. Sub-agents stop with their conversation. They have the same tries, within their own time limit.

## Seeing what happened

- **In the conversation**: the wait and its cause, then the model that took over.
- **In the traces** (`telemetry.traces`): on the model call, `neo.retries`, `neo.fallback.from`, `neo.fallback.reason`, `neo.fallback.skipped` ("model: why"), `error.type`; one `retry` span per wait.
- **In the server's log**: one line per switch, per model skipped and per exhausted list.
- **In the spending**: a call answered by a fallback is counted under **its** name and at its price.

These carry names of models and words of the table above: never a prompt, an address, a key, or the provider's text.
