# Limiting the spending

Limits in tokens and dollars, and what makes long conversations cheaper. [All the sections](../config.md).

## `budget` — Spending limits

All optional (absent = no limit); reserved for humans (the agent's `config` tool cannot change them).

| Key | Role |
|---|---|
| `turn_rounds` | tool rounds at most per turn (never more than `tools.max_rounds`) |
| `turn_tokens` | tokens (input + output) at most per turn |
| `turn_usd` | dollars at most per turn |
| `daily_tokens` | tokens at most per UTC day, main agent **and sub-agents**, all profiles |
| `daily_usd` | dollars at most per UTC day |
| `profiles.<name>` | the same keys, which replace the ones above field by field for that profile |

When a limit per turn is reached, the turn ends with an answer in plain text (tools are refused); when a daily limit is reached, the next turn is refused with a message. Scheduled tasks follow the limits of the `default` profile.

**How dollars are counted.** With the model's `price_input` / `price_output` (per million tokens).

- **No declared price**: a model without a declared price takes the **indicative price of the built-in table** when it knows it (exact identifier; `scripts/model-table/gen_prices.py` regenerates it from OpenRouter's public catalog, resale prices); otherwise it counts as $0, and the startup says so if a dollar limit exists.
- **Cost actually billed**: when the provider reports it (OpenRouter: `usage.cost`, cache discount included), neo adds it up (`usage_ledger.cost_nusd`, in nano-dollars) and it takes precedence over the estimate, which is then only used for providers that report no cost; earlier history keeps the estimate.
- **Cache**: input tokens the provider read from its cache count at the model's `price_cache_read`; without it, at the published discount applied to `price_input`; and at full price when no discount is known, so a limit is never passed unseen. Writing to the cache, which some providers bill a little above the input price, is counted at the input price.

The day's count can be read in the `usage_ledger` table.

## `compression.prune_tool_results` — Lighter long conversations

`true` by default. In a long conversation, most of what is sent again to the model at every call is old tool output: files read, command output, web pages. Once the conversation is large, neo replaces the old ones by one line in what the **model** reads; the latest stay whole, and you still see everything. The agent runs the tool again if it needs the content.

- **In big batches, never one by one**: each removal makes the provider read the conversation again at full price once, so neo waits until a batch frees at least 32,000 tokens and 40% of the conversation.
- **Large models only**: it acts when the summary threshold (`compression.threshold` × the model's window) is 200,000 tokens or more, for example a 1M window. Below, the summary is enough.
- Never removed: what you wrote, the answers, edits, skills, sub-agent reports, MCP results.
- With `compression.enabled: false`, nothing is removed.

## `compression.resume_idle_minutes` — Cheaper resumption

0 by default (off), 0..=1440. When a conversation resumes after at least this number of minutes of inactivity (the provider's prompt cache has then expired) and its history exceeds about 8,000 tokens, it is summarized BEFORE the turn through the same path as `session.compress` (model `routing.compression`, latest turns kept), instead of being sent again in full at the full price.

Never for a scheduled task or a hidden turn, nor for a conversation served by an external harness; if the summary fails, the history stays intact. The summary is destructive (the replaced messages are deleted): turn it on knowingly. Set in `config.yaml` or in Settings → Configuration; applied when the server restarts.
