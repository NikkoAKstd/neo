# Installing neo on Kubernetes, reached through Tailscale

**Who it is for**: you have a Kubernetes cluster, and the people who will use neo are in your Tailscale network (*tailnet*). Nothing is exposed outside that network: no Service, no Ingress.

If your users sign in with the company directory instead: [Kubernetes + SSO](kubernetes-sso.md).

> **Good to know.** The image has been built and run, and the deployment files validated against the Kubernetes 1.30 schemas. This deployment has **never run on a real cluster**. Try it outside production first.

## What you need

- A Kubernetes cluster, `kubectl`, and an image registry you can publish to.
- Docker with BuildKit, to build the image.
- A **reusable** Tailscale auth key, preferably with a tag (`tag:…`) so that the device belongs to nobody. HTTPS must be enabled in the tailnet.
- An API key for the model.

This deployment installs the server **alone**: conversations, memory, Kanban, rooms, scheduled tasks, remote MCP servers, web interface. The agent's tools (files, commands, code) are added [as an option](kubernetes-options.md#enabling-the-tools), because they need elevated rights on the cluster.

## Installing

1. **Choose the image.** Each release publishes `ghcr.io/nikkoakstd/neo:X.Y.Z` (amd64 and arm64): use it as is. To run your own changes, build and publish it from the repository instead:

   ```bash
   scripts/docker-build.sh --push --tag registry.example.com/neo:X.Y.Z
   ```

2. **Prepare the secrets.** These files stay with you, git ignores them:

   ```bash
   cd deploy/kubernetes/tailscale
   cp llm.env.example llm.env                # the model key
   cp tailscale.env.example tailscale.env    # the Tailscale key
   ```

   The variable name in `llm.env` must match `llm.api_key_env` in `config.seed.yaml` (`OPEN_ROUTER_KEY` by default).

3. **Edit `config.seed.yaml`**: put the authorized Tailscale logins in `auth.allowed_logins`. An empty list refuses everyone. Adjust `llm:` too (model and address).

4. **Set your image** in `kustomization.yaml`, section `images:` (`newName: ghcr.io/nikkoakstd/neo`, or yours, and `newTag`).

5. **Storage**: if the cluster has no default class, add `storageClassName` in `deploy/kubernetes/base/storage.yaml` and `tailscale/storage.yaml`.

6. **Deploy**, from the root of the repository:

   ```bash
   kubectl apply -k deploy/kubernetes/tailscale
   ```

## Checking that it works

```bash
kubectl -n neo rollout status deploy/neo
kubectl -n neo logs deploy/neo -c neo          # "listening on 127.0.0.1:9119"
kubectl -n neo logs deploy/neo -c tailscale
```

The `neo` device appears in your tailnet. Open `https://neo.<tailnet>.ts.net` and send a message.

"Access denied": your login is not in `auth.allowed_logins`.

## Changing the configuration later

`config.seed.yaml` is only copied on the **first** start. After that, the file on the volume, `/data/config.yaml`, is the one that counts. See [Changing the configuration](kubernetes-options.md#changing-the-configuration).

## Updating

1. Back up the `neo-data` volume (see [Backing up](kubernetes-options.md#backing-up)).
2. Choose the new version (or build and publish your own image).
3. Change `newTag` in `kustomization.yaml`, then `kubectl apply -k deploy/kubernetes/tailscale`.

The database is converted at startup if needed.

## Rolling back

Put the old `newTag` back and apply again. **Limit**: an older version refuses a database already converted by a newer one; you then need to restore the volume too.

## Uninstalling

```bash
kubectl delete -k deploy/kubernetes/tailscale
```

**This command deletes the `neo` namespace and its volumes, so all your data.** To keep it, delete only the deployment: `kubectl -n neo delete deployment neo`. Then remove the `neo` device in the Tailscale console.

## Next steps

- [Options shared by the Kubernetes modes](kubernetes-options.md): agent tools, local MCP servers, high availability, LiteLLM proxy.
- [Configuring models and budgets](../config.md).
- [Discovering the web interface](../web.md).
