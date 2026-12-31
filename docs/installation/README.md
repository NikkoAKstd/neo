# Installing neo: choosing a mode

There are six ways to install neo. Answer two questions: **where** should it run, and **who** should reach it?

| Your situation | Mode | Page |
|---|---|---|
| I have a Linux server and I want my agent everywhere, phone included | **Linux server (VPS)**, reached through Tailscale | [vps-linux.md](vps-linux.md) |
| I have a server and a domain name, and nothing else | **docker compose**, signing in with a passkey | [docker-compose.md](docker-compose.md) |
| I have a Kubernetes cluster and my team uses Tailscale | **Kubernetes + Tailscale** | [kubernetes-tailscale.md](kubernetes-tailscale.md) |
| I have a Kubernetes cluster and a company directory (Okta, Entra ID, Keycloak, Google…) | **Kubernetes + SSO** | [kubernetes-sso.md](kubernetes-sso.md) |
| …and the interface must stay on a private network, with Teams still reaching it | **Private network** | [kubernetes-private.md](kubernetes-private.md) |
| …and no client secret or database password is kept anywhere | **Pod identity** | [kubernetes-identity.md](kubernetes-identity.md) |
| I want everything on my own machine, isolated tools included | **Docker Sandboxes** (Mac, Windows, Linux) | [docker-sandboxes.md](docker-sandboxes.md) |
| I want neo in my terminal or my editor, without a server | **Local machine** (Mac, Linux) | [local.md](local.md) |

Not sure? To try it in a few minutes: [local machine](local.md). For everyday use: [Linux server](vps-linux.md).

## What each mode gives you

| | Linux server | Kubernetes | docker compose | Docker Sandboxes | Local machine |
|---|---|---|---|---|---|
| Web interface | yes | yes | yes | yes | with Tailscale on the machine |
| Terminal (`neo`) | yes | yes, through `kubectl exec` | yes, through `docker compose exec` | yes, through `sbx exec` | yes |
| Isolated agent tools (files, commands, code) | yes | optional | yes | yes | optional on Linux, no on a Mac: in the editor, or with `neo --tools local`, they run under your account |
| Scheduled tasks, Kanban, rooms | yes | yes | yes | yes | only while `neo-server` is running |
| Updating | `neo update` | new image | new image | new kit | `neo update`, or Homebrew on a Mac |
| Already tried in real conditions | yes, [at each version](../contributing/real-conditions.md) | the SSO variant: yes, [at each version](../contributing/real-conditions.md), without a real identity provider. The Tailscale variant: not yet | not yet with a public domain; the rest, at each image | yes: with `sbx` on a Mac | on a Mac: yes, [at each version](../contributing/real-conditions.md) |

*Isolated tools*: the agent's commands run in a separate program, under another user, with no access to your keys or to neo's data.

## What you need in every case

- **A language model**: an API key (OpenRouter by default, Anthropic, OpenAI or any compatible API), or a local model such as Ollama. See [`config.md`](../config/providers.md#providers--model-providers).
- **A way to prove who you are**, for the web interface: Tailscale, the company directory, a passkey (docker compose), or a password (Docker Sandboxes, where a single user on their own machine can [turn it off](docker-sandboxes.md#without-a-password)). The server only listens on its own machine and refuses anyone missing from `auth.allowed_logins`.

> The Docker image alone is not an installation mode: the server only listens on the container's local address, so `docker run -p` does not make it reachable. It needs a neighbor that checks identity, which the docker compose, Kubernetes and Docker Sandboxes modes provide.

## What the agent knows of its surroundings

neo recognizes the mode by itself and tells the agent at the start of each conversation, so that it behaves accordingly:

| Mode | What the agent is told |
|---|---|
| Linux server, docker compose | it works in an isolated space of the server, not on your computer; for the server itself, it gives you the command to run |
| Kubernetes | its files are temporary, and the network is closed or limited |
| Docker Sandboxes | your project folder is the real one; the rest goes away with the sandbox |
| Local machine, in the editor or with `neo --tools local` | nothing is isolated: it acts on your real files, under your account |
| Local machine, in the terminal, without isolated tools | it has no files or commands: it gives you the one to run |

It is also told whether it works for one person or for an [organization](../enterprise.md). A conversation already open keeps what it was told when it started.

## After installing

1. [Configure models and options](../config.md)
2. [Discover the web interface](../web.md) or [the command line](../cli.md)
3. [Manage the agent's tools](../administration/README.md) (Linux server)
4. Something wrong? [Troubleshooting](../troubleshooting.md)

Coming from Hermes-rust, neo's former name? See [Migration](../migration.md#from-hermes-rust-to-neo-10).
