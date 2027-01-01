# Network: what neo connects to, and how to check it

In a closed network, every outbound connection has to be opened by someone. `neo doctor` lists the hosts this installation needs, from its configuration, and says where a connection stops.

```bash
neo doctor --network            # check
neo doctor --network --export   # the list alone, without connecting (--export json for a program)
```

Administrators have the same check in **Settings › System › Doctor › Check the network**.

## What is checked

For each host and port, in this order, stopping at the first failure:

| Step | Failure | What to fix |
|---|---|---|
| name | the name does not resolve | the DNS zone (a private endpoint needs its private zone) |
| connection | no connection to the address | the firewall |
| proxy | the proxy refuses or does not answer | allow the host on the proxy |
| certificate | TLS fails | the company's certificate authority in the system, or no inspection for this host |

Nothing is sent beyond the TLS handshake (PostgreSQL's request for TLS included): no key, no request to a model, no cost. Each step waits three seconds at most. To try the accounts themselves, use `neo doctor --live`.

Each line says whether the address is **private or public** and whether the proxy was used. The check runs where the connection is made: the server, the tool daemon (the agent's commands) or the MCP daemon, since their firewalls differ. A daemon that is not running shows as not checked.

## Hosts that must stay private

```yaml
deployment:
  private_hosts:
    - db.corp.example.com
    - "*.openai.azure.com"
```

For these, a public address is a failure: a private endpoint whose DNS zone is missing is then noticed.

## Hosts by feature

Only what is turned on is listed.

| Feature | Hosts (port 443 unless said) |
|---|---|
| Models | the address of each provider used by a model, and its token endpoint |
| Microsoft Teams | `login.microsoftonline.com`, `login.botframework.com`, `smba.trafficmanager.net`; for files, `*.sharepoint.com` (not listed: the name depends on your organization) |
| Slack | `slack.com`, `wss-primary.slack.com`, `files.slack.com` |
| Web search | the engine of `web.search` (`api.tavily.com`, `api.search.brave.com`, `api.exa.ai`, `html.duckduckgo.com` or your SearXNG), `api.x.ai` for X search |
| Updates | `api.github.com`; with automatic installation, `github.com` and `release-assets.githubusercontent.com` |
| Code mode | GitHub or GitLab (server and tools) |
| Skills hub | `api.github.com`, `raw.githubusercontent.com`, the index of each source |
| MCP servers | their address; `registry.npmjs.org` or `pypi.org` and `files.pythonhosted.org` for `npx` and `uvx`, or your registries; `registry.modelcontextprotocol.io` (catalog), `api.osv.dev` |
| Notifications | `fcm.googleapis.com`, `updates.push.services.mozilla.com`, `web.push.apple.com` |
| PostgreSQL | the server of `database.url_env`, and the identity provider with `neo_identity` |
| On demand | `models.dev` (model list), `artificialanalysis.ai` (ranking, with its key) |

Not listed because neo cannot know them: what the agent fetches from the web, what a command of the agent downloads beyond `tools.network.allow`, and what a stdio MCP server contacts by itself. The sign-in proxy (oauth2-proxy) has its own configuration: open your identity provider to it.

## Behind an outbound proxy

The server follows `HTTPS_PROXY` and `NO_PROXY` for its HTTP calls, and this check does the same. PostgreSQL does not go through an HTTP proxy. Not every part of neo has been verified behind a proxy: a line that passes here shows that the proxy lets the host through, not that the feature was tried.

Where outbound traffic only goes through an HTTP proxy: [behind a company proxy](company-proxy.md).
