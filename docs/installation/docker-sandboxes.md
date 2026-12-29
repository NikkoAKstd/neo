# Installing neo in Docker Sandboxes (Mac, Windows, Linux)

**Who it is for**: you want neo on your own machine, with the web interface, the terminal, your editor **and** the agent's isolated tools. On a Mac, it is the only way to get those tools: they need a Linux kernel.

[Docker Sandboxes](https://docs.docker.com/sandboxes/) (`sbx`) runs an agent in a small virtual machine, with its own file system and a firewall held by your machine.

> **Good to know.** The kit runs with `sbx` on a Mac. Not every point has been checked there: see [what has been tried](#what-has-been-tried-and-what-has-not).

```
 your Mac                                           "neo" sandbox (microVM)
 browser      http://localhost:4180  ── port ──▶    sign-in page :4180 ─▶ server 127.0.0.1:9119
 terminal     sbx exec -it neo neo  ───────────▶    the CLI, same sessions as the web interface
 Zed          sbx exec -i neo neo acp  ────────▶    the CLI, ACP protocol
 OpenRouter key (Docker keychain)  ──── proxy ─▶    neo only sees a substitute
 ~/my-project  ◀────── same folder, same path ──▶   "project" root of the tools
```

## What you need

- [`sbx`](https://docs.docker.com/sandboxes-cli/install/) 0.47 or later. On a Mac: `brew trust docker/tap && brew install docker/tap/sbx`, then `sbx login`.
- An OpenRouter key.

Nothing to clone or compile: each stable release publishes the kit, ready to run, for Apple Silicon and Intel ([`ghcr.io/nikkoakstd/neo-sandbox`](https://github.com/nikkoakstd/neo/pkgs/container/neo-sandbox)). To run a neo you have changed: [building the kit yourself](#building-the-kit-yourself).

## Installing

1. **Allow the source of the kit**, once. `sbx` only takes kits from Docker Hub until you add another source:

   ```bash
   sbx settings set kit.allowedSources '["docker.io/","ghcr.io/nikkoakstd/"]'
   ```

   This value replaces the whole list: if you have already allowed other sources (`sbx settings get kit.allowedSources`), keep them in it.

2. **Give your keys to Docker.** They stay on your machine; neo only sees a substitute:

   ```bash
   sbx secret set openrouter
   sbx secret set github            # optional: Code mode on GitHub (GitLab is not planned in this kit)
   ```

3. **Start the sandbox** with your project's folder:

   ```bash
   sbx run -d --pull always --name neo --publish 4180:4180 ghcr.io/nikkoakstd/neo-sandbox:latest ~/my-project
   ```

   `sbx` shows what the kit asks for and waits for your approval: the keys, the reachable hosts, the volume, and an elevated right **inside the virtual machine** (`privileged`). That right is used to isolate each of the agent's commands; if you refuse it, everything works except commands.

4. **Create the password** of the web page, shown only once:

   ```bash
   sbx exec -u root neo neo-sandbox password
   ```

   The browser then keeps you signed in for a year. Alone on your machine? You can also [do without a password](#without-a-password).

The folder given in step 3 is shared **with write access**. Give a project, not your home folder. There is only one folder per sandbox; to change it, `sbx rm neo`, then the same command with the other folder.

## Checking that it works

1. `sbx exec -u root neo neo-sandbox status` shows the three services running.
2. Open <http://localhost:4180>, enter the password (if there is one) and send a message.
3. Ask the agent to run `id`: an approval card appears, then the result.

## Without a password

For a single user, on their own machine:

```bash
sbx exec -u root neo neo-sandbox password --off
```

<http://localhost:4180> then opens straight away. The choice is kept in the volume. To go back: `neo-sandbox password`, which creates a new password.

What you give up:

- **Any program on your machine can drive neo**, and so read and change your project. This includes containers that reach it through `host.docker.internal`. Another account on the same computer too.
- **Keep the port published on your machine only** (`--publish 4180:4180`, as above). Never publish it on your network: whoever reaches the port gets in.
- Websites open in your browser stay out: the page only answers to `localhost`, `127.0.0.1` or `[::1]`, and refuses a request coming from another site. The agent's commands cannot reach it either.

To serve neo under a name, behind a proxy or an Ingress, use [a single sign-on](#a-real-name-and-an-sso-ingress): without a password, any other name is refused. This mode has not yet been tried with `sbx`.

## Using it

**Browser**: <http://localhost:4180>. The port is only open on your machine.

**Terminal**: `sbx exec -it neo neo`, or `sbx exec -it neo neo -q "…"`. The options are those of [the CLI](../cli.md#options-neo-and-neo-chat).

**Zed**: in `settings.json` (`agent: open settings`, then External Agents, Add Custom Agent):

```json
{
  "agent_servers": {
    "Neo": {
      "type": "custom",
      "command": "/opt/homebrew/bin/sbx",
      "args": ["exec", "-i", "neo", "neo", "acp"]
    }
  }
}
```

In Zed, open the folder you gave to `sbx run`: it has the same path on both sides, so the agent works on the files you see. What is supported and what is not: [`docs/editors.md`](../editors.md).

This is not a Zed extension, on purpose: Zed [dropped agent extensions](https://zed.dev/docs/extensions/agent-servers.html) in version 1.5.0, in favor of the [ACP registry](https://agentclientprotocol.com/registry). neo is not published there yet (the entry is ready, see [`docs/editors.md`](../editors.md#acp-registry)).

## Updating

Neither `neo update` nor the web interface can update a sandbox: the web interface announces a new version and says so. On your machine, remove the sandbox and start it again from the latest kit:

```bash
sbx rm neo
sbx run -d --pull always --name neo --publish 4180:4180 ghcr.io/nikkoakstd/neo-sandbox:latest ~/my-project
```

- **Keep the same name**, `neo`: the volume, and so your conversations and settings, is picked up again.
- **Keep `sbx rm neo`**: with the name of an existing sandbox, `sbx run` restarts it as it is.
- **Keep `--pull always`**: without it, `sbx` can reuse the `latest` it has already downloaded.

## Rolling back

There is no dedicated command. Make a backup before updating:

```bash
sbx exec -u root neo neo backup -o /tmp/neo.tar.gz --with-secrets
sbx exec -u root neo cat /tmp/neo.tar.gz > neo.tar.gz      # contains your keys
```

Then, to go back, repeat the update steps with the number of the old version instead of `latest`: `ghcr.io/nikkoakstd/neo-sandbox:X.Y.Z`. The published kits start at 1.15.0. An older version refuses a database already converted: you then need to start from an empty volume and restore the backup.

## Uninstalling

```bash
sbx rm neo
sbx volume ls --sandbox neo      # what remains: your conversations and settings
```

Your project, on your machine, is not touched. The remaining volume is deleted with the `sbx volume` commands (see their help). Also remove the keys given in step 2.

## A real name and an SSO (Ingress)

On your own machine alone, the published port is enough: you do not need an Ingress. To serve neo under a name, over HTTPS, with your identity provider's sign-in, the sign-in page switches from the password to OIDC, with the same variables as the [Kubernetes + SSO installation](kubernetes-sso.md#recipes-per-provider-ssoenv):

```bash
curl -fsSL https://raw.githubusercontent.com/nikkoakstd/neo/main/deploy/docker-sandbox/sso.env.example -o sso.env     # fill it in
sbx exec -i -u root neo neo-sandbox sso you@example.com < sso.env
```

Only the addresses given as arguments are let in. The HTTPS proxy (Ingress, Caddy, `tailscale serve`…) runs on your machine and targets `http://127.0.0.1:4180`. If it is the Ingress of Docker Desktop's Kubernetes, it reaches the machine through `host.docker.internal`:

```yaml
apiVersion: v1
kind: Service
metadata: { name: neo }
spec: { type: ExternalName, externalName: host.docker.internal, ports: [{ port: 4180 }] }
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: neo
  annotations: { nginx.ingress.kubernetes.io/proxy-read-timeout: "3600", nginx.ingress.kubernetes.io/proxy-body-size: 64m }
spec:
  ingressClassName: nginx
  tls: [{ hosts: [neo.example.com], secretName: neo-tls }]
  rules:
    - host: neo.example.com
      http: { paths: [{ path: /, pathType: Prefix, backend: { service: { name: neo, port: { number: 4180 } } } }] }
```

Also allow the identity provider's host: `sbx policy allow network login.example.com`.

## Network

There are two filters, and both must agree:

- **Docker's**, for the whole sandbox: `sbx policy ls`, `sbx policy allow network HOST`. A web search, another model provider or an MCP server need their host here;
- **neo's**, for the agent's commands only: `sbx exec -u root neo neo-sandbox network HOST`. To start with: the npm, PyPI and crates.io registries, and `github.com`. The commands never reach the neo server, which trusts the identity given by the sign-in page.

Docker's proxy decrypts the requests where it inserts a key, and then presents its own certificate. neo accepts it because it reads the system's certificate authorities, in addition to the ones it ships with (since version 0.61.0).

## Where things are

| What | Where | `sbx stop` | `sbx rm`, then same name |
|---|---|---|---|
| Sessions, settings, vault, password | volume `/var/lib/neo` | kept | kept |
| Your project | your Mac | kept | kept |
| Private spaces of sessions without a project, packages installed by hand | the sandbox's disk | kept | lost |

The vault key is created on the first start and stored in the same volume, readable by the server only: encryption protects a backup of the database, not a copy of the whole volume. `sbx volume ls --sandbox neo` lists what remains after a removal.

Three accounts share the sandbox: the server, the agent's commands, and you (`agent`). The commands read neither the server's data nor its environment. When their account is not allowed to write in your project, they take `agent`'s: your files keep their permissions, but a command can then change `agent`'s home folder in the sandbox (`/home/agent`, empty at first). Do not keep anything secret there.

## If something goes wrong

```bash
sbx exec -u root neo neo-sandbox status      # the three services, and the sign-in mode
sbx exec -u root neo neo-sandbox logs        # their logs
sbx policy log neo                           # what Docker's firewall refused
```

- **The agent has no shell**: `neo-sandbox logs` mentions cgroup. The `privileged` right was refused; create the sandbox again.
- **A command is killed for lack of memory**: the agent's commands share three quarters of the sandbox's memory, and one command gets half of that share. [Choose the limits yourself](../administration/isolated-tools.md#more-memory-for-the-commands), or give the sandbox more memory.
- **Zed cannot find `sbx`**: give its full path (`which sbx`).

## Building the kit yourself

For a neo you have changed, or a version without a published kit (a release candidate `X.Y.Z-rc.N`, or anything before 1.15.0). You need Docker Desktop and a copy of the repository; neo is compiled for your machine, which takes a while the first time:

```bash
git clone https://github.com/nikkoakstd/neo && cd neo
scripts/docker-sandbox.sh        # result: dist/docker-sandbox/neo
sbx run -d --name neo --publish 4180:4180 ./dist/docker-sandbox/neo ~/my-project
```

The rest does not change; step 1 of the installation is not needed. To update: `git pull`, `scripts/docker-sandbox.sh`, `sbx rm neo`, then the same `sbx run`.

If the build runs out of memory (`rustc` killed, on an 8 GB machine): `scripts/docker-sandbox.sh -- --build-arg CARGO_BUILD_JOBS=1`.

## Coming from Hermes-rust

Before version 1.0, the kit and the sandbox were called `hermes`, and the volume `/var/lib/hermes`. The new kit creates a `neo` sandbox with an empty volume: copy a backup and the vault key into it, then keep the old sandbox until you have checked everything.

```bash
# in the old one
sbx exec -u root hermes hermes backup -o /tmp/carry.tar.gz --with-secrets
sbx exec -u root hermes cat /tmp/carry.tar.gz > carry.tar.gz
sbx exec -u root hermes cat /var/lib/hermes/keys/vault.key > vault.key

# in the new one (created as above)
sbx exec -i -u root neo sh -c 'cat > /var/lib/neo/keys/vault.key' < vault.key
sbx exec -i -u root neo sh -c 'cat > /tmp/carry.tar.gz' < carry.tar.gz
sbx exec -u root neo neo restore /tmp/carry.tar.gz --force
sbx exec -u root neo neo-sandbox restart
rm carry.tar.gz vault.key          # these two files contain your keys
```

The web page's password has to be created again (`neo-sandbox password`), as do the SSO sign-in and the hosts added with `neo-sandbox network`. In Zed, the command becomes `sbx exec -i neo neo acp`. This procedure has not been tried with `sbx`.

## What has been tried, and what has not

The kit was built with Docker's builder (`docker/sandbox-kit:3`, which validates `neo.yaml`), then its file system was run in an x86-64 Linux virtual machine with the rights and cgroups of a privileged container: services, password sign-in in a real browser, CLI, `neo acp`, confined commands, writing in a shared project.

**It has since run with `sbx` on a Mac, and works.** These points have not been checked one by one there: the key inserted by Docker's proxy, the `privileged` right and cgroups in the microVM, write permissions on the shared folder, and Zed. `neo-sandbox status` and `logs` say where to look.

The mode without a password was tried outside `sbx` only. Of the published kit, what was checked is the image: public, for both architectures. Sign-in through an identity provider was only followed up to the redirection to it.

## Next steps

- [Configuring models and budgets](../config.md)
- [The web interface](../web.md), [the command line](../cli.md), [editors](../editors.md)
- [Troubleshooting](../troubleshooting.md)
