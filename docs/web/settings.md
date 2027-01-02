# Settings, memory and files

The screens of *Settings*, then the Memory and Files pages. MCP servers have [their own page](mcp.md). [All the pages about the interface](../web.md).

## Models

![Settings: models](../assets/screenshots/web/settings-en.png)

**Providers.** The services that host the models, with *Test* and *Remove*; one of them is the default.

**Add a provider** starts from a list (OpenRouter, OpenAI, Anthropic, DeepSeek, Moonshot, Mistral, Groq, Together, xAI, Ollama, LM Studio) that fills in the type of API, the address and the key's variable; another one lets you set everything, including OAuth and fixed headers for a gateway. *Test the connection* reads the list of models. Providers and models added in the app are **active right away**, without a restart.

![Settings: adding a provider](../assets/screenshots/web/settings-provider-en.png)

**Models.** Each declared model has **Edit** (display name, context window, maximum output, prices, capabilities) and **Use** (it becomes the model of new conversations).

![Settings: editing a declared model](../assets/screenshots/web/settings-model-edit-en.png)

**Capability ranking.** The lists put the most capable models first, according to [Artificial Analysis](https://artificialanalysis.ai)'s index. Paste its free API key here. Details: [`model_ranking`](../config/models.md#model_ranking--ranking-models-by-capability).

![Settings: capability ranking](../assets/screenshots/web/settings-ranking-en.png)

**One model per use.** The declared model for each use: Kanban workers, triage, cron, sub-agents, titles, compression, plan, vision, images, videos, dictation, speech… grouped by family. The models suited to the use come first; under **Advanced**, *Choose from the catalog…* queries the providers that publish a list. Restart required.

![Settings: one model per use](../assets/screenshots/web/settings-routing-en.png)

![Settings: one model per use, OpenRouter's catalog](../assets/screenshots/web/settings-routing-catalog-en.png)

**Generating videos.** `routing.video` names a model whose provider serves the asynchronous `/videos` API (OpenAI Sora style). Without this setting, the tool is not offered. Each video asks for an approval ("once" or "session", never "always": it costs money), within the limits of `media.video.*`. A video weighs 10 MiB at most.

**Automatic routing by difficulty** has its own form: a decision model, one model per tier, the effort. See [`routing.auto`](../config/routing.md#routingauto--automatic-routing-by-difficulty).

![Settings: automatic routing](../assets/screenshots/web/settings-routing-auto-en.png)

![Settings: fallbacks and automatic routing](../assets/screenshots/web/settings-models-routing-en.png)

## Configuration

All the settings of `config.yaml`, in thirteen themes (administrators only). Each one has a plain **label**, some help and a field of the right type. The search covers the label, the help and the key; filters isolate the **customized**, **pending** and **immediate** settings.

- A setting is validated by the server before being written, one at a time, and can return to its default.
- While a feature is off, only its switch is shown: Slack, Teams, Code mode, web extraction, the agent's browser, the isolated desktop, fan-out, workflows, SCIM and metrics. Its settings keep their value and come back when it is turned on.
- A setting written but not applied yet carries a "restart pending" badge, and a banner offers to restart.
- Each theme first shows its common settings; the rest is behind **Advanced**. The **Models** tab (ranking, model sheets, routing, voice, fallback) and the **System** tab (automations, import, toolsets, server and maintenance) do the same with whole cards.
- API keys and secrets go in the encrypted vault and are never read back.

![Settings: configuration editor](../assets/screenshots/web/settings-config-en.png)

![Settings: a setting waiting for a restart](../assets/screenshots/web/settings-config-pending-en.png)

![Settings: searching the configuration](../assets/screenshots/web/settings-config-search-en.png)

![Settings: API keys and secrets](../assets/screenshots/web/settings-secrets-en.png)

## Skills

Install a skill, propose the curator's changes (approve, refuse, restore, with the diff), update those of the hub, scan one before installing it: [Skills, memory and MCP servers](../skills.md). A skill the agent wrote and that is [held for review](../skills.md#the-life-of-an-agents-skill) has a badge there. The **custom commands** are in the same tab: a repeated instruction becomes `/name` ([format](../cli/customize.md#custom-commands)); everyone can call them, administrators write them.

![Settings: the curator's proposals and the hub's updates](../assets/screenshots/web/settings-skills-proposals-en.png)

![Settings: skills](../assets/screenshots/web/settings-skills-config-en.png)

![Settings: a custom command](../assets/screenshots/web/settings-commands-en.png)

## Plugins

A plugin installed from the [marketplace](extending.md#plugin-marketplace) always arrives disabled; turn it on in the list. *Delete permanently* erases its folder, its records and its mentions in `config.yaml`, even when *Uninstall* refuses.

![Settings: plugins and marketplace](../assets/screenshots/web/settings-plugins-en.png)

![Settings: plugins](../assets/screenshots/web/settings-plugins-config-en.png)

## Agents

![Settings: agents](../assets/screenshots/web/settings-agents-en.png)

![Settings: an agent's pixel-art character](../assets/screenshots/web/settings-agent-avatar-en.png)

## Integrations

Where you talk to your agents from outside neo.

- **Slack and Teams**: an administrator connects neo, then each person links their account. [Slack and Teams](../chat.md).
- **API keys**: for another program to call your agents. [The OpenAI-compatible API](../api.md).

## System

Administrators only.

- **Updates**: current version, latest release, check and install. Automatic installation: [`update`](../config/operations.md#update--updates).
- **Restart the server**: the turns in progress are interrupted, their partial answers kept. The server exits with code **75** and its supervisor starts it again (`Restart=on-failure`); without a supervisor, it stays stopped.
- **Doctor**: checks of the live server, one-click fixes, **Check the models** (does each provider still offer the declared models?) and **Try my accounts** ([details](../cli/commands.md#trying-your-accounts-neo-doctor---live)).
- **Studio**: installs draw.io, Mermaid, Excalidraw and ffmpeg. Offline: `neo studio install <editor> --from <file or folder>`, with the same hashes required.
- **Backup**: configuration, agents and skills to a private Git repository, and restoring them. Never secrets or conversations. [`backup`](../config/operations.md#backup--backup-to-a-private-git-repository).
- **Automations**: "when this event happens, start this scheduled task". [`automations`](../config/automation.md#automations--on-an-event-do-without-a-model).
- **External harnesses**: the connection of Claude Code, Codex, Kimi, Copilot and OpenCode to their account. **Sign in** opens the address given by the CLI; you then paste a code, or enter the device's code. For a server without a browser, paste the long-lived token of `claude setup-token`: it goes in the encrypted vault. The real sign-ins of Codex, Kimi and Copilot have not been tried by the project.
- **Copy another agent**: a zip of its folder (`SOUL.md`, `memories/`, `skills/`), with a preview first. What already exists is kept, and a file that looks like a secret is held back.
- **Starting projects**: created once, to get going.

![Settings: system and server restart](../assets/screenshots/web/settings-system-en.png)

![Settings: server and maintenance](../assets/screenshots/web/settings-system-server-en.png)

![Settings: Doctor, real test of the accounts](../assets/screenshots/web/settings-doctor-live-en.png)

![Settings: Studio, installing draw.io](../assets/screenshots/web/settings-studio-en.png)

![Settings: connecting a harness to its account](../assets/screenshots/web/settings-harness-account-en.png)

![Settings: automations, copying another agent and starting projects](../assets/screenshots/web/settings-import-en.png)

## Organization

Administrators only, in both deployment modes: overview and **users** (disable, export, erase), sign-in and SSO, limits and budgets, audit and retention, with the audit log and the database copies. These screens show the same settings as the general editor. Details: [enterprise mode](../enterprise.md).

![Settings: organization, overview](../assets/screenshots/web/settings-organization-en.png)

![Settings: sign-in and SSO](../assets/screenshots/web/settings-org-identity-en.png)

![Settings: limits and budgets](../assets/screenshots/web/settings-org-budgets-en.png)

![Settings: audit and retention, chained log and database copies](../assets/screenshots/web/settings-org-audit-en.png)

## Memory

![Memory: MEMORY.md, USER.md, an agent's soul, and the consolidation proposed by the periodic review](../assets/screenshots/web/memory-en.png)

With `memory.consolidation.enabled`, the page shows the **proposed consolidation** (removed entries struck through, added ones in green): *Apply* (after saving the old text) or *Dismiss*. **Propose a consolidation** starts a review right away.

## Files

![Files: Git panel](../assets/screenshots/web/files-git-en.png)

The page shows the host folders (`tools.roots`), and the *Workspace* panel of a conversation its own files. You can create, send (10 MiB at most each), rename, download and delete. Deleting is final: there is no recycle bin, and a folder that is not empty asks twice.

A Markdown file is displayed formatted, an image or a video is shown, a PDF or an office document shows its extracted text, read-only. **Git**: change of branch, diff from the base branch, cancelling a file's changes, linked worktrees.
