# Providers

Where the models come from, and what happens when one no longer answers. [All the sections](../config.md).

## `providers` — Model providers

`llm:` declares the implicit provider `default`; `providers:` adds more (16 at most), each with `kind` (`openai-compatible`, `openai-responses`, `anthropic-messages`, `anthropic-vertex`: Claude on Vertex AI), `base_url` and **one** authentication: `api_key_env` (the name of the key's variable) **or** `oauth`. Without either, the provider has no authentication (Ollama).

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `oauth.token_url` | `String` | **required** | The identity provider's token endpoint, in `https://` (`http://` only to loopback) |
| `oauth.client_id` | `String` | **required** | Client identifier |
| `oauth.client_secret_env` | `String` | **required** | Name of the variable of the client's secret (`.env`, environment or vault); never the secret |
| `oauth.scope` | `String?` | `null` | Requested `scope` (Entra ID: `api://<id>/.default`) |
| `oauth.audience` | `String?` | `null` | Requested `audience` (Auth0; some Keycloak) |
| `oauth.grant` | `String` | `client_credentials` | Flow: `client_credentials`; `jwt_bearer` (Google service account: `client_secret_env` names the variable of the key JSON, token signed with RS256); `google_metadata` (GCE/GKE metadata server, without a secret); `client_assertion` (client_credentials with a token from a file, e.g. a projected K8s token); `token_exchange` (RFC 8693, a token from a file is exchanged) |
| `oauth.assertion_file` | `String?` | `null` | Absolute path of the token (`client_assertion`, `token_exchange`) |
| `oauth.subject_token_type` | `String?` | `null` | `subject_token_type` of the exchange (default: JWT) |
| `headers` | `Map` | `{}` | Fixed headers sent with each request (gateways); `${VAR}` is replaced with a secret; if a variable is missing, nothing is sent |
| `query` | `Map` | `{}` | Fixed query parameters (Azure's `api-version`); same `${VAR}` |
| `timeout_s` | `u32?` | `60` | Longest wait, in seconds (5..900): for the start of the answer, then for each silence in the middle of it. The length of an answer is not limited. Raise it for a slow local model |
| `oauth.auth_method` | `String` | `client_secret_basic` | `client_secret_basic` (HTTP Basic) or `client_secret_post` (in the body) |
| `api_key_envs` | `[String]` | `[]` | Additional keys (accounts) of the same provider, by variable NAME (7 at most; with `api_key_env`, without `oauth`). When the current key reaches its usage limit (`429`, `402`) or is refused (`401`, `403`), the request is sent again with the next one; the refused key rests for 15 min (usage) or 60 min (credentials); if all are resting, the one that comes back first is tried. On the configuration floor like `api_key_env` |
| `keys` | `String` | `shared` | Enterprise mode: who pays for a person's requests. `shared`: the key above. `personal`: each person's own key, required; without one nothing is sent. `optional`: their own if they saved one, else the key above. See [Each person's own key](#each-persons-own-key) |
| `command` | `String` | **required** (harness) | External harness only: executable of the CLI (`claude`, `codex`, `kimi`), without spaces |
| `args` | `[String]` | `[]` | External harness: arguments added to the command (32 at most) |
| `env` | `Map` | `{}` | External harness: environment variables given to the CLI (16 at most); `${VAR}` is replaced with a secret |

### Each person's own key

With `keys: personal` or `optional`, everyone saves their key in **Settings › Integrations › My model keys** (or `PUT /api/model-keys/{provider}` `{"key": …}`). It is kept in the vault, never shown again, and removed when the person is erased.

- It pays for that person's turns and scheduled tasks. The calls neo makes by itself (titles, summaries, routing, memory) use the shared key (`api_key_env`), which is therefore still needed.
- A required key that is missing or refused is said; no other key takes its place, and a fallback model follows the same rule.
- Work nobody owns, and a conversation several people write in, use the shared key.
- What their key pays is not counted in the person's budgets nor their group's. It still counts in the budgets of the server and of the agent, and a person whose budget is used up is refused even if their own key would pay.
- Not yet: comparing models does not take a personal key (a model that requires one cannot be compared), and neo does not create keys in LiteLLM.

### External harnesses

`kind: engine-claude-code`, `engine-codex`, `engine-kimi`, `engine-copilot`, `engine-opencode`. A model served by such a provider does not call an API: each turn starts the CLI (`claude -p`, `codex exec --json`, `kimi --print`, `copilot -s -p`, `opencode run --format json`), relays its answer, its tool calls and its tokens into the conversation, and resumes its conversation from one turn to the next (`<data_dir>/engine-threads/`).

Neither `base_url` nor authentication: the CLI signs in by itself (its connection in `~/…` or a variable passed through `env`). The working directory is the session's if it exists, otherwise `<data_dir>/engine-workspace`. The CLI's environment is emptied (only `PATH`, `HOME`, `LANG`, `TERM`… and `env` go through).

> **Capability matrix.** Each declared model states what neo can do with it (`model_details[].matrix` of `/model-options`, shown as badges in Settings › Models; crossed out with the reason in a tooltip when it cannot). A harness model only converses (and reasons, for Claude Code): no neo tools, approvals, sub-agents, fallbacks, routing or images, and no scheduled task, Kanban or auxiliary role. These uses are refused with the reason.

> **Security.** The harness keeps **its own tool loop and its own permissions**: neo's approvals, hooks and tools do not apply to it (set it up with `args`, e.g. `--permission-mode acceptEdits` for Claude Code). These keys are on the configuration floor: only an administrator (web interface, `config.yaml`) can declare or change a harness, never the agent.
>
> Only an **administrator** can use it, too: the turn of a session whose owner is an operator or a reader is refused (the program is not started), because the harness runs under the server's user and reads everything the server reads (database, `.env`, vault). To open harnesses to **operators**, they must run under a dedicated uid: section [Harnesses under a dedicated uid](tools.md#harnesses-under-a-dedicated-uid-engines) below.
>
> A harness model has no fallback, is not one, and is not routed (`routing.*`). Codex, Kimi, Copilot and OpenCode are in **beta** (output formats not verified against every version of the CLIs). Copilot only returns text (no tool calls in the conversation): give it its permissions through `args` (`--allow-tool=…`, `--allow-all-tools`), otherwise `-p` cannot act. For OpenCode, the schema of the `--format json` events is not officially documented: unrecognized lines are ignored, raw text is kept.

```yaml
providers:
  claude-code:
    kind: engine-claude-code
    command: claude
    args: [--permission-mode, acceptEdits]
models:
  claude:
    provider: claude-code
    model: sonnet
```

In the web interface (Settings › Models › **Add a model**), a provider of this kind, like Claude on Vertex, has no list to read: the form asks for the model's identifier (for Claude Code, `sonnet`, `opus` or `haiku` as suggestions) and writes it in `models`, like the example above.

### LiteLLM proxy

The proxy speaks the OpenAI API: `kind: openai-compatible`, `base_url` = `https://<host>/v1`, and your models (LiteLLM's `model_name`) as model identifiers; `GET /v1/models` feeds the web interface's catalog.

- **Virtual key** (the usual case): `api_key_env: LITELLM_API_KEY`, the variable containing the `sk-…` key issued by LiteLLM (`/key/generate`), with its own budgets and limits on LiteLLM's side.
- **A token from your identity provider** (LiteLLM behind an SSO, LiteLLM's JWT authentication or a gateway): the `oauth` block, which makes the server follow the "client credentials" flow (RFC 6749 §4.4).

  It requests a token with `client_id` and `client_secret`, sends it as `Authorization: Bearer`, keeps it until shortly before it expires (one request at a time to the identity provider, whatever the number of simultaneous calls), then requests it again; on a `401` from the proxy, it forgets it and replays the request **once** with a fresh token.

  A client refused by the identity provider gives an authentication error (the `auth` trigger of the fallbacks) without ever quoting the identity provider's response. The block is on the **configuration floor**: the agent cannot redirect `token_url`, which would make it send the secret elsewhere.

```yaml
providers:
  litellm:
    kind: openai-compatible
    base_url: https://litellm.example.com/v1
    oauth:
      token_url: https://login.example.com/realms/corp/protocol/openid-connect/token   # Keycloak
      client_id: neo
      client_secret_env: LITELLM_CLIENT_SECRET
      scope: litellm
models:
  gpt:
    provider: litellm
    model: gpt-4o        # model_name declared in LiteLLM
```

Recipes per identity provider:

- **Okta**: an "API Services" application, token from `…/oauth2/<server>/v1/token`, a custom `scope` of the authorization server.
- **Entra ID**: an application registration + client secret, `token_url` `https://login.microsoftonline.com/<tenant>/oauth2/v2.0/token`, `scope: api://<id of the LiteLLM application>/.default`.
- **Keycloak**: a client with "Client authentication" and "Service accounts roles" enabled, `token_url` `…/realms/<realm>/protocol/openid-connect/token`.

`oauth`, `headers` and `query` serve the conversation models (every `kind`), the catalog and the image and voice tools. All three are on the configuration floor: the agent cannot change them.

### Recipes for clouds and gateways

There is no `kind` per vendor, only a generic mechanism.

- **Vertex AI, Gemini**: `kind: openai-compatible`, `base_url: https://<region>-aiplatform.googleapis.com/v1/projects/<project>/locations/<region>/endpoints/openapi`, model `google/gemini-…`, `oauth: {grant: google_metadata}` (GKE/GCE) or `{grant: jwt_bearer, client_secret_env: SA_JSON}`.
- **Claude on Vertex**: `kind: anthropic-vertex`, `base_url: …/projects/<project>/locations/<region>/publishers/anthropic/models`, model `claude-…@date`; the call is `<base_url>/<model>:streamRawPredict`. No catalog: declare the models by hand.
- **Azure AI Foundry / Azure OpenAI**: `headers: {api-key: "${AZURE_KEY}"}` and `query: {api-version: "2024-10-21"}`; or Entra ID `oauth`, `scope: https://cognitiveservices.azure.com/.default`.
- **Gateways**: Cloudflare AI Gateway (`cf-aig-authorization: "Bearer ${CF_AIG}"`), Portkey (`x-portkey-api-key`), Kong, agentgateway, Azure APIM (`Ocp-Apim-Subscription-Key`), LiteLLM: the gateway's `base_url` + the headers it expects.

## `default_provider` — The default provider

`default_provider: <name>` designates, among `providers`, the one for models that do not name any (never `default`). With it, the address and the key variable come from that provider and the model from `default_model`; the `llm:` section is no longer read or written. It is chosen in Settings › Models › Providers (restart required, out of the agent's reach: floor of the `config` tool).

**Former form.** A file that still has `llm:` (and the provider/model `default`) is converted **when the server starts**:

- a provider named after its address (`https://openrouter.ai/api/v1` gives `openrouter`; a provider already declared with the same address and key variable is reused);
- a model alias named after its identifier (that of a model already declared if it matches);
- `default_provider` and `default_model` set, `llm:` removed, and the models that pointed to the provider `default` redirected.

The old file is kept as `config.yaml.bak`. The former names `default` (provider and model) are still resolved: sessions, profiles and routings that mention them keep working. If the conversion fails (invalid file, limits of 16 providers or 64 models), the server writes it in its log and the former form keeps working.

## `fallback` — Fallback models and rate limits

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `on` | `[String]` | `[rate_limit, server_error, timeout, network]` | Failures that switch to a model's `fallbacks` (also `auth`, `context_exceeded`). `[]`: never |
| `cooldown_secs` | `u64` | `30` | A model that just failed is avoided for this long (0..600) |
| `max_switches` | `usize` | `4` | Switches at most per call (0..4) |
| `rate_limit_retries` | `u32` | `2` | When the provider answers "too many requests" (429) and no fallback took over, how many times the turn waits and tries again (0..10) |
| `rate_limit_max_wait_secs` | `u32` | `30` | Longest wait accepted before such a try (1..600): a longer `Retry-After` ends the turn with the error |
| `transient_retries` | `u32` | `2` | Provider error (5xx), network, or answer cut before its first word, and no fallback took over: how many times to try again, waiting longer each time (0..5). After a timeout: once at most |
| `order` | `String` | `listed` | `listed`: the fallbacks in the order of the list; `cheapest`: from the cheapest to the dearest (`price_input` + `price_output`, unknown prices last) |

A fallback that is known to be unable to take the request (window, images, tools) is skipped. What each failure triggers, step by step: [When a provider fails](../administration/provider-failures.md).

Config floor. Applied when the server restarts.

## `llm` — Model and provider (former form)

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `base_url` | `String` | `https://openrouter.ai/api/v1` | Address of the API (e.g. `http://localhost:11434/v1` for Ollama) |
| `model` | `String` | `openai/gpt-4o-mini` | Default model |
| `api_key_env` | `String` | `OPEN_ROUTER_KEY` | Name of the variable in `.env` that contains the key |

The rest (several models, fallbacks, reasoning effort, prices) is declared in `providers`, `models`, `fallback` and `routing`.
