# Kubernetes: how it works, and options

This page completes the two Kubernetes installation modes: [access through Tailscale](kubernetes-tailscale.md) and [SSO sign-in](kubernetes-sso.md). Start with one of them.

| I want to… | Section |
|---|---|
| understand what runs in the pod | [How it fits together](#how-it-fits-together) |
| change a setting, back up, restart, use the CLI | [Day to day](#day-to-day) |
| go through a LiteLLM proxy | [LiteLLM proxy](#models-behind-a-litellm-proxy) |
| give the agent files and commands | [Enabling the tools](kubernetes-tools.md) |
| run the commands in other pods, one per profile or per subagent | [Other pods](kubernetes-tools-pods.md) |
| run local MCP servers | [stdio MCP servers](kubernetes-mcp.md) |
| use Claude Code or Codex as the engine | [External harnesses](kubernetes-tools.md#external-harnesses-claude-code-codex) |
| not depend on a single pod | [High availability](#high-availability-postgresql) |

The deployment is a [Helm](https://helm.sh) chart, `deploy/helm/neo`, published with each stable release as `oci://ghcr.io/nikkoakstd/charts/neo`. Its settings are listed in [`values.yaml`](../../deploy/helm/neo/values.yaml); one installation per namespace.

> These options were tried on a single-node [K3s](https://k3s.io) cluster (Kubernetes 1.37), except for one thing: that node had no usable cgroup v2, so the confinement of commands was not. The commands of the `tools` container are tried elsewhere, [at each version](../contributing/real-conditions.md). Each section says what has been checked.

<!-- Former anchors: a link to a section that moved lands here. -->
<a id="enabling-the-tools"></a><a id="the-agents-files"></a><a id="external-harnesses-claude-code-codex"></a><a id="stdio-mcp-servers"></a>

- [Enabling the tools](kubernetes-tools.md): commands, the agent's files, external harnesses.
- [Tools in other pods](kubernetes-tools-pods.md): commands run outside neo's pod.
- [stdio MCP servers](kubernetes-mcp.md): in a pod of their own.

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

Take a snapshot of the `neo-data` volume with your storage provider, or copy `/data` with `kubectl cp`. With the tools, the agent's files are on another volume, `neo-tools-work` ([the agent's files](kubernetes-tools.md#the-agents-files)).

### Resources and network

- Request: 0.1 core and 128 MiB. Limit: 512 MiB of memory for the server, which refuses new turns at around 300 MiB.
- The server must reach your model provider; `tailscale`, Tailscale's servers; `oauth2-proxy`, your identity provider. An egress `NetworkPolicy` must let them through.

## Models behind a LiteLLM proxy

If your models go through your company's LiteLLM proxy, declare it in `config.yaml` (the `providers:` block; to seed it at installation, pass your whole file with `--set-file config=config.yaml`) with a **virtual key** (`api_key_env`) or, behind an SSO, a **token from your identity provider** obtained through the OAuth "client credentials" flow (`oauth:`): the server requests it, renews it by itself and never shows it.

In both cases the secret goes into the models' Secret (`neo-llm`) (`LITELLM_API_KEY` or `LITELLM_CLIENT_SECRET`). The pod must be able to reach the proxy and the identity provider's token endpoint (an egress `NetworkPolicy` must let them through).

Details and recipes for Okta, Entra ID and Keycloak: [`providers`](../config/providers.md#providers--model-providers).

## High availability (PostgreSQL)

By default the deployment runs with **a single pod** (`replicas: 1`, `Recreate` strategy): SQLite has only one writer. `postgresHa.enabled: true` moves the database to PostgreSQL and runs **two pods**, one active and one standby that takes over within seconds:

1. create the `neo-postgres` Secret: `kubectl -n neo create secret generic neo-postgres --from-literal=url='postgres://…?sslmode=require'`;
2. set `postgresHa: {enabled: true}` in `values.yaml`, with a StorageClass that allows **ReadWriteMany** (`storage.className`: NFS, EFS, Azure Files…);
3. `helm install`. **An existing installation** first moves its data to a new volume and to PostgreSQL: [the steps](../high-availability.md#on-kubernetes).

A single pod is ready, the active one: this is normal. An upgrade ends with a handover that you trigger ([upgrading](../high-availability.md#upgrading)). Prefer the Ingress variant. Tried on K3s with PostgreSQL 16: installation, move from SQLite, upgrade, eviction and failover. Details, failover times and limits: [`high-availability.md`](../high-availability.md).
