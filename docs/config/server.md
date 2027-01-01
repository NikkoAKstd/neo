# Server settings

Who may sign in, what the interface shows, the company registries and the profiles: the `config.yaml` sections about the server itself. [All the sections](../config.md).

## `auth` — Authentication and access

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `allowed_logins` | `Vec<String>` | `[]` | **Required**. Authorized logins (e.g. `["user@tailnet"]`; with an SSO, e-mail addresses). An entry `*@example.com` admits any login of that domain (each keeps its own identity). Empty list = everything refused. |
| `identity_header` | `String?` | `null` | Where the identity comes from: see [below](#where-the-identity-comes-from-identity_header) |
| `readers` | `[String]` | `[]` | Logins (same syntax as `allowed_logins`, `*@domain` included) **in read-only mode**: they see sessions, boards, memory and settings, start no turn and change nothing. The strictest role wins. Configuration floor |
| `contact` | `String?` | `null` | Who to ask for access (a person, an address, a link), in plain text: shown to someone who signs in but is not admitted |
| `operators` | `[String]` | `[]` | Logins that talk and start tasks, without touching the configuration, the secrets (`/api/env`), the providers, the MCP servers, the plugins or the profiles, or restarting the server. Any other admitted login is an **administrator** |

### Where the identity comes from: `identity_header`

- **`null`**: `Tailscale-User-Login`, set by `tailscale serve`.
- **The name of a header**, `x-forwarded-email` for example: the one set by an **SSO authentication proxy** placed next to the server (oauth2-proxy: Okta, Entra ID, Keycloak, any OIDC). It is the [Kubernetes + SSO](../installation/kubernetes-sso.md) mode.

In both cases the header is only trusted on a **loopback** connection: the proxy must run on the same machine (same pod network) and be the only way in; the server still only listens on loopback.

The name is in lowercase (`a-z`, `0-9`, `-`), and cannot be `authorization`, `cookie`, `host`… Configuration floor: the agent cannot change it.

## `interface` — What the web interface shows

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `reasoning` | `hidden` \| `collapsed` \| `shown` | `hidden` | The reasoning some models publish before answering. `hidden`: only "Thinking… 12 s" while waiting. `collapsed`: a line to open above the answer. `shown`: open while the model thinks, folded afterwards. Applied the next time the page loads, without a restart. Each person can choose otherwise in **Settings → Appearance** (remembered in their browser). In the terminal, it is the option `--show-reasoning`. |
| `ratings` | `bool` | `true` | Whether people can [rate the answers](../web/chat.md). `false`: the buttons are hidden and no rating is taken; those already given stay counted. Applied at the next page load. |
| `share_days` | `u32` | `30` | The longest duration, in days (365 at most), of a [reading link to a conversation](../web/sharing.md#sharing-a-conversation). It also bounds the links of [interviews](../web/sharing.md#interviews-asking-someone-without-an-account). `0`: no links, and those already sent no longer open. Applied immediately. |

## `profiles` — Profiles

A profile is not described in this file. It has its own folder, `profiles/<name>/`, with its personality (`SOUL.md`) and its settings (`config.yaml`). The simplest is to create it in the interface, on the **Agents** page.

An empty conversation suggests what to ask. Whoever makes an agent can write up to four requests of their own, which take the place of the general ones, in `profiles/<name>/profile.yaml`:

```yaml
examples:
  - Draft the job offer for a warehouse operator
  - What does the collective agreement say about leave?
```

In `profiles/<name>/config.yaml`, a key that is present **replaces** the main file's; an absent key inherits it. Example:

```yaml
approvals:
  mode: manual
  deny: ["git push *"]
tools:
  network: { mode: deny }      # no network access for this profile's commands
models:
  allowed: [fast]              # aliases declared in the main file's `models`
```

Only `.env` is common to all profiles.

In the main file, this section only has one key: `profiles.agent_create` allows the agent to create a profile.

## `registries` — Company package registries

For environments without direct access to the Internet: packages come from an internal registry (JFrog Artifactory, Sonatype Nexus, Azure Artifacts, Gitea…). The registries are given **to the programs that install packages** as environment variables: the MCP servers started by `npx`/`uvx` (`mcp_servers`, plugins) and the `shell_exec` / `execute_code` calls (environments per project, `pip`, `npm`, `uv`, `go`). A registry on a private address must also be declared as an [internal service](../administration/network-and-packages.md#internal-services-a-private-registry-git-server-or-api).

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `npm` | `String?` | `null` | npm registry (`NPM_CONFIG_REGISTRY`) |
| `pypi` | `String?` | `null` | PyPI "simple" index (`PIP_INDEX_URL`, `UV_INDEX_URL`, `UV_DEFAULT_INDEX`) |
| `go` | `String?` | `null` | Go module proxy (`GOPROXY`) |
| `token_env` | `String?` | `null` | **Name** of the variable (`.env`) of an access token, sent as `Bearer` to npm and as a password (user `__token__`) to pip/uv |
| `username_env`, `password_env` | `String?` | `null` | Basic authentication: names of the variables of the username and the password (or API token); both together, exclusive with `token_env` |
| `ca_file` | `String?` | `null` | PEM of the company's certificate authority (absolute path): `NODE_EXTRA_CA_CERTS`, `PIP_CERT`, `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE` |

URLs are in `https://` (`http://` only to loopback), without credentials or parameters. A missing credentials variable makes the MCP server unavailable with that message: it never falls back silently to the public registries. The section is on the **configuration floor** (the agent cannot redirect installations). With `tools.network: allowlist`, add the registry's host to `tools.network.allow`. The OSV check (`mcp.osv_check`) always queries `api.osv.dev`: turn it off or allow that host if the server has no outgoing access.

```yaml
registries:
  npm: https://artifactory.example.com/artifactory/api/npm/npm-virtual/
  pypi: https://artifactory.example.com/artifactory/api/pypi/pypi-virtual/simple
  token_env: ARTIFACTORY_TOKEN        # the value is in .env
  ca_file: /etc/ssl/certs/corp-ca.pem
```
