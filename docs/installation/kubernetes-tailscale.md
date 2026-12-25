# Installing neo on Kubernetes, reached through Tailscale

**Who it is for**: you have a Kubernetes cluster, and the people who will use neo are in your Tailscale network (*tailnet*). Nothing is exposed outside that network: no Service, no Ingress.

If your users sign in with the company directory instead: [Kubernetes + SSO](kubernetes-sso.md).

> **Good to know.** The image has been built and run, and the Helm chart validated against the Kubernetes 1.30 schemas. This deployment has **never run on a real cluster**. Try it outside production first.

## What you need

- A Kubernetes cluster (1.30 or later), `kubectl` and [Helm](https://helm.sh) 3.
- A **reusable** Tailscale auth key, preferably with a tag (`tag:…`) so that the device belongs to nobody. HTTPS must be enabled in the tailnet.
- An API key for the model.

This deployment installs the server **alone**: conversations, memory, Kanban, rooms, scheduled tasks, remote MCP servers, web interface. The agent's tools (files, commands, code) are added [as an option](kubernetes-options.md#enabling-the-tools), because they need elevated rights on the cluster.

## Installing

Each stable release publishes the chart, which uses the image of the same version.

1. **Create the namespace and the secrets**:

   ```bash
   kubectl create namespace neo
   kubectl label namespace neo pod-security.kubernetes.io/enforce=restricted
   kubectl -n neo create secret generic neo-llm --from-literal=OPEN_ROUTER_KEY=sk-or-...
   kubectl -n neo create secret generic neo-tailscale --from-literal=TS_AUTHKEY=tskey-auth-...
   ```

2. **Write your settings**, `values.yaml`:

   ```yaml
   variant: tailscale
   allowedLogins: [you@example.com]   # Tailscale logins; an empty list is refused
   llm:
     baseUrl: https://openrouter.ai/api/v1
     model: openai/gpt-4o-mini
     apiKeyEnv: OPEN_ROUTER_KEY
   secrets:
     llm: { existingSecret: neo-llm }
     tailscale: { existingSecret: neo-tailscale }
   # storage: { className: my-class }   # if the cluster has no default storage class
   ```

3. **Install**:

   ```bash
   helm install neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml
   ```

   From a clone of the repository, replace the address and `--version` with `deploy/helm/neo` (image `latest`, or `--set image.tag=…`).

## Checking that it works

```bash
kubectl -n neo rollout status deploy/neo
kubectl -n neo logs deploy/neo -c neo          # "listening on 127.0.0.1:9119"
kubectl -n neo logs deploy/neo -c tailscale
```

The `neo` device appears in your tailnet. Open `https://neo.<tailnet>.ts.net` and send a message.

"Access denied": your login is not in `auth.allowed_logins`.

## Changing the configuration later

The chart only seeds `config.yaml` on the **first** start. After that, the file on the volume, `/data/config.yaml`, is the one that counts. See [Changing the configuration](kubernetes-options.md#changing-the-configuration).

## Updating

1. Back up the `neo-data` volume (see [Backing up](kubernetes-options.md#backing-up)).
2. `helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`

The database is converted at startup if needed.

## Rolling back

`helm rollback neo -n neo`. **Limit**: an older version refuses a database already converted by a newer one; you then need to restore the volume too.

## Uninstalling

```bash
helm uninstall neo -n neo
```

The volumes, so your data, are **kept**. `kubectl delete namespace neo` removes them too. Then remove the `neo` device in the Tailscale console.

## Next steps

- [Options shared by the Kubernetes modes](kubernetes-options.md): agent tools, local MCP servers, high availability, LiteLLM proxy.
- [Configuring models and budgets](../config.md).
- [Discovering the web interface](../web.md).
