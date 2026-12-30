# MCP servers and HTTP tools

Connecting the agent to other services. [All the sections](../config.md).

## `mcp` — Model Context Protocol

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Turns MCP on (requires `neo-mcp.service` for stdio) |
| `socket` | `String` | `"/run/neo/mcp.sock"` | Socket of the MCP daemon |
| `max_live` | `u8` | `2` | Simultaneous stdio servers at most (1..2) |
| `idle_timeout_s` | `u32` | `300` | Idle stdio servers are stopped after this (60..3600) |
| `acquire_timeout_s` | `u32` | `30` | Time limit to acquire a server (5..60) |
| `init_timeout_s` | `u32` | `30` | Time limit to initialize a server (5..120) |
| `call_timeout_s` | `u32` | `120` | Time limit of a tool call (5..600) |
| `memory_max_mb` | `u32` | `128` | Maximum RAM per stdio server (64..256) |
| `allow_launchers` | `bool` | `false` | Allows `npx`, `uvx`, etc. (hygiene, not a boundary) |
| `require_isolation` | `bool` | `false` | `true` = a stdio server starts only if the kernel keeps it [fully apart from the others](../administration/mcp-servers.md#8-isolation-between-servers) (Linux 6.12) |
| `npm_packages` | `[string]` | `[]` | npm packages allowed through `npx -y <package>@x.y.z` (strict `x.y.z` version, nothing else) without `allow_launchers`; filled from Settings › MCP (`POST /api/mcp/npm-install`). The MCP daemon does not see this list: it accepts this exact form, the list is enforced by the server |
| `max_schema_bytes_per_session` | `u32` | `24576` | How much the MCP tool schemas sent at each turn can weigh per session (4096..65536). Servers are served in alphabetical order; **a server that no longer fits is loaded on demand**: its tools are not sent, the agent finds them with `tool_search` and calls them with `tool_call` (same approvals). Raising it avoids this detour but costs tokens at each turn. Only affects new conversations |

### Calling MCP tools from code (`tools.mcp_code_mode`)

Default `false`. When on, an `execute_code` script (Python) calls its session's MCP tools with `neo_tools.mcp_call("mcp__server__tool", **args)` (names and parameters through `tool_search`): it chains several calls, filters the results in code and only prints what is useful, instead of one model round per call.

Each call follows the policy of a call from the model: the session's frozen tools, an approval card marked `via execute_code` (so the servers' `require_approval`, forced for plugins, is still respected), the output limit; 50 calls per script. A sub-agent never has access to it. Restart required.

## `mcp_servers` — Defining MCP servers

Where the servers are defined. Write them in `config.yaml` or, as an **administrator**, from Settings → MCP (`POST /api/mcp/servers`, `PUT|DELETE /api/mcp/servers/{name}`). The web interface writes the same entry, validated as at startup (https only for a URL, headers and `env` as `${SECRET}`, absolute path for a command, `npx`/`uvx` launchers refused without `mcp.allow_launchers`). A **command** starts a program on the host: it requires an explicit confirmation (`confirm_command`). Everything is recorded in the audit log (`mcp.server.add|update|delete`) and takes effect for new conversations.

```yaml
mcp_servers:
  my-stdio-server:
    command: "/usr/bin/python3"
    args: ["/opt/mcp/my-server.py", "--stdio"]
    env:
      API_KEY: "${MY_API_KEY}"      # ${NAME} read from .env
    require_approval: true          # a card per call (false = no card)

  my-http-server:
    url: "https://mcp.example.com/mcp"   # HTTPS required
    headers:
      Authorization: "Bearer ${MCP_TOKEN}"
    tools:
      include: []     # [] = all, otherwise the list of allowed tools
      exclude: []     # tools to exclude
      ask: []         # tools that ask at each call
      allow: []       # tools called without a card
```

| Key | Type | Required | Description |
|-----|------|--------|-------------|
| `command` | `String` | stdio | Binary to start |
| `args` | `Vec<String>` | stdio | Arguments |
| `env` | `Map<String,String>` | no | Environment variables (with `${VAR}` resolved from `.env`) |
| `require_approval` | `bool` | no | `true` = a card per call |
| `url` | `String` | HTTP | URL of the MCP endpoint (HTTPS) |
| `headers` | `Map<String,String>` | no | HTTP headers (with `${VAR}`) |
| `tools.include` | `Vec<String>` | no | Tools to expose ([] = all) |
| `tools.exclude` | `Vec<String>` | no | Tools to hide |
| `tools.ask` | `Vec<String>` | no | Tools that show a card at each call, whatever `require_approval` says; « always » is not offered |
| `tools.allow` | `Vec<String>` | no | Tools called without a card (`exclude`, then `ask`, win; ignored for a plugin) |
| `network` | `bool` | no | stdio only: `false` = started without any network, or not at all (default `true`) |
| `files.read` | `Vec<String>` | no | stdio only: the only [folders](../administration/mcp-servers.md#folders-of-a-server) it reads besides its own and those of the system (absent = what the service account can read) |
| `files.write` | `Vec<String>` | no | stdio only: folders it also writes to, where the service may write (never for a plugin) |

Which rule wins, and what happens when a right is taken back: [rights of MCP servers and tools](../administration/mcp-permissions.md).

> **Prefer HTTP to stdio**: no local memory, no process of ours, natural isolation. See the [threat model of skills, MCP and memory](../fr/contributing/security/threat-model-skills-mcp-memory.md) (in French).

### A server's OAuth client (`mcp_servers.<name>.oauth`)

For a server with `auth: oauth`, neo by default registers a client with the provider by itself (dynamic registration). Providers that do not offer it (**Gmail / Google Workspace**: `https://gmailmcp.googleapis.com/mcp/v1`) require a client created by hand ("Web application" type, redirect address `<public address>/api/mcp/oauth/callback`). Declare it here; the secret is **never** in the configuration: only the name of the variable (`.env` or vault).

```yaml
mcp:
  oauth:
    redirect_base: "https://neo.example.com"
    allowed_hosts: [accounts.google.com, oauth2.googleapis.com, www.googleapis.com]
mcp_servers:
  gmail:
    url: "https://gmailmcp.googleapis.com/mcp/v1"
    auth: oauth
    oauth:
      client_id: "123-abc.apps.googleusercontent.com"
      client_secret_env: GMAIL_CLIENT_SECRET     # GMAIL_CLIENT_SECRET=… in .env
      scope: "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose"
      offline: true                              # access_type=offline + prompt=consent
```

| Key | Default | Description |
|-----|--------|-------------|
| `grant` | `authorization_code` | `authorization_code` (browser, PKCE, "Authorize" button) or `client_credentials` (no browser: "Authorize" gets the token at once, it is requested again when it expires; for machine-to-machine access, not for a mailbox) |
| `client_id` | required | Client identifier |
| `client_secret_env` | `null` | Name of the secret's variable; required for `client_credentials` |
| `scope` | `null` | Requested permissions, separated by spaces |
| `offline` | `false` | Durable refresh token (Google); `authorization_code` only |
| `token_url` | `null` | Token endpoint in https; otherwise discovered (its host must be in `mcp.oauth.allowed_hosts`) |
| `send_resource` | `true` | Sends `resource` (RFC 8707); turn it off if the provider refuses it |

When you click **Authorize**, the hosts that the server's connection asks for are added by themselves to `mcp.oauth.allowed_hosts` (eight at most, recorded in the audit log): adding a server is an administrator's gesture, who trusts it to say where to sign in (and where to send the client's secret). Private addresses are still refused.

In the web interface: Settings → MCP, the OAuth client under the server (`GET|PUT /api/mcp/servers/{name}/oauth`, a secret is never returned, recorded as `mcp.server.oauth_client`). The masked field stores the value in the encrypted vault (`PUT /api/env`), as `MCP_<SERVER>_CLIENT_SECRET` if no name is given; the secret is taken into account without a restart.

The vault requires a key (`vault.key_file`: a file in 0600 outside the data folder, containing 32 bytes in base64; or the variable `NEO_VAULT_KEY`); a variable of the same name in `.env` still takes precedence. A declared client does not reuse another client's tokens, and its secret is not copied with the tokens.

## MCP tools: per tool and per agent

Three levels, from the widest to the narrowest; a tool is only offered to an agent if all three let it through.

1. **Per tool, for everyone**: `mcp_servers.<server>.tools.exclude: [tool, …]` (or `include`). Web interface: Settings › MCP, the switches under each server (the list comes from the latest test).
2. **Per agent, decided by the administrator**: `mcp.agent_tools.<agent>: ["server/tool", "server/*"]`. An agent missing from the table has all the remaining tools. Web interface: Settings › MCP, limits and security of the MCP servers (JSON setting `mcp.agent_tools`); each agent's card (Settings › Agents) summarizes the result.
3. **Per agent, chosen by the agent**: `tools.mcp_tools: ["server/tool", …]` in the profile's `config.yaml`. It can only narrow level 2 (a tool the administrator has not given it stays absent); `[]`: no MCP tool. Web interface: agent builder › MCP servers.

The lists are read when a conversation is created: an open conversation gets no new tool. They are judged again at each call: a tool taken away is refused there too. An unreadable list offers nothing (never "everything").

## `http_tools` — A profile's HTTP tools (`<profile>/config.yaml`)

A key reserved for a **profile**'s `config.yaml` (agent editor, "Custom tools" node). Each entry becomes a named call that the `http_call` tool runs; only the agent that declares some receives `http_call`.

```yaml
http_tools:
  weather:
    description: Current weather in a city
    method: GET            # GET | POST | DELETE
    url: https://api.example.com/v1/weather?city={{city}}
    headers: { Authorization: "Bearer ${WEATHER_KEY}" }   # secrets: ${NAME}, value in .env
    params: [{ name: city, description: Name of the city, required: true }]
    timeout_s: 20
```

Limits: 16 tools, 8 parameters, 8 headers; https only, literal host, `{{param}}` never in the host, no redirect, private addresses refused.
