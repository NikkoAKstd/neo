# Choosing the model per use

One model per use, or the model chosen for you according to the difficulty of the request. [All the sections](../config.md).

## `routing` — One model per use

`routing.<use>` names an alias of `models` for a use (titles, compression, `delegation` sub-agents, `cron`, `kanban`…).

**`routing.plan`** is the model of a conversation in **plan mode**: a strong model explores in read-only mode and writes the plan, while the conversation and its sub-agents (`routing.delegation`, or the `model:` of a [custom agent](../cli/customize.md#custom-agents)) run on a fast model; approving the plan hands back to the conversation's model. The conversation's reasoning effort and fast mode do not apply to the plan's model. The dollar limits of `budget:` count plan turns at the price of the conversation's model.

### `routing.auto` — Automatic routing by difficulty

A "router" model (TypeSafe's **Jev**, available on OpenRouter) classifies each turn as `simple`, `intermediate` or `complex`; the turn runs on the model you declared for that tier (all its tool rounds included; the tier is chosen once, from the message).

```yaml
models:
  jev:    {provider: openrouter, model: typesafe/jev-1.14}   # the router: it is never used to chat
  fast:   {provider: openrouter, model: …}
  medium: {provider: openrouter, model: …}
  strong: {provider: openrouter, model: …}
routing:
  auto:
    router: jev
    simple: fast
    intermediate: medium
    complex: strong
    fallback_tier: intermediate   # if Jev fails, is late or hesitates
    min_confidence: 0.5           # 0 (default): always follow the winner
    timeout_s: 8
```

**It is not systematic**: `auto` (the name can be set with `alias:`) is a virtual alias you choose like any model. Only what names it is routed; an agent that names another model keeps that model, without a call to the router:

| Where | How |
|----|---------|
| conversation | `/model auto` (CLI), the web interface's model selector, `neo chat --model auto` |
| profile | `default_model: auto` |
| custom agent | `model: auto` in `agents/<name>.md` (routed according to the delegated task) |
| sub-agents | `routing.delegation: auto` |

**What the router receives.** Jev is not a chat model: neo calls it through OpenRouter's Decisions API (`POST <base_url>/decisions`, a `choice` question whose criteria are the three tiers) with the key of the router's provider, and only sends it the message (6,000 characters at most).

`instructions`, `simple_hint`, `intermediate_hint` and `complex_hint` replace the built-in descriptions of the tiers; `effort_instructions`, `effort_low_hint`, `effort_medium_hint` and `effort_high_hint` do the same for the effort question (`effort: router`).

In the web interface, the form shows these descriptions in full, editable, with a button to restore the original ones; a text identical to the built-in one is saved empty.

**What is never routed.** Background work (titles, summaries, cron…): there, `auto` means the model of the `fallback_tier`. Allowing `auto` in a profile's `models.allowed` allows its three tiers. The server's log notes the tier chosen for each turn (never the message).

**Costs.** The day's ledger (`usage_ledger`, Spending widget, `budget:` limits per day and per turn) counts each call under the model of the tier that served it, at its price; the call to Jev itself appears there too, under the router's model, at the billed cost its response reports (`usage.cost`), otherwise at its declared price. For a sub-agent, it counts in its parent's session.

`GET /api/analytics/cost` returns `by_tier` (`simple`, `intermediate`, `complex` and `router`: dollars, tokens and calls of routed turns only, which therefore do not mix with a tier's model used directly); `GET /api/analytics/usage` and `/models` count sessions by the model that served the call (the tiers' models and the router, never `auto`).

Configuration floor (costs); requires a restart.

**Reasoning effort.** `effort` chooses who sets the effort of the routed turn (reasoning is billed as output, so it weighs more on the cost than Jev does):

| `effort` | Effect |
|---|---|
| `off` (default) | the conversation's effort does not change |
| `tier` | one effort per tier: `simple_effort` (default `low`), `intermediate_effort` (`medium`), `complex_effort` (`high`); without any extra call |
| `router` | Jev chooses `low`, `medium` or `high` through a second question of the same Decisions request; on failure or doubt (`min_confidence`), the tier's effort |

`max_effort` (default `high`) caps the routed effort, whatever the mode. Accepted levels: `none` (the provider's default effort), `minimal`, `low`, `medium`, `high`, `xhigh`, `max`; `low`, `medium` and `high` are positions in the model's scale (see below), and a model without reasoning ignores it. The routed effort replaces the conversation's for that turn only, and only when the chosen model is `auto`.

```yaml
routing:
  auto:
    router: jev
    simple: fast
    intermediate: medium
    complex: strong
    effort: router        # off | tier | router
    max_effort: high
```

**Where you see it.** In the web interface (Settings › Configuration › Models and routing), automatic routing is a form in the order in which you fill it in (router, one model per tier, effort, advanced), saved as a block. Each routed turn also shows, very discreetly, the tier and the effort:

- a small gray line under the first answer (not kept on reload);
- a note `… complex · effort high → model` in the CLI;
- a `routed` event in `--json` (`status.update` of type `routed` on the web/RPC side).

When the router could not decide (error, timeout, doubt under `min_confidence`), the fallback tier is marked as such, and the server's log gives the cause (`[fallback: …]`).

**Which models behind Jev?** Survey of 2026-12-16 on OpenRouter (models that handle tools, excluding `:batch`).

- **Prices** in dollars per million tokens (input / output).
- **Cost** of a typical turn of 20,000 input tokens and 1,000 output tokens, without cache.
- **Score** of the Artificial Analysis Intelligence Index (AA), relative to Claude Sonnet 5.5 (55 = 100%).

The scores come from third-party aggregators (the index version is not always stated, the same model is sometimes given two scores) and measure general reasoning, **not the reliability of tool calls in a loop**: validate a candidate on your cases with [`neo eval`](../cli/eval.md#test-cases--neo-eval) before putting it behind a tier. Prices move and vary from one host to another; declare `price_input` / `price_output` in `models`.

| Tier | Model | AA score | % of Sonnet 5.5 | Price | Cost / turn |
|---|---|---|---|---|---|
| simple | `deepseek/deepseek-v4.1-flash-1214` | 41 | 75% | $0.035 / $0.22 | $0.0009 |
| simple | `anthropic/claude-haiku-5.5` | 37 | 67% | $0.10 / $0.50 | $0.0025 |
| simple | `meta/muse-ember` | 36 | 65% | $0.10 / $0.50 | $0.0025 |
| simple | `minimax/minimax-m3.1-flash` | 29 | 53% | $0.075 / $0.30 | $0.0018 |
| simple | `z-ai/glm-5.3-flash` | 28 | 51% | $0.042 / $0.18 | $0.0010 |
| intermediate | `openai/gpt-6.2-sol` | 57 | 104% | $2 / $10 | $0.050 |
| intermediate | `google/gemini-3.7-flash` (score declared by Google) | 56 | 102% | $0.75 / $3.75 | $0.019 |
| intermediate | `anthropic/claude-sonnet-5.5` | 55 | 100% | $2 / $10 | $0.050 |
| intermediate | `minimax/minimax-m4` | 47 | 85% | $0.80 / $3.10 | $0.019 |
| intermediate | `deepseek/deepseek-v4.1-flash-1214` | 41 | 75% | $0.035 / $0.22 | $0.0009 |
| complex | `anthropic/claude-opus-5.5` | 59 | 107% | $4 / $20 | $0.100 |
| complex | `openai/gpt-6-astra` | 57 | 104% | $10 / $50 | $0.250 |
| complex | `openai/gpt-6.2-sol` | 57 | 104% | $2 / $10 | $0.050 |
| complex | `google/gemini-3.7-flash` (score declared by Google) | 56 | 102% | $0.75 / $3.75 | $0.019 |
| complex | `anthropic/claude-sonnet-5.5` | 55 | 100% | $2 / $10 | $0.050 |

To stay with Claude: Haiku 5.5 (simple), Sonnet 5.5 (intermediate), Opus 5.5 (complex), which is about $0.0025, $0.05 and $0.10 per turn. Mind the exact identifier: `deepseek-v4.1-flash-1017` only scores 32 and costs $0.50 in output. The call to Jev itself costs about $0.00002 (483 input tokens, free output).

Contract checked on 2026-12-16 with a real call: `POST https://openrouter.ai/api/v1/decisions` with `model: typesafe/jev-1.14` returns `answers.tier.choice` (`complex`), `probabilities` and `usage.cost` in dollars.

The identifier `typesafe/jev-1.14` is not listed in `GET /models` (only `typesafe/jev-router` is): declare it in `models` anyway (the web interface does it for you, in Settings › Models and routing).

Do not use `typesafe/jev-router`: it is a chat router, `/decisions` answers `400 Model … does not exist` and every turn falls back to the fallback tier. A decision model announces the `decisions` output in OpenRouter's catalog.
