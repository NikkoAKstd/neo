# Full reference: `config.yaml`

`config.yaml` sets up the server and the CLI. It is in the data folder: `~/.neo/config.yaml` on your own machine, `/var/lib/neo/config.yaml` on a Linux server, `/data/config.yaml` in Kubernetes. It is created on the first run.

Most settings can also be changed in the web interface (*Settings*). The pages below explain the sections; [`examples/config.example.yaml`](examples/config.example.yaml) shows **every** key with its default value and its bounds. Tests check that this example stays complete.

Some words come back often:

- **provider**: the service that serves the models (OpenRouter, Anthropic, Ollama…);
- **configuration floor**: a setting the agent can never change by itself, only a human;
- **profile** (or *agent*): a personality with its own settings, memory and rights;
- **turn**: a message from you and everything the agent does to answer it.

> **Golden rule**: **never any secrets** in `config.yaml`. API keys go in `.env` (0600) and are referred to by the name of their variable, through `*_env`.

## Sections

<!-- Former anchors: a link to a section that moved lands here. -->
<a id="auth--authentication-and-access"></a><a id="interface--what-the-web-interface-shows"></a><a id="profiles--profiles"></a><a id="registries--company-package-registries"></a><a id="deployment-database-audit-metrics-db_backup-retention-enterprise--deployment-modes"></a><a id="backup--backup-to-a-private-git-repository"></a><a id="update--updates"></a><a id="telemetry--traces-and-opentelemetry-export"></a><a id="providers--model-providers"></a><a id="external-harnesses"></a><a id="litellm-proxy"></a><a id="recipes-for-clouds-and-gateways"></a><a id="default_provider--the-default-provider"></a><a id="fallback--fallback-models-and-rate-limits"></a><a id="llm--model-and-provider-former-form"></a><a id="which-effort-is-sent"></a><a id="model_ranking--ranking-models-by-capability"></a><a id="modelsaliasmax_output_tokens--the-longest-answer"></a><a id="routing--one-model-per-use"></a><a id="routingauto--automatic-routing-by-difficulty"></a><a id="budget--spending-limits"></a><a id="compressionprune_tool_results--lighter-long-conversations"></a><a id="compressionresume_idle_minutes--cheaper-resumption"></a><a id="tools--isolated-tools"></a><a id="approvals--when-to-ask-for-approval"></a><a id="harnesses-under-a-dedicated-uid-engines"></a><a id="web--web-tools"></a><a id="webbrowser--a-browser-for-the-agent"></a><a id="computer--screen-mouse-and-keyboard"></a><a id="delegation--sub-agents"></a><a id="memory--persistent-memory"></a><a id="semantic--search-by-meaning"></a><a id="skills--skills"></a><a id="plugins--plugins"></a><a id="mcp--model-context-protocol"></a><a id="calling-mcp-tools-from-code-toolsmcp_code_mode"></a><a id="mcp_servers--defining-mcp-servers"></a><a id="a-servers-oauth-client-mcp_serversnameoauth"></a><a id="mcp-tools-per-tool-and-per-agent"></a><a id="http_tools--a-profiles-http-tools-profileconfigyaml"></a><a id="code--code-mode-sessions-on-a-github-or-gitlab-repository"></a><a id="cron--scheduled-tasks"></a><a id="automations--on-an-event-do-without-a-model"></a><a id="api--api-for-other-programs"></a><a id="chat--slack-and-teams"></a>

Each page covers a few sections of the file:

| Page | Sections of `config.yaml` |
|---|---|
| [Server settings](config/server.md) | [`auth`](config/server.md#auth--authentication-and-access) · [`interface`](config/server.md#interface--what-the-web-interface-shows) · [`profiles`](config/server.md#profiles--profiles) · [`registries`](config/server.md#registries--company-package-registries) |
| [Operating the server](config/operations.md) | [`deployment`, `database`, `audit`, `metrics`, `db_backup`, `retention`, `enterprise`](config/operations.md#deployment-database-audit-metrics-db_backup-retention-enterprise--deployment-modes) · [`backup`](config/operations.md#backup--backup-to-a-private-git-repository) · [`update`](config/operations.md#update--updates) · [`telemetry`](config/operations.md#telemetry--traces-and-opentelemetry-export) |
| [Providers](config/providers.md) | [`providers`](config/providers.md#providers--model-providers) · [External harnesses](config/providers.md#external-harnesses) · [LiteLLM proxy](config/providers.md#litellm-proxy) · [Recipes for clouds and gateways](config/providers.md#recipes-for-clouds-and-gateways) · [`default_provider`](config/providers.md#default_provider--the-default-provider) · [`fallback`](config/providers.md#fallback--fallback-models-and-rate-limits) · [`llm`](config/providers.md#llm--model-and-provider-former-form) |
| [Models and reasoning effort](config/models.md) | [Which effort is sent](config/models.md#which-effort-is-sent) · [`model_ranking`](config/models.md#model_ranking--ranking-models-by-capability) · [`models.<alias>.max_output_tokens`](config/models.md#modelsaliasmax_output_tokens--the-longest-answer) |
| [Choosing the model per use](config/routing.md) | [`routing`](config/routing.md#routing--one-model-per-use) · [`routing.auto`](config/routing.md#routingauto--automatic-routing-by-difficulty) |
| [Limiting the spending](config/spending.md) | [`budget`](config/spending.md#budget--spending-limits) · [`compression.prune_tool_results`](config/spending.md#compressionprune_tool_results--lighter-long-conversations) · [`compression.resume_idle_minutes`](config/spending.md#compressionresume_idle_minutes--cheaper-resumption) |
| [Tools and approvals](config/tools.md) | [`tools`](config/tools.md#tools--isolated-tools) · [`approvals`](config/tools.md#approvals--when-to-ask-for-approval) · [Harnesses under a dedicated uid (`engines`)](config/tools.md#harnesses-under-a-dedicated-uid-engines) |
| [Web, browser and screen](config/web-and-screen.md) | [`web`](config/web-and-screen.md#web--web-tools) · [`web.browser`](config/web-and-screen.md#webbrowser--a-browser-for-the-agent) · [`computer`](config/web-and-screen.md#computer--screen-mouse-and-keyboard) |
| [Sub-agents, memory and skills](config/agents.md) | [`delegation`](config/agents.md#delegation--sub-agents) · [`memory`](config/agents.md#memory--persistent-memory) · [`semantic`](config/agents.md#semantic--search-by-meaning) · [`skills`](config/agents.md#skills--skills) · [`plugins`](config/agents.md#plugins--plugins) |
| [MCP servers and HTTP tools](config/mcp.md) | [`mcp`](config/mcp.md#mcp--model-context-protocol) · [Calling MCP tools from code (`tools.mcp_code_mode`)](config/mcp.md#calling-mcp-tools-from-code-toolsmcp_code_mode) · [`mcp_servers`](config/mcp.md#mcp_servers--defining-mcp-servers) · [A server's OAuth client (`mcp_servers.<name>.oauth`)](config/mcp.md#a-servers-oauth-client-mcp_serversnameoauth) · [MCP tools: per tool and per agent](config/mcp.md#mcp-tools-per-tool-and-per-agent) · [`http_tools`](config/mcp.md#http_tools--a-profiles-http-tools-profileconfigyaml) |
| [Code mode](config/code.md) | [`code`: Code mode](config/code.md) |
| [Automation and other programs](config/automation.md) | [`cron`](config/automation.md#cron--scheduled-tasks) · [`automations`](config/automation.md#automations--on-an-event-do-without-a-model) · [`api`](config/automation.md#api--api-for-other-programs) · [`chat`](config/automation.md#chat--slack-and-teams) |

## General structure

```yaml
# Minimal example
auth:
  allowed_logins: ["you@example.com"]
llm:
  base_url: https://openrouter.ai/api/v1
  api_key_env: OPEN_ROUTER_KEY        # the NAME of the variable, not the key
  model: openai/gpt-4o-mini
```

The file is checked at startup. An unknown key or a value out of bounds prevents the server from starting, with a message that names it. `neo config validate` does the same check.

## Environment variables (`.env`)

A **0600** file, never committed. Example:

```bash
# .env
OPEN_ROUTER_KEY=sk-or-v1-...
TAVILY_API_KEY=tvly-...
NOTES_API_KEY=...
MCP_TOKEN=...
```

Any key referred to by `*_env` or `${VAR}` in `config.yaml` **must** exist here.

## Order of the sources

1. neo's **default values**
2. **`config.yaml`** (file)
3. **Environment variables** (for secrets only, through `*_env` / `${VAR}`)
4. **CLI `neo config set`** → writes to `config.yaml` (atomic, `.bak` backup)

## Validation and diagnosis

```bash
# Check that config.yaml loads
neo config validate

# See the file (the keys are not in it: they are in .env)
neo config show

# See the effective value of a setting
neo config get tools.shell.timeout_s

# Change a value (writes to config.yaml)
neo config set tools.shell.timeout_s 120
```

## Example: a server with tools, the web and scheduled tasks

```yaml
auth:
  allowed_logins: ["alice@example.com", "bob@example.com"]

providers:
  openrouter:
    kind: openai-compatible
    base_url: https://openrouter.ai/api/v1
    api_key_env: OPEN_ROUTER_KEY
models:
  fast:
    provider: openrouter
    model: openai/gpt-4o-mini
default_provider: openrouter
default_model: fast

tools:
  enabled: true
  network:
    mode: allowlist
    allow: ["@registries"]

web:
  search:
    provider: tavily
    api_key_env: TAVILY_API_KEY

cron:
  enabled: true
approvals:
  cron_mode: deny          # a scheduled task does not wait for a card

mcp:
  enabled: true
mcp_servers:
  notes:
    command: /usr/bin/python3
    args: ["/opt/mcp/notes.py", "--stdio"]
    env:
      API_KEY: "${NOTES_API_KEY}"
    require_approval: true
```

`tools.network` also needs a setting of the daemon: see [network and packages](administration/network-and-packages.md).

## Obsolete or refused keys

| Key | Reason | Replacement |
|-----|--------|--------------|
| `tools.workspace_quota_mb` | Quota managed by `--quota-bytes` in the daemon's systemd unit | `systemctl edit neo-tools` |
| `web.enabled` | Does not exist | nothing: see [when the web tools are offered](config/web-and-screen.md#web--web-tools) |
| `llm.api_key` | Secret in plain text, forbidden | `llm.api_key_env` + `.env` |
| `mcp_servers.*.env` values in plain text | Secrets forbidden | `${VAR}` resolved from `.env` |

## Related pages

- [Isolated tools](administration/isolated-tools.md), [MCP servers](administration/mcp-servers.md), [host folders](administration/host-folders.md)
- [Enterprise mode](enterprise.md), [high availability](high-availability.md)
- [Skills, MCP and memory](skills.md)
- [Threat models](fr/contributing/security/README.md) (in French)
