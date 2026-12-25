# Kubernetes: how it works, and options

This page completes the two Kubernetes installation modes: [access through Tailscale](kubernetes-tailscale.md) and [SSO sign-in](kubernetes-sso.md). Start with one of them.

| I want to… | Section |
|---|---|
| understand what runs in the pod | [How it fits together](#how-it-fits-together) |
| change a setting, back up, restart, use the CLI | [Day to day](#day-to-day) |
| go through a LiteLLM proxy | [LiteLLM proxy](#models-behind-a-litellm-proxy) |
| give the agent files and commands | [Enabling the tools](#enabling-the-tools) |
| run local MCP servers | [stdio MCP servers](#stdio-mcp-servers) |
| use Claude Code or Codex as the engine | [External harnesses](#external-harnesses-claude-code-codex) |
| not depend on a single pod | [High availability](#high-availability-postgresql) |
| carry over a Hermes-rust installation | [Coming from Hermes-rust](#coming-from-hermes-rust) |

The deployment uses [kustomize](https://kustomize.io), built into `kubectl`. `deploy/kubernetes/base` is the common part and cannot be applied alone; the options are *components* in `deploy/kubernetes/components`.

> None of these options has run on a real cluster. Each section says what has been checked.

## How it fits together

The server only listens on the pod's local address (`127.0.0.1:9119`). It only trusts a person's identity if the request comes from there, with the header set by the neighboring container: `tailscale` or `oauth2-proxy`.

```
 Tailscale                                         Ingress + SSO
 tailnet (HTTPS)                                   browser ─▶ Ingress (HTTPS) ─▶ Service :80
      │                                                                           │
 ┌────┴──── pod ──────────────────────┐            ┌───────────────────────── pod ┴────────────────┐
 │ tailscale ─▶ 127.0.0.1:9119 ◀ neo  │            │ oauth2-proxy :4180 ─▶ 127.0.0.1:9119 ◀ neo    │
 │ (`serve`)   Tailscale header       │            │ (OIDC, cookie) X-Forwarded-Email              │
 └────────────────────────────────────┘            └───────────────────────────────────────────────┘
```

- **Tailscale**: `tailscale serve` sets `Tailscale-User-Login`. Never enable Tailscale Funnel.
- **Ingress + SSO**: `oauth2-proxy` signs the person in with the identity provider (OIDC, encrypted cookie), then forwards the requests to the server with the e-mail in `X-Forwarded-Email`, after **removing** any value the client might have sent (`OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`, set in the manifest; do not turn it off). The server reads it because `auth.identity_header: x-forwarded-email` is set in its configuration.
- The data (`config.yaml`, SQLite database, memories, encrypted vault) is in **a single volume**, mounted on `/data`. Only one pod runs at a time: SQLite allows a single writer.
- The health probes run `curl` inside the container, because the cluster cannot reach the pod's local address.

### The image

`scripts/docker-build.sh --push --tag <registry>/neo:X.Y.Z`, or `docker build -t <registry>/neo:X.Y.Z .` then `docker push`.

- BuildKit is required (`cargo` and `npm` caches). The first build compiles the whole project: allow a good ten minutes, much less afterwards thanks to the cache.
- Three stages: the interface (`node:20`), the binaries (`rust:1.94.1`, the version in `rust-toolchain.toml`, `--locked`), then `debian:bookworm-slim` with `ca-certificates`, `curl` and `git`. The user is `10001` (not root), the data is in `/data` (`NEO_HOME`), the interface in `/usr/local/share/neo/web`.
- Another architecture: `scripts/docker-build.sh -- --platform linux/arm64` (slow outside a native machine).
- Each release publishes `ghcr.io/nikkoakstd/neo:X.Y.Z` for amd64 and arm64; `latest` is the last stable version (see `.github/workflows/docker.yml`).

## Day to day

### Changing the configuration

The simplest way: the settings in the web interface, written to `/data/config.yaml`. By hand, copy the file, edit it, send it back, then restart:

```bash
POD=$(kubectl -n neo get pod -o name | head -n1 | cut -d/ -f2)
kubectl -n neo cp "$POD:/data/config.yaml" config.yaml -c neo
kubectl -n neo cp config.yaml "$POD:/data/config.yaml" -c neo
```

### Restarting

The **Restart the server** button (*Settings › System*). The pod stays in place, the container is started again. Do this after adding a model.

### Using the CLI

```bash
kubectl -n neo exec -it deploy/neo -c neo -- neo
```

### Backing up

Take a snapshot of the `neo-data` volume with your storage provider, or copy `/data` with `kubectl cp`.

### Resources and network

- Request: 0.1 core and 128 MiB. Limit: 512 MiB of memory for the server, which refuses new turns at around 300 MiB.
- The server must reach your model provider; `tailscale`, Tailscale's servers; `oauth2-proxy`, your identity provider. An egress `NetworkPolicy` must let them through.

## Models behind a LiteLLM proxy

If your models go through your company's LiteLLM proxy, declare it in `config.seed.yaml` (the commented `providers:` block, ready to use) with a **virtual key** (`api_key_env`) or, behind an SSO, a **token from your identity provider** obtained through the OAuth "client credentials" flow (`oauth:`): the server requests it, renews it by itself and never shows it. In both cases the secret goes into `llm.env` (`LITELLM_API_KEY` or `LITELLM_CLIENT_SECRET`). The pod must be able to reach the proxy and the identity provider's token endpoint (an egress `NetworkPolicy` must let them through). Details and recipes for Okta, Entra ID and Keycloak: [config.md](../config.md), section `providers`.

## Enabling the tools

Without tools, the agent can only talk. To give it the shell, files, `execute_code` and `web_fetch`, add the `deploy/kubernetes/components/tools` **component** to the variant you chose:

1. in `tailscale/kustomization.yaml` or `ingress/kustomization.yaml`, uncomment `components: [../components/tools]`;
2. in `config.seed.yaml`, uncomment the `tools:` block (`enabled: true`, `socket: /run/neo/tools.sock`). On a volume that is **already initialized**, the ConfigMap is no longer read: add this block to the volume's `config.yaml` (`kubectl -n neo exec -it deploy/neo -c neo -- sh -c 'cat >> /data/config.yaml'`) or from the web interface, then restart;
3. `kubectl apply -k deploy/kubernetes/<variant>`. The image must be the one of this version: it ships `neo-toolrunner`, `python3` and the `neo-tools-entrypoint` script.

The pod then gets a second container, `tools`. The agent's commands run **there**, never in the server's container:

```
 neo container (uid 10001)                       tools container (uid 10002, no capability at all)
 /data, model keys, configuration         ───▶     neo-toolrunner + the agent's commands
 server 127.0.0.1:9119                   socket    workspaces in an emptyDir (2 Gi), /tmp (512 Mi)
                                  /run/neo/tools.sock
```

**Why this is not the same level of confinement as on a VPS.** The guarantees given by systemd are rebuilt one by one, but the `tools` container pays a price that the default mode does not:

| What the VPS does | Here |
|---|---|
| The socket is only open to the server (`.socket` unit) | The daemon checks the uid of each peer (`SO_PEERCRED`, option `--peer-uid 10001`): the commands (uid 10002) and any other container in the pod are refused, even if the file's permissions would let them through. Without this, a command could call the tools **without going through the server's checks** |
| One cgroup v2 per command (memory, processes, CPU), delegated by `Delegate=yes` | The runtime mounts `/sys/fs/cgroup` read-only: the entrypoint remounts it writable, hands it to uid 10002, then drops all its capabilities (`setpriv`, emptied bounding set, `no_new_privs`) |
| An empty network namespace per call | Same, and **mandatory**: the commands share the pod's loopback, and so the server (which trusts the identity the proxy passes to it). The commands' network is therefore `deny` (no access) or `allowlist` (`args: [--network-allow, api.example.com:443]` on the container), never `open`. If the node refuses the namespace, the call is refused, not run without isolation |
| No secret and no `/data` visible to the commands | A separate container: no `/data`, no `neo-llm` Secret, no service account token (disabled) |

The `tools` container therefore needs:

- the namespace set to **`pod-security.kubernetes.io/enforce: privileged`** (the component sets it): `CAP_SYS_ADMIN` during the first milliseconds, `seccompProfile`/`appArmorProfile` set to `Unconfined`, `allowPrivilegeEscalation: true`. Keep this for a dedicated namespace;
- nodes on **cgroup v2** (the default since Kubernetes 1.25 on recent distributions) whose kernel allows unprivileged user namespaces. Ubuntu 24.04 restricts them through AppArmor (`kernel.apparmor_restrict_unprivileged_userns`): set it to 0 on those nodes, otherwise `shell_exec` is refused ("fail closed");
- a runtime that does not hide them (gVisor and Kata do not work as they are: no delegated cgroup).

**Checking.** `kubectl -n neo logs deploy/neo -c tools` should only show warnings about what the node does not offer: "cgroup v2 is not mounted" or "shell_exec and execute_code are disabled" means that the confinement could not be set up and that **commands are refused** (file tools are still served). Then ask the agent to run `id`: `uid=10002`, no network.

**Current limits.** The workspaces are in an `emptyDir`: they disappear with the pod (the agent's repository on `/data` stays). The daemon serves a single agent profile, without the VPS's dedicated daemons per profile. **stdio** MCP servers are covered in the next section. Like the rest of this folder, **nothing in this chapter has run on a real cluster**: only the peer uid check (integration test and a try on a real socket), the validation of the manifests against the schemas, and the entrypoint's syntax have been exercised. Remounting the cgroup, creating the namespaces and Pod Security admission are to be checked on your cluster before you trust it with anything.

## stdio MCP servers

**HTTP** MCP servers (`url:` in `mcp_servers`) work without anything more: the server calls them itself. A **stdio** server is a local program that the MCP daemon (`neo-toolrunner --mcp`) starts and watches. The `deploy/kubernetes/components/mcp` component adds this daemon to the pod, **with or without** the `tools` component:

1. in the variant you chose, uncomment `components: [../components/mcp]`;
2. in `config.seed.yaml` (or the volume's `config.yaml`, if the first start is behind you), uncomment `mcp:` (`enabled: true`, `socket: /run/neo-mcp/mcp.sock`) and declare your servers in `mcp_servers:`;
3. a server's secrets are referenced as `${NAME}` and provided like the model keys: a `NAME=value` line in `llm.env` (the `neo-llm` Secret);
4. `kubectl apply -k deploy/kubernetes/<variant>`.

```
 neo container (uid 10001)                       mcp container (uid 10003, no capability at all)
 resolves ${NAME}, asks for the starts    ───▶     neo-toolrunner --mcp: one sub-cgroup per server
                                  /run/neo-mcp/mcp.sock                 the MCP servers (stdio)
 initContainer net-guard (NET_ADMIN, once): firewall rules of the pod aimed at uid 10003
```

The MCP daemon is a **separate** container from the tools, under another uid: its memory holds the secrets of each started server, and the agent's commands must not be able to read it. Its guarantees are those of the VPS, rebuilt as for the tools (peer uid check on the socket, delegated cgroup then dropped capabilities), plus one thing the systemd unit did with `IPAddressDeny=`: **the network guard**. MCP servers need the Internet (their APIs), but share the pod's network with the server, which trusts the identity its neighboring proxy gives it: without a guard, an MCP server could reach `127.0.0.1:9119` and pass for any user, or reach the cluster's API, the other services and the provider's metadata. The `net-guard` initContainer therefore sets `iptables` rules once on uid 10003: loopback, `0.0.0.0`, private networks (10/8, 172.16/12, 192.168/16, CGNAT, link-local including `169.254.169.254`) and their IPv6 equivalents are refused; the Internet and the pod's DNS resolvers stay open. If the rules cannot be set (kernel without `iptables`, `NET_ADMIN` refused), **the pod stays in `Init`**: never an MCP server without a guard. This is not egress filtering by destination: to allow only certain hosts, add an egress `NetworkPolicy`.

**The servers' commands.** The image ships `node`, `npm`, `npx`, `uv`, `uvx` and `python3` (versions: build arguments `NODE_VERSION` and `UV_VERSION`), and the component starts the daemon with `--allow-launchers`: a server is declared as is, for example `command: npx` + `args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]`, or `command: uvx` + `args: ["mcp-server-fetch"]`. Add `allow_launchers: true` to the `mcp:` block of `config.yaml` (the server enforces the rule too). These launchers download the package at each start of the pod (caches in a 512 Mi `emptyDir`): the daemon only needs outbound access to the registry, and a server whose version you want to pin is written `package@1.2.3`. A server that needs something else (Go, Java…) calls for a derived image (`FROM` yours).

**Same requirements as the tools**: a `privileged` namespace (set by the component), nodes on cgroup v2; and also a kernel that provides `iptables` (nf_tables or legacy) and the `NET_ADMIN` right for the initContainer. **Checking**: `kubectl -n neo logs deploy/neo -c mcp` must not say "no MCP server can start (mcp_cgroup_failed)"; `-c net-guard` (an initContainer, `--previous` is not needed) shows the two "net-guard: …" lines. Same caveat as above: the guard and the uid check were really run (rules set in a throwaway network namespace, connections refused for uid 10003 and accepted for 10001), but not the MCP daemon in a container.

## External harnesses (Claude Code, Codex...)

Without anything more, an external harness is started by the server, under its uid, and only an administrator can use it. The `deploy/kubernetes/components/engine` component adds the `neo-toolrunner --engine` daemon to the pod in **its own container with its own uid (10004)**, distinct from the server (10001), the tools daemon (10002) and the MCP daemon (10003), with their volumes, their sub-cgroup per turn and a network guard (`net-guard-engine`, initContainer: no pod loopback, no private networks, no provider metadata; the Internet stays open):

1. in the variant you chose, uncomment `components: [../components/engine]`;
2. in `config.yaml`, add `engines: {sandbox: true, socket: /run/neo-engine/engine.sock}` (and `allow_operators: true` for operators);
3. **pin the CLI's version**: the `engine-cli` initContainer runs `npm install -g` on `ENGINE_NPM_PACKAGES` (default `@anthropic-ai/claude-code`, without a number: each start of the pod takes the latest published one); replace it with `@anthropic-ai/claude-code@X.Y.Z`;
4. to give a harness a folder, add `--root name:rw:/path` to the `args` of the `engine` container and mount it writable for uid 10004; without a root, a harness only has one private space per session.

Like `tools` and `mcp`, the container starts as root with `CAP_SYS_ADMIN` to delegate the cgroup, then drops everything: the namespace becomes `privileged`. **Not checked on a cluster** (see [the harnesses' threat model](../fr/contributing/security/threat-model-engine.md), in French).

## High availability (PostgreSQL)

By default the deployment runs with **a single pod** (`replicas: 1`, `Recreate` strategy): SQLite has only one writer. The `deploy/kubernetes/components/postgres-ha` component moves the database to PostgreSQL and runs **two pods**, one active and one standby that takes over within seconds:

1. create the `neo-postgres` Secret (key `url`: `postgres://…?sslmode=require`, template in `secret.example.yaml`);
2. add `database: {url_env: NEO_DATABASE_URL}` to `config.seed.yaml` (or to the volume's `config.yaml`);
3. in the variant you chose, add `../components/postgres-ha` to `components:`, then `kubectl apply -k`.

The data volume becomes **ReadWriteMany** (NFS, EFS, Azure Files… StorageClass), the probes follow the pod's role (only the active one is ready) and a `PodDisruptionBudget` keeps one pod during maintenance. Prefer the Ingress variant. An existing installation is copied with `neo db copy-to-postgres`. Details, failover times and limits: [`high-availability.md`](../high-availability.md).

## Coming from Hermes-rust

Before version 1.0, the manifests created the `hermes-rust` namespace and the `hermes-data` and `hermes-tailscale-state` volumes. A volume cannot change namespace: the `from-hermes` component keeps the old namespace and its volumes, and only renames the rest.

1. **Back up** the `hermes-data` volume (a snapshot, or `kubectl cp` of `/data`).
2. In your variant's `kustomization.yaml`:

   ```yaml
   namespace: hermes-rust
   components:
     - ../components/from-hermes
   ```

   Carry over your image and your other components. `llm.env`, `tailscale.env` and `sso.env` do not change: the `HERMES_*` names are still read.
3. **Delete the old deployment**, without the volumes, then apply:

   ```bash
   kubectl -n hermes-rust delete deployment hermes-rust
   kubectl -n hermes-rust delete ingress,service hermes-rust --ignore-not-found   # Ingress mode
   kubectl apply -k deploy/kubernetes/tailscale     # or ingress
   kubectl -n hermes-rust logs deploy/neo -c neo    # "renamed from hermes: … hermes.db is now … neo.db"
   ```

Never delete the `hermes-rust` namespace: its volumes would go with it. In Tailscale mode, the device takes the name `neo`, and so a new address, `https://neo.…ts.net`; to keep the old one, leave `TS_HOSTNAME: hermes-rust` in `tailscale/deployment-patch.yaml`.

The resulting manifests were checked with `kustomize build`; the move has not been played on a real cluster.
