# Installing neo on Kubernetes, with SSO sign-in

**Who it is for**: you have a Kubernetes cluster and your users sign in with the company directory: **Okta, Entra ID, Keycloak, Google Workspace**, or any provider compatible with OIDC (*OpenID Connect*, the single sign-on standard).

An HTTPS `Ingress` leads to `oauth2-proxy`, a program that handles sign-in and runs in the same pod as neo. Only that program can reach the server.

> **Good to know.** This page was followed step by step on a single-node [K3s](https://k3s.io) cluster (Kubernetes 1.37, Traefik, Dex as the identity provider): installation, sign-in, refusals, upgrade and rollback. Your Ingress and your provider may behave differently: watch the first sign-in closely. To try the SSO path on your own machine first: [local test bench](../../deploy/local-sso/README.md) (in French).

## What you need

- A Kubernetes cluster (1.30 or later), `kubectl`, [Helm](https://helm.sh) 3, an Ingress controller and a certificate for your domain name.
- The right to register an application with your identity provider.
- An API key for the model.

This deployment installs the server **alone**: conversations, memory, Kanban, rooms, scheduled tasks, remote MCP servers, web interface. The agent's tools (files, commands, code) are added [as an option](kubernetes-tools.md), because they need elevated rights on the cluster.

## Installing

1. **Register the application** with the identity provider: type "web application", "authorization code" flow, *confidential* client. The redirect address is `https://<host>/oauth2/callback`, where `<host>` is the Ingress name. Write down the client ID and secret, and the *issuer* address.

2. **Create the namespace and the secrets**:

   ```bash
   kubectl create namespace neo
   kubectl label namespace neo pod-security.kubernetes.io/enforce=restricted
   kubectl -n neo create secret generic neo-llm --from-literal=OPEN_ROUTER_KEY=sk-or-...
   kubectl -n neo create secret generic neo-sso \
     --from-literal=OAUTH2_PROXY_CLIENT_SECRET=... \
     --from-literal=OAUTH2_PROXY_COOKIE_SECRET="$(python3 -c 'import os,base64;print(base64.urlsafe_b64encode(os.urandom(32)).decode())')"
   ```

3. **Write your settings**, `values.yaml`:

   ```yaml
   variant: ingress
   allowedLogins: ["*@example.com"]   # e-mail addresses, or a whole domain
   llm:
     baseUrl: https://openrouter.ai/api/v1
     model: openai/gpt-4o-mini
     apiKeyEnv: OPEN_ROUTER_KEY
   secrets:
     llm: { existingSecret: neo-llm }
     sso: { existingSecret: neo-sso }
   ingress:
     host: neo.example.com
     className: nginx
     tlsSecretName: neo-tls
     # annotations: { cert-manager.io/cluster-issuer: letsencrypt }
   sso:
     env:
       OAUTH2_PROXY_OIDC_ISSUER_URL: https://example.okta.com/oauth2/default
       OAUTH2_PROXY_CLIENT_ID: <client id>
       OAUTH2_PROXY_EMAIL_DOMAINS: example.com
   ```

   The chart writes the redirect address from `ingress.host`, and the server's `identity_header`. The default annotations extend the nginx timeouts for the chat's WebSocket; with another controller, set the equivalent.

4. **Install**:

   ```bash
   helm install neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml
   ```

   From a clone of the repository, replace the address and `--version` with `deploy/helm/neo`.

### Two locks

A person has to pass both:

- `OAUTH2_PROXY_EMAIL_DOMAINS` (and `OAUTH2_PROXY_ALLOWED_GROUPS`) decides who can **sign in**;
- `auth.allowed_logins` decides who is **let in** by neo.

## Checking that it works

```bash
kubectl -n neo rollout status deploy/neo
kubectl -n neo logs deploy/neo -c neo            # "listening on 127.0.0.1:9119", then
                                                 # auth: identity from the header "x-forwarded-email"
kubectl -n neo logs deploy/neo -c oauth2-proxy
```

Open the Ingress address: you go through the company's sign-in page, then come back to neo.

"Access denied" after a successful sign-in: the e-mail address is not in `auth.allowed_logins`.

## Recipes per provider (`sso.env`)

These are keys of `sso.env` in `values.yaml`; the chart writes the redirect address itself.

**Okta** (`default` or custom authorization server; OIDC "Web" application):

```yaml
OAUTH2_PROXY_PROVIDER: oidc
OAUTH2_PROXY_OIDC_ISSUER_URL: https://<org>.okta.com/oauth2/default
OAUTH2_PROXY_CLIENT_ID: <client id>
OAUTH2_PROXY_EMAIL_DOMAINS: example.com
# Groups (optional): add the "groups" claim to the authorization server, then
# OAUTH2_PROXY_SCOPE: openid email profile groups
# OAUTH2_PROXY_ALLOWED_GROUPS: neo
```

**Microsoft Entra ID** (app registration, "Web" platform, client secret):

```yaml
OAUTH2_PROXY_PROVIDER: oidc
OAUTH2_PROXY_OIDC_ISSUER_URL: https://login.microsoftonline.com/<tenant id>/v2.0
OAUTH2_PROXY_CLIENT_ID: <application (client) id>
OAUTH2_PROXY_EMAIL_DOMAINS: example.com
# The "email" claim is not always present: add it (Token configuration > optional
# claim `email`) or read the user name instead:
# OAUTH2_PROXY_OIDC_EMAIL_CLAIM: preferred_username
# Groups: the group's object ID, OAUTH2_PROXY_ALLOWED_GROUPS=<object id>
```

**Keycloak** (OpenID Connect client, "Client authentication" on, valid redirect URI):

```yaml
OAUTH2_PROXY_PROVIDER: keycloak-oidc
OAUTH2_PROXY_OIDC_ISSUER_URL: https://<keycloak>/realms/<realm>
OAUTH2_PROXY_CLIENT_ID: <client id>
OAUTH2_PROXY_EMAIL_DOMAINS: example.com
# Groups: a "Group Membership" mapper in the client, then OAUTH2_PROXY_ALLOWED_GROUPS=/neo
```

**Google Workspace, Authentik, Auth0, Dex…**: `OAUTH2_PROXY_PROVIDER=oidc` and the provider's `issuer` (`https://accounts.google.com` for Google, with `OAUTH2_PROXY_EMAIL_DOMAINS=<your domain>`). GitHub: `OAUTH2_PROXY_PROVIDER=github`. Every oauth2-proxy option is set this way, under `sso.env`, as `OAUTH2_PROXY_<OPTION>` (see its documentation).

## Opening routes beyond the sign-in page

Some calls do not come from a browser: they prove their right to neo, not to the SSO. You then need to tell `oauth2-proxy` to let them through, with `OAUTH2_PROXY_SKIP_AUTH_ROUTES` under `sso.env` in `values.yaml`. Use **a single line** for everything you open, separated by commas:

| For | Add |
|---|---|
| The terminal, `neo --server` | `POST=^/auth/native/token$,POST=^/api/auth/ws-ticket$,GET=^/api/ws$,GET=^/api/model/options$,POST=^/api/chat/image-upload$` |
| Another agent, [`neo mcp serve --server`](../mcp-serve.md), on top of the terminal's line | `GET=^/api/sessions(/search\|/[A-Za-z0-9_-]+/messages)?$,GET=^/api/files/read$,GET=^/api/projects(/[A-Za-z0-9_-]+/documents)?$,GET=^/api/plugins/kanban/(board\|tasks/[A-Za-z0-9_-]+)$` |
| [Inbound webhooks](../webhooks.md) | `POST=^/api/hooks/` |
| [SCIM provisioning](../enterprise.md) | `^/scim/` |
| [Microsoft Teams](../chat.md#connecting-teams) ([private network](kubernetes-private.md)) | `POST=^/api/chat/teams$` |

(In this table, copy `\|` as `|`.) Open nothing else, and keep `OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`: without it, a request going through these routes could claim any identity it likes.

### Opening the terminal: `neo --server`

Put the line from the table under `sso.env` in `values.yaml`, then apply it (`helm upgrade neo oci://ghcr.io/nikkoakstd/charts/neo --version X.Y.Z -n neo -f values.yaml`). Nothing changes on the identity provider's side: Okta, Entra ID, Keycloak and the others see the same application and the same redirect address.

Each person then runs, on their own machine:

```bash
neo --server https://<host>
```

Their browser opens on the company's sign-in page, then tells them to go back to the terminal. The following commands ask for nothing for 12 hours. Details: [remote server](../cli/remote.md).

**What this changes**: on these five routes, neo no longer sees the SSO cookie but a token it issued itself after a successful sign-in. A person removed from the directory therefore keeps access until their token ends, 12 hours at most; it cannot be extended without going through the SSO again. To cut access right away: [SCIM provisioning](../enterprise.md), or disable the person in neo.

## What to protect

- **The proxy is the only door.** The server trusts `X-Forwarded-Email` because the connection comes from the pod's loopback. So do not add to the pod **any other container** you do not control, do not enable `hostNetwork`, and do not publish any Service to a port other than `http` (4180, oauth2-proxy). The server receives nothing else: it only listens on `127.0.0.1`.
- **The cookie secret** (`OAUTH2_PROXY_COOKIE_SECRET`) and the client secret never leave the Kubernetes Secret.
- **How long a sign-in lasts**: `OAUTH2_PROXY_COOKIE_EXPIRE` (12 h by default here); after that, the person goes through the identity provider again. Removing someone from the directory cuts their access when the cookie expires; to cut it right away, also remove them from `auth.allowed_logins` (read again at restart) and restart.
- A `NetworkPolicy` that only admits the Ingress controller, on port 4180, is a good second barrier.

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

The volume, so your data, is **kept**; `kubectl delete namespace neo` removes it too. Also remove the application from the identity provider.

## Next steps

- [Options shared by the Kubernetes modes](kubernetes-options.md): agent tools, local MCP servers, high availability, LiteLLM proxy.
- [Enterprise mode](../enterprise.md): separate conversations, roles, SCIM, audit.
- [Configuring models and budgets](../config.md).
