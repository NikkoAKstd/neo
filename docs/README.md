# neo documentation

neo is an AI agent you host yourself. First visit? Start by [choosing an installation mode](installation/README.md).

## Using neo

### Install

| Page | For |
|---|---|
| [Choosing a mode](installation/README.md) | comparing and deciding |
| [Linux server](installation/vps-linux.md) | your agent everywhere, through Tailscale |
| [docker compose](installation/docker-compose.md) | a server and a domain name, signing in with a passkey |
| [Kubernetes + Tailscale](installation/kubernetes-tailscale.md) | a cluster, a team on Tailscale |
| [Kubernetes + SSO](installation/kubernetes-sso.md) | a cluster, the company directory |
| [Docker Sandboxes](installation/docker-sandboxes.md) | everything on your own machine, isolated tools included |
| [Local machine](installation/local.md) | the terminal and the editor, without a server |

Going further on Kubernetes: [day to day, LiteLLM, high availability](installation/kubernetes-options.md), [enabling the tools](installation/kubernetes-tools.md), [the commands in other pods](installation/kubernetes-tools-pods.md), [stdio MCP servers](installation/kubernetes-mcp.md).

### Use it every day

| Page | Content |
|---|---|
| [Web interface](web.md) | the screens, then a page for each: [chat](web/chat.md), [artifacts](web/artifacts.md), [projects and tasks](web/projects.md), [dashboard](web/dashboard.md), [Code mode](web/code.md), [settings](web/settings.md), [on a phone](web/phone.md)… |
| [Command line](cli.md) | `neo` in the terminal and in scripts: [subcommands](cli/commands.md), [REPL](cli/repl.md), [custom commands and agents](cli/customize.md), [remote server](cli/remote.md)… |
| [Editors](editors.md) | VS Code, Zed, JetBrains |
| [Giving access to another agent](mcp-serve.md) | Claude Code, Cursor or Codex read your conversations, your memory and your documents |
| [A screen for the agent](computer-use.md) | it uses a spreadsheet or any windowed program, on an isolated desktop or on your computer |
| [Oracle](oracle.md) | a single assistant that hands out the work |
| [Workflows](workflows.md) | chain dependent tasks between sub-agents, each checked before the next |
| [Benchmarks](benchmarks.md) | versioned tasks in isolated folders, compared across models and configurations |
| [Code intelligence](code-intelligence.md) | where a name is defined or used, from an index of the code or rust-analyzer |
| [Interrupted turns](runs.md) | what happens to a turn when the server stops, and how to go on |
| [Tracing](tracing.md) | follow a request through model calls, tools and sub-agents |
| [Asking your documents](documents.md) | PDFs and notes in a project, answers that cite the page |
| [Inbound webhooks](webhooks.md) | an alert, a form or a deployment starts a task |
| [API for other programs](api.md) | a chat app, an editor or a script calls your agents, in the OpenAI format |
| [Slack and Teams](chat.md) | talk to your agents, and approve, from a thread |
| [Skills, MCP and memory](skills.md) | teach the agent your procedures, connect your services |

### Configure and run

| Page | Content |
|---|---|
| [Configuration](config.md) | `config.yaml`, one page per subject: [providers](config/providers.md), [spending](config/spending.md), [tools and approvals](config/tools.md), [MCP](config/mcp.md)…; [full example](examples/config.example.yaml) |
| [Running a Linux server](administration/README.md) | isolated tools, folders, network, MCP, checking the isolation |
| [Enterprise mode](enterprise.md) | roles, audit, metrics, personal data |
| [High availability](high-availability.md) | PostgreSQL and standby servers |
| [Capacity](capacity.md) | How many people a server carries, and which settings to change |

### Update, troubleshoot

| Page | Content |
|---|---|
| [Migration and backups](migration.md) | updating, backing up, rolling back |
| [Troubleshooting](troubleshooting.md) | by symptom |

## Contributing to neo

For the people and agents who change the code:

| Page | Content |
|---|---|
| [Contribution guide](../CONTRIBUTING.md) | cloning, testing, proposing a change |
| [Technical documentation](contributing/README.md) | where to start, depending on what you change |
| [Architecture](contributing/architecture.md) | components and boundaries |
| [Checks and releases](contributing/ci-cd.md) | `scripts/ci-local.sh`, publishing |
| [Writing documentation](contributing/documentation.md) | where to write, with which rules |

## License and disclaimer

neo is distributed under the [MIT license](../LICENSE). Also read the [disclaimer](../DISCLAIMER.md) about the limits of AI answers, actions and third-party integrations.
