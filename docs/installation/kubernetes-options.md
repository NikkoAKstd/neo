# Kubernetes: how it works, and options

This page completes the two Kubernetes installation modes: [access through Tailscale](kubernetes-tailscale.md) and [SSO sign-in](kubernetes-sso.md). Start with one of them.

| I want to… | Section |
|---|---|
| understand what runs in the pod | [How it fits together](#how-it-fits-together) |
| change a setting, back up, restart, use the CLI | [Day to day](#day-to-day) |
| go through a LiteLLM proxy | [LiteLLM proxy](#models-behind-a-litellm-proxy) |
| give the agent files and commands | [Enabling the tools](#enabling-the-tools) |
| run the commands in other pods, one per profile or per subagent | [Other pods](kubernetes-tools-pods.md) |
| run local MCP servers | [stdio MCP servers](#stdio-mcp-servers) |
| use Claude Code or Codex as the engine | [External harnesses](#external-harnesses-claude-code-codex) |
| not depend on a single pod | [High availability](#high-availability-postgresql) |

The deployment is a [Helm](https://helm.sh) chart, `deploy/helm/neo`, published with each stable release as `oci://ghcr.io/nikkoakstd/charts/neo`. Its settings are listed in [`values.yaml`](../../deploy/helm/neo/values.yaml); one installation per namespace.

> These options were tried on a single-node [K3s](https://k3s.io) cluster (Kubernetes 1.37), except for one thing: that node had no usable cgroup v2, so the confinement of commands was not. The commands of the `tools` container are tried elsewhere, [at each version](../contributing/real-conditions.md). Each section says what has been checked.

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
- **Ingress + SSO**: `oauth2-proxy` signs the person in with the identity provider (OIDC, encrypted cookie), then forwards the requests to the server with the e-mail in `X-Forwarded-Email`, after **removing** any value the client might have sent (`OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`, set by the chart). The server reads it because `auth.identity_header: x-forwarded-email` is set in its configuration.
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

Take a snapshot of the `neo-data` volume with your storage provider, or copy `/data` with `kubectl cp`. With the tools, the agent's files are on another volume, `neo-tools-work` ([the agent's files](#the-agents-files)).

### Resources and network

- Request: 0.1 core and 128 MiB. Limit: 512 MiB of memory for the server, which refuses new turns at around 300 MiB.
- The server must reach your model provider; `tailscale`, Tailscale's servers; `oauth2-proxy`, your identity provider. An egress `NetworkPolicy` must let them through.

## Models behind a LiteLLM proxy

If your models go through your company's LiteLLM proxy, declare it in `config.yaml` (the `providers:` block; to seed it at installation, pass your whole file with `--set-file config=config.yaml`) with a **virtual key** (`api_key_env`) or, behind an SSO, a **token from your identity provider** obtained through the OAuth "client credentials" flow (`oauth:`): the server requests it, renews it by itself and never shows it. In both cases the secret goes into the models' Secret (`neo-llm`) (`LITELLM_API_KEY` or `LITELLM_CLIENT_SECRET`). The pod must be able to reach the proxy and the identity provider's token endpoint (an egress `NetworkPolicy` must let them through). Details and recipes for Okta, Entra ID and Keycloak: [config.md](../config.md), section `providers`.

## Enabling the tools

Without tools, the agent can only talk. To give it the shell, files, `execute_code` and `web_fetch`, set in `values.yaml`:

```yaml
tools:
  enabled: true
```

then allow privileged pods in the namespace (`kubectl label namespace neo pod-security.kubernetes.io/enforce=privileged --overwrite`) and apply: `helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`. On a volume that is **already initialized**, `config.yaml` is no longer seeded: add `tools: {enabled: true, socket: /run/neo/tools.sock}` to it, from the web interface or with `kubectl exec`, then restart.

The commands share 1 GiB of memory by default. To install or build projects, add `resources: {requests: {cpu: 100m, memory: 512Mi}, limits: {memory: 4Gi}}` under `tools`: [more memory for the commands](../administration/isolated-tools.md#more-memory-for-the-commands).

The pod then gets a second container, `tools`. The agent's commands run **there**, never in the server's container:

```
 neo container (uid 10001)                       tools container (uid 10002, no capability at all)
 /data, model keys, configuration         ───▶     neo-toolrunner + the agent's commands
 server 127.0.0.1:9119                   socket    workspaces on their volume (10 Gi), /tmp (512 Mi)
                                  /run/neo/tools.sock
```

**Why this is not the same level of confinement as on a VPS.** The guarantees given by systemd are rebuilt one by one, but the `tools` container pays a price that the default mode does not:

| What the VPS does | Here |
|---|---|
| The socket is only open to the server (`.socket` unit) | The daemon checks the uid of each peer (`SO_PEERCRED`, option `--peer-uid 10001`): the commands (uid 10002) and any other container in the pod are refused, even if the file's permissions would let them through. Without this, a command could call the tools **without going through the server's checks** |
| One cgroup v2 per command (memory, processes, CPU), delegated by `Delegate=yes` | The runtime mounts `/sys/fs/cgroup` read-only: the entrypoint remounts it writable, hands it to uid 10002, then drops all its capabilities (`setpriv`, emptied bounding set, `no_new_privs`) |
| An empty network namespace per call | Same, and **mandatory**: the commands share the pod's loopback, and so the server (which trusts the identity the proxy passes to it). The commands' network is therefore `deny` (no access) or `allowlist` (`tools.network: {mode: allowlist, allow: [api.example.com:443]}`), never `open`. If the node refuses the namespace, the call is refused, not run without isolation |
| No secret and no `/data` visible to the commands | A separate container: no `/data`, no `neo-llm` Secret, no service account token (disabled) |

The `tools` container therefore needs:

- the namespace set to **`pod-security.kubernetes.io/enforce: privileged`** (you set it, see above): `CAP_SYS_ADMIN` during the first milliseconds, `seccompProfile`/`appArmorProfile` set to `Unconfined`, `allowPrivilegeEscalation: true`. Keep this for a dedicated namespace;
- nodes on **cgroup v2** (the default since Kubernetes 1.25 on recent distributions) whose kernel allows unprivileged user namespaces. Ubuntu 24.04 restricts them through AppArmor (`kernel.apparmor_restrict_unprivileged_userns`): set it to 0 on those nodes, otherwise `shell_exec` is refused ("fail closed");
- a runtime that does not hide them (gVisor and Kata do not work as they are: no delegated cgroup).

**Checking.** `kubectl -n neo logs deploy/neo -c tools` should only show warnings about what the node does not offer: "cgroup v2 is not mounted" or "shell_exec and execute_code are disabled" means that the confinement could not be set up and that **commands are refused** (file tools are still served). Then ask the agent to run `id`: `uid=65534(nobody)`, no network: the command runs in its own user namespace, where its real uid (10002) has no name.

**Current limits.** In this pod, one daemon serves all the profiles; [`tools.mode`](kubernetes-tools-pods.md) gives each its own pod, or takes the commands out of neo's pod. **stdio** MCP servers are covered in the next section. **Tried on K3s**: the agent's files kept in a new pod, after an upgrade and after `helm uninstall`, the container starting and dropping its rights, the file tools from a conversation, `/data` out of reach, admission by Pod Security, and commands being refused on a node without cgroup v2. **Tried [at each version](../contributing/real-conditions.md)** in a throwaway cluster (kind, on Ubuntu): an approved command, in its cgroup and without network. A cluster can still refuse it: check yours with the `id` test above. Up to version 1.19.0, commands could stay refused after a start of the pod ("Device or resource busy" in the logs of `tools`): delete the pod, the next one starts again.

### The agent's files

The agent's files and projects are on their own volume, `neo-tools-work` (10 Gi): they stay when the pod is replaced, on an upgrade for example, and after `helm uninstall`. To choose its size, in `values.yaml`:

```yaml
tools:
  enabled: true
  workspace:
    size: 30Gi            # Mi, Gi or Ti
    # className: fast     # otherwise storage.className, then the cluster's default class
    # existingClaim: ...  # a volume you already have
    # persistent: false   # a temporary folder, emptied with the pod
```

- **The size is also the quota of the file tools**, for each profile. A command can write more: it is then the volume that stops it, if your storage enforces sizes. The default storage of K3s (`local-path`) does **not**: a project can fill the node's disk. Watch it with `kubectl -n neo exec deploy/neo -c tools -- df -h /var/lib/neo-tools`.
- **Choose the size at installation.** Enlarging later needs a storage class that allows it (`allowVolumeExpansion`); otherwise `helm upgrade` is refused. `local-path` does not allow it; since it enforces no size either, add `existingClaim: neo-tools-work` next to the new `size`: the volume and its files stay, only the quota changes.
- **Upgrading from 1.21.1 or earlier**: these files were in a temporary folder of 2 Gi. Push or copy what matters before the first upgrade, the volume starts empty.
- **Backup**: this volume is not in the archives of `neo backup`. Take a snapshot of it, or push the projects to Git.
- **With two pods** ([high availability](#high-availability-postgresql)), the folder stays temporary unless you name a **ReadWriteMany** storage class or volume here (`className` or `existingClaim`).

## stdio MCP servers

**HTTP** MCP servers (`url:` in `mcp_servers`) work without anything more: the server calls them itself. A **stdio** server is a local program that the MCP daemon (`neo-toolrunner --mcp`) starts and watches. `mcp.enabled: true` adds this daemon to the pod, **with or without** the tools:

1. set `mcp: {enabled: true}` in `values.yaml`, allow privileged pods in the namespace, and apply (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`);
2. declare your servers in `mcp_servers:` of `config.yaml` (and, if the first start is behind you, the block `mcp: {enabled: true, socket: /run/neo-mcp/mcp.sock, allow_launchers: true}`);
3. a server's secrets are referenced as `${NAME}` and provided like the model keys: a `NAME` key in the `neo-llm` Secret.

```
 neo container (uid 10001)                       mcp container (uid 10003, no capability at all)
 resolves ${NAME}, asks for the starts    ───▶     neo-toolrunner --mcp: one sub-cgroup per server
                                  /run/neo-mcp/mcp.sock                 the MCP servers (stdio)
 initContainer net-guard (NET_ADMIN, once): firewall rules of the pod aimed at uid 10003
```

The MCP daemon is a **separate** container from the tools, under another uid: its memory holds the secrets of each started server, and the agent's commands must not be able to read it. Its guarantees are those of the VPS, rebuilt as for the tools (peer uid check on the socket, delegated cgroup then dropped capabilities), plus one thing the systemd unit did with `IPAddressDeny=`: **the network guard**. MCP servers need the Internet (their APIs), but share the pod's network with the server, which trusts the identity its neighboring proxy gives it: without a guard, an MCP server could reach `127.0.0.1:9119` and pass for any user, or reach the cluster's API, the other services and the provider's metadata. The `net-guard` initContainer therefore sets `iptables` rules once on uid 10003: loopback, `0.0.0.0`, private networks (10/8, 172.16/12, 192.168/16, CGNAT, link-local including `169.254.169.254`) and their IPv6 equivalents are refused; the Internet and the pod's DNS resolvers stay open. If the rules cannot be set (kernel without `iptables`, `NET_ADMIN` refused), **the pod stays in `Init`**: never an MCP server without a guard. This is not egress filtering by destination: to allow only certain hosts, add an egress `NetworkPolicy`.

**The servers' commands.** The image ships `node`, `npm`, `npx`, `uv`, `uvx` and `python3` (versions: build arguments `NODE_VERSION` and `UV_VERSION`), and the chart starts the daemon with `--allow-launchers`: a server is declared as is, for example `command: npx` + `args: ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]`, or `command: uvx` + `args: ["mcp-server-fetch"]`. Add `allow_launchers: true` to the `mcp:` block of `config.yaml` (the server enforces the rule too). These launchers download the package at each start of the pod (caches in a 512 Mi `emptyDir`): the daemon only needs outbound access to the registry, and a server whose version you want to pin is written `package@1.2.3`. A server that needs something else (Go, Java…) calls for a derived image (`FROM` yours).

**Same requirements as the tools**: a `privileged` namespace (set by you), nodes on cgroup v2; and also a kernel that provides `iptables` (nf_tables or legacy) and the `NET_ADMIN` right for the initContainer. **Checking**: `kubectl -n neo logs deploy/neo -c mcp` must not say "no MCP server can start (mcp_cgroup_failed)"; `-c net-guard` (an initContainer, `--previous` is not needed) shows the two "net-guard: …" lines. **Tried on K3s**: the daemon starting, and the guard (from uid 10003, the server, the proxy, the cluster's services, its API and the provider's metadata are refused). **Not tried**: a stdio server running, for lack of cgroup v2 on that node.

## External harnesses (Claude Code, Codex...)

Without anything more, an external harness is started by the server, under its uid, and only an administrator can use it. `engine.enabled: true` adds the `neo-toolrunner --engine` daemon to the pod in **its own container with its own uid (10004)**, distinct from the server (10001), the tools daemon (10002) and the MCP daemon (10003), with their volumes, their sub-cgroup per turn and a network guard (`net-guard-engine`, initContainer: no pod loopback, no private networks, no provider metadata; the Internet stays open):

1. set `engine: {enabled: true}` in `values.yaml`, allow privileged pods in the namespace, and apply (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`);
2. on an initialized volume, add `engines: {sandbox: true, socket: /run/neo-engine/engine.sock}` to `config.yaml` (and `allow_operators: true` for operators);
3. **pin the CLI's version**: `engine.npmPackages: "@anthropic-ai/claude-code@X.Y.Z"` (without a number, each start of the pod takes the latest published one).

The chart does not offer extra folders for the harnesses: each session only has its private space. Like `tools` and `mcp`, the container starts as root with `CAP_SYS_ADMIN` to delegate the cgroup, then drops everything. **Tried on K3s**: installing the CLI's packages, the guard and the daemon starting; not a harness running, for lack of cgroup v2 on that node (see [the harnesses' threat model](../fr/contributing/security/threat-model-engine.md), in French).

## High availability (PostgreSQL)

By default the deployment runs with **a single pod** (`replicas: 1`, `Recreate` strategy): SQLite has only one writer. `postgresHa.enabled: true` moves the database to PostgreSQL and runs **two pods**, one active and one standby that takes over within seconds:

1. create the `neo-postgres` Secret: `kubectl -n neo create secret generic neo-postgres --from-literal=url='postgres://…?sslmode=require'`;
2. set `postgresHa: {enabled: true}` in `values.yaml`, with a StorageClass that allows **ReadWriteMany** (`storage.className`: NFS, EFS, Azure Files…);
3. `helm install`. **An existing installation** first moves its data to a new volume and to PostgreSQL: [the steps](../high-availability.md#on-kubernetes).

A single pod is ready, the active one: this is normal. An upgrade ends with a handover that you trigger ([upgrading](../high-availability.md#upgrading)). Prefer the Ingress variant. Tried on K3s with PostgreSQL 16: installation, move from SQLite, upgrade, eviction and failover. Details, failover times and limits: [`high-availability.md`](../high-availability.md).
