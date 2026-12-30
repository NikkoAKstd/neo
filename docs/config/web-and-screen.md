# Web, browser and screen

Web search and pages, the agent's browser, its screen. [All the sections](../config.md).

## `web` — Web tools

There is no general switch:

- `web_search` is offered as soon as a provider can be used, with or without the tools daemon: the server makes the request;
- `web_fetch` is always offered too. What it asks of you depends on where neo runs:

| | Who reads the page | Your approval |
|---|---|---|
| **With the tools daemon** (`tools.enabled: true`) | the daemon, isolated | none |
| **Without it** (Mac, editor, a server or a cluster whose tools are off) | neo itself | one card per site |

Everywhere, only public addresses are reachable, redirections included. Without the daemon, nothing isolates the agent and an address can carry data out, so:

- the card shows the whole address **before anything leaves**. *For the session* covers the other pages of the same site; a subdomain is another site;
- a page that redirects to another site is not followed: that site gets its own card;
- to stop being asked, list the sites you trust in `web.policy.allow` (the agent then reads **only** those), or add `web_fetch:docs.example.com` to `tools.allow.always`. Do one or the other for a scheduled task: its card expires if nobody answers.

If `tools.enabled` is `true` and the daemon cannot be reached, neither tool is offered until it is back.

`policy.allow` and `policy.deny` apply to both.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `search.provider` | `String` | `"tavily"` | Provider of `web_search`: `tavily`, `brave`, `exa`, `searxng` or `duckduckgo`. Without a usable provider (missing key), the tool is not offered |
| `search.api_key_env` | `String` | `"TAVILY_API_KEY"` | Name of the variable of the Tavily key |
| `search.key_env` | `Map` | `{}` | Name of another provider's variable (defaults: `BRAVE_SEARCH_API_KEY`, `EXA_API_KEY`) |
| `search.fallbacks` | `[String]` | `[]` | Providers tried next if the first one fails (5 at most in total) |
| `extract.enabled` | `bool` | `false` | Offers `web_extract`: the readable text of several pages |
| `policy.deny`, `policy.allow` | `[String]` | `[]` | Forbidden sites, or the only allowed sites (subdomains included) |
| `browser.enabled` | `bool` | `false` | Offers the `browser` tool: a real browser for the agent (below) |
| `browser.max_chars` | `usize` | `20000` | Characters of a page's text returned per action (2000..40000); the agent can ask for the rest |
| `browser.idle_s` | `u64` | `600` | Seconds without an action before a conversation's browser is closed (60..3600) |

### `web.browser` — A browser for the agent

With `web.browser.enabled: true`, the agent can **open a page, read it, click, type, choose from a list, press a key, scroll, go back and take a screenshot**. The page's JavaScript runs: it is the tool for sites `web_fetch` cannot read.

- **What needs your approval**: clicking, typing, choosing, pressing a key. The card names the site and the element as the browser sees them (never as the model describes them), and the action is refused if the page has changed in the meantime. "For this session" is worth **one site**. Answering "OK" to a question from the page ("Delete?") is asked separately; without that, the answer is "Cancel". Opening, reading, scrolling and taking a screenshot ask for nothing, like `web_fetch`.
- **Where it runs**: in the tools daemon, never in the server. Chromium keeps its own sandbox, in its cgroup and in an **empty** network namespace whose only way out is the filtering proxy: public addresses on 80 and 443 only, for the page as well as its images, scripts and redirects. `web.policy` and `tools.network` apply (`deny`: no browser; `allowlist`: its hosts only).
- **What it does not have**: your accounts, your cookies, your passwords. The profile is created empty for each conversation and erased with it or after `idle_s`. No download, file upload or extension.
- **Screenshots** are stored in the workspace (`browser/`) and published as artifacts: you see them in the conversation. The model looks at them with `vision_analyze`, if a vision model is set.
- **Limits**: 1 GiB and 2 browsers open at once per daemon; a frame served by another site is not read; sites that block robots block it too (it does not disguise itself). The agent's commands run under the same system account as the browser: a command you approve could read its profile while it is open.

**Installation** (Linux, systemd daemon):

```bash
sudo apt install chromium
sudo install -D -m 0644 deploy/neo-tools.service.d/browser.conf.example /etc/systemd/system/neo-tools.service.d/browser.conf
sudo systemctl daemon-reload && sudo systemctl restart neo-tools
```

The drop-in allows the namespaces that isolation needs and raises the daemon's memory (Chromium does not fit in the unit's 400 MB). Then `web.browser.enabled: true`, a server restart, and the **Doctor** in the settings says whether the browser starts. A Chromium installed elsewhere is given to the daemon with `--browser PATH`. The Docker image and the Kubernetes deployment do not ship Chromium.

## `computer` — Screen, mouse and keyboard

The `computer` tool: the agent looks at a screen and uses it like a person. The guide is in [computer-use.md](../computer-use.md). Reserved for humans (the agent's `config` tool cannot change this section).

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `desktop.enabled` | `bool` | `false` | An **isolated desktop** per conversation, on the tools daemon's machine |
| `desktop.size` | `String` | `"1280x800"` | Size of that screen: `1280x800`, `1024x768`, `1280x1024` or `1440x900` |
| `desktop.idle_s` | `u64` | `900` | Seconds without an action from the agent before the desktop is closed (60..7200) |
| `share.enabled` | `bool` | `false` | Accepts that a person lends **their own computer** to their conversations (`neo computer share`) |
