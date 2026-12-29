# Plugins, mods and development

Adding to the interface: the marketplace, the mods, or its code. [All the pages about the interface](../web.md).

## Plugin marketplace

Settings › **Plugins** › *Marketplace*: browse a catalog and install a plugin in one click. An installed plugin **always arrives disabled**.

| Source | Format | Trust |
|---|---|---|
| **Hermes Agent** (built in) | `plugin-catalog/*.yaml` of `NousResearch/hermes-agent`, with a pinned commit | according to the entry (official, verified, community) |
| **Claude Code** (built in) | `.claude-plugin/marketplace.json` of `anthropics/claude-plugins-official` | verified |
| **Your sources** (8 at most) | a `marketplace.json` at an `https://…` address, or a GitHub repository | **not verified**: each installation asks for a confirmation |

- **Installing is off by default**: `plugins.install.enabled: true` in `config.yaml`, then a restart. You can browse without it.
- **Static analysis**: a plugin classified `dangerous` is refused; `caution` shows the findings (severity, file and line) and lets you choose *Install anyway (disabled)*. Texts that only describe a command, in documentation or tests, do not block.
- A plugin's **MCP servers** only start when it is enabled and keep the approval per call.
- A **Claude Code** plugin is not necessarily compatible: its skills are taken over, its hooks, commands and agents are not.
- The server needs `git` and access to `github.com`; only `https://` is accepted.

## Interface mods

A **mod** is a plugin whose `plugin.yaml` has a `mod:` section. Its three basic parts are **declarative**: three JSON files, **no third-party code**.

```yaml
# plugin.yaml
name: midnight-blue
version: 1.0.0
description: Midnight blue theme
mod:
  theme: theme.json      # color tokens
  status: status.json    # status line
  toasts: toasts.json    # notifications
```

| File | Content | Checked by the server |
|---|---|---|
| `theme.json` | `{"dark": {"accent": "#33ccff", "bg": "oklch(0.17 0.03 255)"}, "light": {…}}` | tokens among `bg, panel, panel-2, raised, field, line, line-strong, text, muted, faint, accent, accent-ink, accent-text`; values `#hex`, `oklch()`, `oklab()`, `rgb()`, `hsl()`. Alert colors cannot be redefined |
| `status.json` | `{"template": "{model} · {context_pct}%"}` | fields `model, profile, project, context_pct, tokens_in, tokens_out, calls, state`; 120 characters of **text** |
| `toasts.json` | `{"rules": [{"on": "turn_end", "min_seconds": 60, "message": "Done"}]}` | events `turn_end`, `connection_lost`, `connection_restored`; 8 rules, 100 characters of text |

- **Safe mode**: add `?safe=1` to the address and no mod applies, for as long as the tab is open; `?safe=0` brings them back.
- **Trying before enabling**: *Try for 30 s*, then *Keep (enable)* or cancel.
- With several mods, the last theme wins, token by token. The CLI ignores mods.

![Interface mod: theme and status line](../assets/screenshots/web/mod-theme-en.png)

![Preview of a mod before enabling it](../assets/screenshots/web/mod-preview-en.png)

### Isolated panels

A mod can bring **panels**: a **self-contained** HTML page (≤ 256 KiB, a single file) displayed on the right of the chat. It is the only place where third-party code runs in the browser.

```yaml
mod:
  panels:
    - id: session
      title: Session
      entry: panels/session.html
      data: [session, theme]     # read-only sources, among these
```

![A mod's panel on the right of the chat](../assets/screenshots/web/mod-panel-en.png)

- **Its own consent**: a panel is only served if the plugin is enabled and you clicked *Allow running*. A plugin changed afterwards loses it.
- **A checked page**: no external address, `<script src>`, `<link>`, `<iframe>`, `<form>` or `@import`.
- **An isolated frame**: `sandbox="allow-scripts"` without `allow-same-origin`, and a CSP that cuts the network. Neither cookies, nor storage, nor token.
- **A narrow channel**: the panel sends `{type: "neo:request", id, source}` (answer `neo:response`) or `{type: "neo:subscribe", source}` (updates `neo:update`), for the declared sources only: `session` (model, agent, project, state, context, tokens) and `theme`. It can write nothing.

### Suggested hooks

A mod can **suggest** hooks; they only enter the configuration after a click on *Add this hook*, which shows the command.

```yaml
mod:
  hooks:
    - event: turn_end            # pre_tool_call, post_tool_call, turn_end, session_start, session_end, post_compact
      command: echo done >> ~/.neo/turns.log
```

![A mod's page: suggested panel and hook](../assets/screenshots/web/mod-hooks-en.png)

The command is one shell line (≤ 1024 characters), run in the tools daemon: `tools.enabled` is required. The hook is tied to the plugin's hash and taken into account when the server **starts**; disabling or changing the plugin removes it.

## Developing the interface

```bash
cd web
npm ci
npm test                    # vitest
npm run typecheck
npm run build               # static export in web/out
```

A visible text is written in French in `tr("…")` (`web/src/lib/i18n.ts`) and its translation goes in `web/src/lib/i18n.en.ts`; `node web/scripts/i18n-wrap.cjs --dry` reports the forgotten ones. `npm run build -- --fr-only` builds French only, faster.

With hot reloading (`npm run dev`, http://localhost:3000) against a real server of the tailnet:

```bash
NEO_DEV_TARGET=https://vps.tailnet.ts.net \
NEXT_PUBLIC_NEO_WS_ORIGIN=wss://vps.tailnet.ts.net \
npm run dev
```

`/api` and `/auth` are relayed to the server; the WebSocket reaches it directly. `/auth/web/session` requires the page to come from the same origin: prefer building and letting the server serve `web/out`.

**Accessibility.** `scripts/screenshots/audit.mjs` goes through the pages at 390 px and 1280 px and reports horizontal overflows, targets that are too small, interface texts that are too long and axe-core violations (WCAG 2.1 AA). Protocol: [contract](../fr/contributing/contract/tier1.md) (in French).
