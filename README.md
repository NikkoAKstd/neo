<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/brand/banner.png">
    <source media="(max-width: 767px)" srcset="docs/brand/banner-mobile.gif">
    <img src="docs/brand/banner.gif" width="100%" alt="neo: the word drawn in green by the Matrix mode's rain of symbols">
  </picture>
</p>

**A self-hosted, private and fast AI agent, written in Rust.**

English · [Français](README.fr.md)

![Chat: a conversation with a Markdown answer (table, code)](docs/assets/screenshots/web/chat-conversation-en.png)

# neo

**neo** is an AI agent you host yourself: someone technical sets it up, then anyone can use it, for themselves or a whole team. You talk to it from a browser, a terminal or your editor. It answers, and it also acts: it reads and writes files, runs commands, searches the web and works on your repositories. **Every risky action waits for your approval.**

Your conversations stay on your machine. Only the messages sent to the model leave it, for the provider you chose, or go nowhere at all with a local model.

**[Install neo](docs/installation/README.md)** · **[Documentation](https://nikkoakstd.github.io/neo/)** · **[Contribute](CONTRIBUTING.md)**

## What you can do

### Talk to it

| | |
|---|---|
| **Pick up where you left off** | Close the tab: the answer keeps going on the server. A conversation started in the terminal continues in the browser. [Web interface](docs/web.md), [CLI](docs/cli.md) |
| **Find things, even offline** | One search across your conversations, documents, tasks and memories. Your latest conversations can be read offline on your phone. [Web interface](docs/web.md#search-everywhere-ctrl-k) |
| **Choose your models** | OpenRouter, OpenAI, Anthropic, Ollama, a LiteLLM proxy or any compatible API. A fallback model takes over when one goes down. [Models](docs/config/providers.md#providers--model-providers) |
| **Create several agents** | Each has its own personality, model and permissions. Bring them together in a **room**: they answer each other with `@name`. [Agents](docs/web/agent-editor.md) |
| **Teach it your habits** | The agent keeps a memory you can read and correct. A procedure you repeat becomes a **skill**. [Skills and memory](docs/skills.md) |

### Put it to work

| | |
|---|---|
| **Files, commands and the web** | The agent reads, writes, runs commands and Python, searches the web and uses an [isolated browser](docs/config/web-and-screen.md#webbrowser--a-browser-for-the-agent). All of it runs away from your keys. [Isolated tools](docs/administration/isolated-tools.md) |
| **A screen** | For programs that only have windows: the agent looks, clicks and types on an **isolated desktop** you can watch live, or on **your own computer**, for as long as you lend it. [A screen for the agent](docs/computer-use.md) |
| **Your documents** | Drop PDFs, Office documents or notes into a project: the agent answers and cites the page, and one click opens it. Searched by words, and by meaning if you want. [Documents](docs/documents.md) |
| **Plan mode** | `/plan`: the agent explores without changing anything, then submits a plan for your approval. [Plan mode](docs/web/chat.md#plan-mode) |
| **Code mode** | A session on a GitHub or GitLab repository: repository, branch, environment, and off it goes. The server clones, pushes and opens the PR (or MR) without handing the token to the agent. It can then **follow the PR**: the agent fixes failing checks and answers reviews. A **label on an issue** is enough to start a session that proposes the PR. It can also **review a colleague's PR**, line by line, and you approve before anything is sent. [Code mode](docs/web/code.md) |
| **Sub-agents** | It hands tasks to other agents, in parallel. **Matrix mode** launches dozens of them on a large job and brings back only the summary. [Custom agents](docs/cli/customize.md#custom-agents) |
| **Your services** | Connect MCP servers (GitHub, tickets, databases…) and plugins. [MCP](docs/skills.md#2-mcp--model-context-protocol) |

### Let it work without you

| | |
|---|---|
| **Scheduled tasks** | "Every morning at 8:30, summarize the news." The result lands in an inbox or a room. [Recurring](docs/web/projects.md#recurring-tasks). A task can also start when a [signed address](docs/webhooks.md) is called (alert, form, deployment) |
| **Task board** | A Kanban board whose cards are handed to your agents. [Tasks](docs/web/projects.md#tasks) |
| **Oracle** | A single point of contact that splits work between sessions, follows their progress and gives you a brief every morning, with your appointments and messages if you add them. [Oracle](docs/oracle.md) |

### Use it wherever you are

| | |
|---|---|
| **Browser** | On a computer or a phone, in English or French. [Web interface](docs/web.md) |
| **Voice** | A hands-free conversation: you speak, neo answers out loud. [Voice conversation](docs/web/voice.md) |
| **Compare models** | The same question to two or three models, side by side, with duration and cost; you continue with the best answer. [Compare](docs/web/compare.md) |
| **Know what it costs** | Every month, what weighed the most, and where a cheaper model could have been enough. `neo eval` compares your models on your own cases: quality, duration, cost. [Monthly report](docs/web/dashboard.md#monthly-report), [test cases](docs/cli/eval.md#test-cases--neo-eval) |
| **A link to send** | A copy of the conversation, readable without an account, with secrets masked, that expires. [Share](docs/web/sharing.md#sharing-a-conversation) |
| **Terminal** | Interactive, or in a script: `neo -q "…"` with JSON output. `@file` attaches a file, instructions you repeat become commands (`/deploy`), `neo commit` writes the message, and `neo --server <address>` drives the neo on your server from your workstation. [CLI](docs/cli.md) |
| **Editor** | VS Code, Zed and JetBrains. [Editors](docs/editors.md) |
| **Another agent** | Claude Code, Cursor or Codex can read your conversations, your memory and your documents. If you allow it, they can add a task or a memory, with your approval each time. [`neo mcp serve`](docs/mcp-serve.md) |
| **Your other programs** | A chat app, an editor or a script that speaks the OpenAI format calls your agents, with a key of its own. [API](docs/api.md) |
| **Slack and Teams** | A direct message, or a mention in a channel you opened. A thread is a conversation of neo, and you approve from it. [Slack and Teams](docs/chat.md) |

### Stay in control

| | |
|---|---|
| **Approve** | A card shows the exact action. You accept once, for the session, forever, or you refuse. [Approvals](docs/config/tools.md#approvals--when-to-ask-for-approval) |
| **Cap spending** | Limits per turn, per day and per agent, in tokens or dollars. [Budget](docs/config/spending.md#budget--spending-limits) |
| **Choose who gets in** | Tailscale, or your company's SSO. Nothing is exposed to the Internet by default. [Installation](docs/installation/README.md) |
| **Open it to a team** | Separate conversations per person, roles, audit log, metrics, data export and erasure. [Enterprise mode](docs/enterprise.md) |

## A look inside

The web interface (served by the server itself) and the CLI talk to the same core. Every screenshot is **generated** by [`scripts/screenshots`](scripts/screenshots/README.md) from made-up data; the full list is in [`docs/assets/screenshots/manifest.json`](docs/assets/screenshots/manifest.json).

| | |
|---|---|
| ![First screen: profile, model, effort and mode are set before you type](docs/assets/screenshots/web/chat-home-en.png) | ![Dashboard made of widgets](docs/assets/screenshots/web/today-en.png) |
| **Chat**: profile, project, model, effort and mode are set from the first screen. | **Dashboard**: a board of widgets, saved on the server. |
| ![A project linked to a shared workspace: who has access, and rooms](docs/assets/screenshots/web/workspaces-en.png) | ![Rooms: several profiles answering each other with @handle](docs/assets/screenshots/web/rooms-en.png) |
| **Shared workspaces**: folders shared between profiles, with their projects and rooms. | **Rooms**: several profiles (bots) that answer each other with `@handle`. |
| ![Oracle: the conversation with the assistant that drives neo, and the work handed to sessions](docs/assets/screenshots/web/oracle-en.png) | ![Tasks: Kanban board](docs/assets/screenshots/web/kanban-en.png) |
| **Oracle**: a single point of contact; the work goes out to sessions and comes back as reports. | **Tasks**: a Kanban board of tasks handed to profiles. |
| ![Scheduled tasks](docs/assets/screenshots/web/cron-en.png) | ![Code: a session on a repository](docs/assets/screenshots/web/code-session-en.png) |
| **Recurring**: scheduled tasks (cron) that deliver to a room. | **Code**: a session on a GitHub or GitLab repository, from the branch to the PR. |

![CLI: a conversation in the terminal (banner, status line, answer, /sessions)](docs/assets/screenshots/cli/repl-en.png)

The `neo` **CLI** opens the same data folder as the server: a conversation started in the terminal continues in the browser, and the other way round. Every page and variant (light theme, phone): [`docs/web.md`](docs/web.md) and [`docs/cli.md`](docs/cli.md).

## Install

| I want… | Mode |
|---|---|
| my agent everywhere, phone included | [Linux server](docs/installation/vps-linux.md) |
| the same, without Tailscale: a domain name and passkeys | [docker compose](docs/installation/docker-compose.md) |
| to try it in my terminal or my editor | [Local machine](docs/installation/local.md) (on a Mac: `brew install nikkoakstd/tap/neo`) |
| everything on my Mac or PC, isolated tools included | [Docker Sandboxes](docs/installation/docker-sandboxes.md) |
| to deploy it on a cluster | Kubernetes, with [Tailscale](docs/installation/kubernetes-tailscale.md) or a [company SSO](docs/installation/kubernetes-sso.md) |

The most common way, on a Debian or Ubuntu server (x86_64 or arm64) already connected to [Tailscale](https://tailscale.com) (a private network between your devices):

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tailscale-login you@example.com
```

Then open `https://<your-server>.<your-tailnet>.ts.net/` from a device on the same network. Requirements, checks and rollback: [the full page](docs/installation/vps-linux.md).

Kubernetes and Docker Sandboxes are more recent: the chart has been tried on a single-node K3s cluster, and the kit runs with `sbx` on a Mac. Each page says what has been tried.

> **Coming from Hermes-rust?** It is the same program under a new name. The installer carries over your data, services and settings; the command and details are in [`docs/migration.md`](docs/migration.md#from-hermes-rust-to-neo-10).

## Documentation

| Need | Page |
|---|---|
| Browse everything | [Documentation index](docs/README.md) |
| Install, update | [Installation](docs/installation/README.md), [migration and backups](docs/migration.md) |
| Configure | [Configuration](docs/config.md), [running a server](docs/administration/README.md) |
| Fix a problem | [Troubleshooting](docs/troubleshooting.md) |
| Understand the code, propose a change | [Contributing](CONTRIBUTING.md), [technical documentation](docs/contributing/README.md) |
| Report a vulnerability | [Security](SECURITY.md) |

## License

MIT, see [`LICENSE`](LICENSE). The [disclaimer](DISCLAIMER.md) describes the limits of a self-hosted AI agent; it does not replace the license and is not a terms-of-use contract.

neo is a Rust rewrite of [hermes-agent](https://github.com/nousresearch/hermes-agent) (Nous Research, also MIT): their copyright notice is kept in `LICENSE`, as the license requires, and ships with the release archives and the Docker image.
