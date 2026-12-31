# API for other programs

Many programs know how to talk to an "OpenAI-compatible" service: chat apps, editors, automation tools, scripts. neo offers your agents in this format: the program gets the agent with its instructions, its tools and its documents, not a bare model.

## Opening it

1. The API is off by default. In `config.yaml`, then restart:

   ```yaml
   api:
     enabled: true
   ```

2. In **Settings → Integrations → API keys**, choose **New key**: a name, the agents it opens, how long it lasts.
3. Copy the key. It is shown only once; if you lose it, remove it and make another.

![Settings: the API keys](assets/screenshots/web/api-keys-en.png)

Give the program three things:

| Setting of the program | Value |
|---|---|
| Address (base URL) | `https://neo.example.com/v1` |
| Key | `sk-neo-…` |
| Model | `neo/<agent>`, for example `neo/default` |

A key acts **for the person who made it**: same rights, same budgets. It opens `/v1` only, never the rest of neo. It is refused as soon as it is removed or expires, or when the account is disabled, and the calls at work stop.

## Examples

```bash
curl https://neo.example.com/v1/chat/completions \
  -H "Authorization: Bearer $NEO_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "neo/default", "messages": [{"role": "user", "content": "What changed in the project this week?"}]}'
```

```python
from openai import OpenAI

client = OpenAI(base_url="https://neo.example.com/v1", api_key=NEO_KEY)
stream = client.chat.completions.create(
    model="neo/default",
    messages=[{"role": "user", "content": "What changed in the project this week?"}],
    stream=True,
)
for chunk in stream:
    if chunk.choices:
        print(chunk.choices[0].delta.content or "", end="")
```

```js
import OpenAI from "openai";

const client = new OpenAI({ baseURL: "https://neo.example.com/v1", apiKey: process.env.NEO_KEY });
const answer = await client.chat.completions.create({
  model: "neo/default",
  messages: [{ role: "user", content: "What changed in the project this week?" }],
});
console.log(answer.choices[0].message.content);
```

These two official clients are run against neo on every change, as are the AI SDK of Vercel and `llm`.

## Programs tried

Tried by hand, with these settings:

**[aider](https://aider.chat)** 0.86 (pair programming in the terminal), in question mode:

```bash
export OPENAI_API_BASE=https://neo.example.com/v1
export OPENAI_API_KEY=$NEO_KEY
aider --model openai/neo/default --chat-mode ask
```

**[llm](https://llm.datasette.io)** 0.38 (command line), with a conversation continued by `llm -c`. In its `extra-openai-models.yaml` file:

```yaml
- model_id: neo
  model_name: neo/default
  api_base: "https://neo.example.com/v1"
  api_key_name: neo
```

```bash
llm keys set neo
llm -m neo "What changed in the project this week?"
```

A program that sends **its own** tools (`tools`) is refused with an error that says so: the agent has its own.

## What a call does

A call is a turn of the agent. It appears in your conversations, marked **API**, with its tools and its trace.

**Approvals.** A program cannot approve, whatever its messages say. An action that needs a card is refused, and the end of the answer names it (`[neo] Not done…`). With **Wait for my approval in neo**, the call waits while the card is shown in neo, five minutes at most (`api.approval_timeout_s`); the program must accept to wait that long. `approvals.cron_mode: approve` does not apply to these calls, and no key turns the cards off. Installing a package is always refused.

**Conversations.** The format sends the whole conversation at each call, without naming it: each call is therefore a new conversation in neo. To group them, send the header `X-Neo-Conversation` with a name of your choice (200 characters at most): neo then goes on in the same conversation, with **its own** history, and only takes the last message of the call. The answer carries the same header, with the identifier of the conversation in neo.

**History.** What the program presents as said by the agent, or as the result of a tool, is only text to neo: it approves nothing, and the agent is told where it comes from. `system` messages add to the instructions of the agent; they do not replace them.

**Memory.** The agent reads its memory, but does not write to it during these calls, unless the key allows it.

**Tools.** The agent uses its own, except those that need a person in front of neo, that go on after the answer, or that change neo: settings, agents and skills, scheduled tasks, plugins, messages to other conversations, sub-agents, workflows.

**Hanging up.** When the program closes the connection, the turn stops.

## What is accepted

| Address | Content |
|---|---|
| `GET /v1/models` | the agents the key opens |
| `POST /v1/chat/completions` | text and images (`image_url`: `data:` or `https`), with or without `stream`, usage included |

| Parameter | |
|---|---|
| `model`, `messages`, `stream`, `stream_options.include_usage` | followed |
| `tools`, `tool_choice`, `functions`, `response_format` other than `text`, `n` above 1, `stop`, `logprobs`, `logit_bias`, `audio`, `modalities` other than text, `prediction`, `web_search_options` | refused with an error (400): the answer would not be what the program expects |
| the others (`temperature`, `top_p`, `max_tokens`, `max_completion_tokens`, `seed`, `user`, penalties, `reasoning_effort`…) | ignored: the settings of the agent apply |

At most 32 MB per call, 2,000 messages and 8 images in the last one. The images of earlier messages are not kept.

| Error | Meaning | Worth trying again? |
|---|---|---|
| `400` | parameter refused or malformed message: `param` says which | no |
| `401` | key unknown, expired or removed | no |
| `403` | agent not opened by the key, or account closed or read-only | no |
| `404` | unknown agent, or API off | no |
| `409` | a turn is already running in this conversation | yes, after `Retry-After` |
| `429` `rate_limit_exceeded` | too many calls with this key | yes, after `Retry-After` |
| `429` `insufficient_quota` | daily budget used up | tomorrow |
| `500` | the turn failed: it may already have acted | not by itself |
| `503` | server overloaded | yes, after `Retry-After` |

The official clients follow these rules by themselves (`x-should-retry`). Others do not: the **AI SDK** of Vercel sends a failed turn again, up to twice. Give it `maxRetries: 0`, or the agent may act several times. In a stream, an error that comes after the beginning of the answer is sent as an `error` event.

## Making the address reachable

The program must reach `/v1/`. In your tailnet, nothing to do. Behind an SSO, let this single path through, as for [webhooks](webhooks.md#making-the-address-reachable):

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/v1/
```

A proxy in front of neo must let answers through as they are written (no buffering) and accept long requests: a turn can last several minutes.

## Settings

Section [`api`](config/automation.md#api--api-for-other-programs) of `config.yaml`. The agent cannot change it.

What protects these addresses: [threat model](fr/contributing/security/threat-model-api.md) (in French).
