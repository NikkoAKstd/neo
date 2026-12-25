# Installing neo on Kubernetes, with SSO sign-in

**Who it is for**: you have a Kubernetes cluster and your users sign in with the company directory: **Okta, Entra ID, Keycloak, Google Workspace**, or any provider compatible with OIDC (*OpenID Connect*, the single sign-on standard).

An HTTPS `Ingress` leads to `oauth2-proxy`, a program that handles sign-in and runs in the same pod as neo. Only that program can reach the server.

> **Good to know.** The image has been built and run, and the deployment files validated against the Kubernetes 1.30 schemas. This deployment has **never run on a real cluster**: watch the first sign-in closely. To try the SSO path on your own machine first: [local test bench](../../deploy/local-sso/README.md) (in French).

## What you need

- A Kubernetes cluster, `kubectl`, an Ingress controller and a certificate for your domain name.
- An image registry you can publish to, and Docker with BuildKit to build the image.
- The right to register an application with your identity provider.
- An API key for the model.

This deployment installs the server **alone**: conversations, memory, Kanban, rooms, scheduled tasks, remote MCP servers, web interface. The agent's tools (files, commands, code) are added [as an option](kubernetes-options.md#enabling-the-tools), because they need elevated rights on the cluster.

## Installing

1. **Register the application** with the identity provider: type "web application", "authorization code" flow, *confidential* client. The redirect address is `https://<host>/oauth2/callback`, where `<host>` is the Ingress name. Write down the client ID and secret, and the *issuer* address.

2. **Choose the image.** Each release publishes `ghcr.io/nikkoakstd/neo:X.Y.Z` (amd64 and arm64): use it as is. To run your own changes, build and publish it from the repository instead:

   ```bash
   scripts/docker-build.sh --push --tag registry.example.com/neo:X.Y.Z
   ```

3. **Prepare the files** (git ignores them):

   ```bash
   cd deploy/kubernetes/ingress
   cp llm.env.example llm.env                  # the model key
   cp sso.env.example sso.env                  # the provider: see the recipes below
   cp sso-secret.env.example sso-secret.env    # client secret and cookie secret
   ```

   The command that generates the cookie secret is in `sso-secret.env.example`. The variable name in `llm.env` must match `llm.api_key_env` in `config.seed.yaml`.

4. **Edit `config.seed.yaml`**: `auth.allowed_logins` takes e-mail addresses, or `*@example.com` for a whole domain. An empty list refuses everyone. Adjust `llm:` too. Leave `identity_header: x-forwarded-email` as it is.

5. **Edit `ingress.yaml`**: the host name (in two places), `ingressClassName` and the certificate (Secret `neo-tls`, or the cert-manager annotation). The nginx annotations extend the timeouts for the chat's WebSocket; with another controller, set the equivalent.

6. **Set your image** in `kustomization.yaml`, section `images:`. If the cluster has no default storage, add `storageClassName` in `deploy/kubernetes/base/storage.yaml`.

7. **Deploy**, from the root of the repository:

   ```bash
   kubectl apply -k deploy/kubernetes/ingress
   ```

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

**Okta** (`default` or custom authorization server; OIDC "Web" application):

```
OAUTH2_PROXY_PROVIDER=oidc
OAUTH2_PROXY_OIDC_ISSUER_URL=https://<org>.okta.com/oauth2/default
OAUTH2_PROXY_CLIENT_ID=<client id>
OAUTH2_PROXY_REDIRECT_URL=https://<host>/oauth2/callback
OAUTH2_PROXY_EMAIL_DOMAINS=example.com
# Groups (optional): add the "groups" claim to the authorization server, then
# OAUTH2_PROXY_SCOPE=openid email profile groups
# OAUTH2_PROXY_ALLOWED_GROUPS=neo
```

**Microsoft Entra ID** (app registration, "Web" platform, client secret):

```
OAUTH2_PROXY_PROVIDER=oidc
OAUTH2_PROXY_OIDC_ISSUER_URL=https://login.microsoftonline.com/<tenant id>/v2.0
OAUTH2_PROXY_CLIENT_ID=<application (client) id>
OAUTH2_PROXY_REDIRECT_URL=https://<host>/oauth2/callback
OAUTH2_PROXY_EMAIL_DOMAINS=example.com
# The "email" claim is not always present: add it (Token configuration > optional
# claim `email`) or read the user name instead:
# OAUTH2_PROXY_OIDC_EMAIL_CLAIM=preferred_username
# Groups: the group's object ID, OAUTH2_PROXY_ALLOWED_GROUPS=<object id>
```

**Keycloak** (OpenID Connect client, "Client authentication" on, valid redirect URI):

```
OAUTH2_PROXY_PROVIDER=keycloak-oidc
OAUTH2_PROXY_OIDC_ISSUER_URL=https://<keycloak>/realms/<realm>
OAUTH2_PROXY_CLIENT_ID=<client id>
OAUTH2_PROXY_REDIRECT_URL=https://<host>/oauth2/callback
OAUTH2_PROXY_EMAIL_DOMAINS=example.com
# Groups: a "Group Membership" mapper in the client, then OAUTH2_PROXY_ALLOWED_GROUPS=/neo
```

**Google Workspace, Authentik, Auth0, Dex…**: `OAUTH2_PROXY_PROVIDER=oidc` and the provider's `issuer` (`https://accounts.google.com` for Google, with `OAUTH2_PROXY_EMAIL_DOMAINS=<your domain>`). GitHub: `OAUTH2_PROXY_PROVIDER=github`. Every oauth2-proxy option is set this way, as `OAUTH2_PROXY_<OPTION>` (see its documentation).

## Opening routes beyond the sign-in page

Some calls do not come from a browser: they prove their right to neo, not to the SSO. You then need to tell `oauth2-proxy` to let them through, with `OAUTH2_PROXY_SKIP_AUTH_ROUTES` in `sso.env`. Use **a single line** for everything you open, separated by commas:

| For | Add |
|---|---|
| The terminal, `neo --server` | `POST=^/auth/native/token$,POST=^/api/auth/ws-ticket$,GET=^/api/ws$,GET=^/api/model/options$,POST=^/api/chat/image-upload$` |
| Another agent, [`neo mcp serve --server`](../mcp-serve.md), on top of the terminal's line | `GET=^/api/sessions(/search\|/[A-Za-z0-9_-]+/messages)?$,GET=^/api/files/read$,GET=^/api/projects(/[A-Za-z0-9_-]+/documents)?$,GET=^/api/plugins/kanban/(board\|tasks/[A-Za-z0-9_-]+)$` |
| [Inbound webhooks](../webhooks.md) | `POST=^/api/hooks/` |
| [SCIM provisioning](../enterprise.md) | `^/scim/` |

(In this table, copy `\|` as `|`.) Open nothing else, and keep `OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`: without it, a request going through these routes could claim any identity it likes.

### Opening the terminal: `neo --server`

Put the line from the table in `sso.env`, then apply again (`kubectl apply -k deploy/kubernetes/ingress`). Nothing changes on the identity provider's side: Okta, Entra ID, Keycloak and the others see the same application and the same redirect address.

Each person then runs, on their own machine:

```bash
neo --server https://<host>
```

Their browser opens on the company's sign-in page, then tells them to go back to the terminal. The following commands ask for nothing for 12 hours. Details: [remote server](../cli.md#remote-server--neo---server).

**What this changes**: on these five routes, neo no longer sees the SSO cookie but a token it issued itself after a successful sign-in. A person removed from the directory therefore keeps access until their token ends, 12 hours at most; it cannot be extended without going through the SSO again. To cut access right away: [SCIM provisioning](../enterprise.md), or disable the person in neo.

## What to protect

- **The proxy is the only door.** The server trusts `X-Forwarded-Email` because the connection comes from the pod's loopback. So do not add to the pod **any other container** you do not control, do not enable `hostNetwork`, and do not publish any Service to a port other than `http` (4180, oauth2-proxy). The server receives nothing else: it only listens on `127.0.0.1`.
- **The cookie secret** (`OAUTH2_PROXY_COOKIE_SECRET`) and the client secret never leave the Kubernetes Secret.
- **How long a sign-in lasts**: `OAUTH2_PROXY_COOKIE_EXPIRE` (12 h by default here); after that, the person goes through the identity provider again. Removing someone from the directory cuts their access when the cookie expires; to cut it right away, also remove them from `auth.allowed_logins` (read again at restart) and restart.
- A `NetworkPolicy` that only admits the Ingress controller, on port 4180, is a good second barrier.

## Changing the configuration later

`config.seed.yaml` is only copied on the **first** start. After that, the file on the volume, `/data/config.yaml`, is the one that counts. See [Changing the configuration](kubernetes-options.md#changing-the-configuration).

## Updating

1. Back up the `neo-data` volume (see [Backing up](kubernetes-options.md#backing-up)).
2. Choose the new version (or build and publish your own image).
3. Change `newTag` in `kustomization.yaml`, then `kubectl apply -k deploy/kubernetes/ingress`.

The database is converted at startup if needed.

## Rolling back

Put the old `newTag` back and apply again. **Limit**: an older version refuses a database already converted by a newer one; you then need to restore the volume too.

## Uninstalling

```bash
kubectl delete -k deploy/kubernetes/ingress
```

**This command deletes the `neo` namespace and its volume, so all your data.** To keep it, delete only the rest: `kubectl -n neo delete deployment,service,ingress neo`. Also remove the application from the identity provider.

## Next steps

- [Options shared by the Kubernetes modes](kubernetes-options.md): agent tools, local MCP servers, high availability, LiteLLM proxy.
- [Enterprise mode](../enterprise.md): separate conversations, roles, SCIM, audit.
- [Configuring models and budgets](../config.md).
