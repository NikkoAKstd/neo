# Installing neo with docker compose and passkeys

**Who it is for**: you have a server and a domain name, and neither Tailscale nor a company directory. People sign in with a **passkey**: a fingerprint, a face, a PIN or a security key. There is no password, and no outside service.

```
 browser ──443──▶ https (Caddy) ──▶ gate: passkeys ──▶ server 127.0.0.1:9119
                                                          │ a socket
                                                          ▼
                                                        tools: the agent's files and commands, on another network
```

## What you need

- **A Linux server** with 2 GB of memory or more, and [Docker](https://docs.docker.com/engine/install/) with compose 2.30 or later (`docker compose version`).
- **A domain name that points to it**, such as `neo.example.com`. An IP address is not enough: browsers tie a passkey to a name.
- **Ports 80 and 443** open to the internet. They are used to get the HTTPS certificate, on its own, from Let's Encrypt.
- **An API key** for a model: OpenRouter here, [any other](../config/providers.md) afterwards.

## Install

1. **Get the file** in a folder of its own:

   ```bash
   mkdir neo && cd neo
   curl -fsSLO https://raw.githubusercontent.com/NikkoAKstd/neo/main/deploy/compose/compose.yaml
   ```

2. **Write your two settings** in a file named `.env`, next to it:

   ```bash
   NEO_DOMAIN=neo.example.com
   OPENROUTER_API_KEY=sk-or-…
   ```

   Then `chmod 600 .env`: it holds your key.

3. **Start neo**:

   ```bash
   docker compose up -d --wait
   ```

4. **Create your account.** The address is in the logs:

   ```bash
   docker compose logs gate
   ```

   Open the link that ends with `#code=…`, choose a name, and create your passkey. The link works once, for 24 hours. For a new one: `docker compose exec gate neo-gate code`.

This first account is an administrator. **Add a second passkey right away, on another device**: with only one, losing it locks you out.

## Check that it works

1. `docker compose ps` shows `server`, `gate`, `https`, `tools` and `shared` running (`shared` only holds the network that `server` and `gate` have in common).
2. Open `https://neo.example.com` and send a message.
3. Ask the agent to run `id`: an approval card appears, then the result.

## Inviting people

Your account page is at `https://neo.example.com/_gate/`, or in *Settings*, at the top. An administrator can:

- **invite** someone: give their name, then send them the link. It works once, for 24 hours;
- **make a new link** for someone who lost their passkey;
- **remove** someone. They are signed out within seconds, open pages included.

| | Administrator | Member |
|---|---|---|
| Talk to neo, run tasks | yes | yes |
| See the conversations of others | yes | no |
| Settings, keys, agents, invitations | yes | no |

Everyone sees and closes their own sessions there, and adds or removes their own passkeys. A session ends after 30 days without use, and after 180 days in any case.

To change someone's role, remove them and invite them again **under the same name**: they find their conversations again. For the same reason, never give the name of someone who left to somebody else.

These roles come from `deployment.mode: enterprise`, already set in `config.yaml` ([what it changes](../enterprise.md)). Keep it when there are several of you: in `personal` mode, everyone would be an administrator.

## Lost passkey

Ask an administrator for a new link. If you are the only one, on the server:

```bash
docker compose exec gate neo-gate people        # who has an account
docker compose exec gate neo-gate link alice    # a link that adds a passkey to this account
```

Then remove the lost passkey from your account page: this also closes the sessions it opened.

## The terminal

```bash
docker compose exec server neo
```

`neo --server` from another machine does not work with this mode yet.

## What the agent can do

Its commands and files are in the `tools` container: another account, another network, none of neo's data or keys. By default its commands reach **no network**. To allow a few hosts, in `.env`:

```bash
NEO_TOOLS_NETWORK=allowlist
NEO_TOOLS_ARGS=--network-allow @registries --network-allow github.com
```

Then `docker compose up -d`. `@registries` stands for the package registries ([details](../administration/network-and-packages.md)).

| Compared with the [Linux server](vps-linux.md) | docker compose |
|---|---|
| Each command isolated, with its limits | the same |
| Commands on a server without cgroup v2 | refused; files still work |
| Memory of the agent's commands | 2 GB in all, `NEO_TOOLS_MEMORY` to change it |
| One account per agent, commands as root, folders of the server | not available |
| MCP servers run by neo (`npx`, `uvx`) | not available; those reached by an address work |
| Webhooks received, Teams, `/v1` for other programs | not available: everything asks for a passkey |

The `tools` container starts with a wide right, `SYS_ADMIN`, needed to isolate each command. It drops it before starting anything of the agent's. It is never `privileged`. Details: [threat model](../fr/contributing/security/threat-model-passkeys.md) (in French).

## Changing the settings

- **In the web interface**, *Settings*, or with `docker compose exec server neo config set …`.
- **Other keys** (Anthropic, GitHub…): one `NAME=value` per line in a file named `server.env`, next to `compose.yaml`, then `docker compose up -d`.
- **The domain**: changing it makes every passkey useless, since they are tied to the name. Change `.env`, run `docker compose up -d`, then create a link for each person with `neo-gate link`.

## Updating

```bash
docker compose pull && docker compose up -d --wait
```

Nobody has to sign in again. To stay on a given version, write it in `.env`: `NEO_IMAGE=ghcr.io/nikkoakstd/neo:X.Y.Z`.

## Backing up

Two things to keep, **both secret**: neo's data, and the accounts.

```bash
docker compose exec server neo backup -o /data/neo.tar.gz --with-secrets
docker compose cp server:/data/neo.tar.gz . && docker compose exec server rm /data/neo.tar.gz
docker compose stop gate
docker compose cp gate:/var/lib/neo-gate gate-accounts
docker compose start gate
```

The accounts only hold public keys: nobody can sign in with them. Restoring neo's data: [recovery](../recovery.md).

## Uninstalling

`docker compose down` stops neo and keeps everything. `docker compose down -v` **also deletes the conversations, the keys and the accounts**.

## When something is wrong

| What you see | What to do |
|---|---|
| The browser warns about the certificate | the domain does not point to this server yet, or port 80 is closed: `docker compose logs https` |
| “neo answers at … only” | you came by the IP address or another name: use the one of `NEO_DOMAIN` |
| `NEO_GATE_ORIGIN=…` in the logs of `gate` | `NEO_DOMAIN` must be a name in lowercase, without `https://` or a path |
| “This passkey is not accepted here” | it was removed, or made for another domain: ask for a new link |
| “neo is starting, or stopped” | `docker compose logs server` |
| `neo-gate` prints no link | the first account exists: `docker compose exec gate neo-gate people` |
