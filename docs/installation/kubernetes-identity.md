# Pod identity, without stored secrets

In a company cloud, a client secret or a database password kept in a file works until someone renews it, and a leaked one works just as long. With the identity of the pod, neo keeps none: Kubernetes writes a token valid for one hour, renews it, and the cloud exchanges it for its own tokens. The Helm chart gives that token to the `neo` container only: the agent's tools, the MCP servers and the engines never see it.

> **What was tried.** The chart's rendering (`scripts/test-helm-chart.sh`), a real PostgreSQL server with a mock identity provider, and oauth2-proxy with the settings below. It has **not** been tried on a real Azure or Google Cloud tenant. The cloud commands come from the providers' documentation.

Start from [Kubernetes and SSO](kubernetes-sso.md) and, for the database, [High availability](../high-availability.md).

## What can do without a secret

| What | Without a secret |
|---|---|
| Models (Azure OpenAI, a gateway behind your identity provider) | yes, `oauth.grant: client_assertion` |
| Microsoft Teams | yes |
| PostgreSQL (Azure Database for PostgreSQL, Cloud SQL) | yes, `neo_identity` in the URL |
| Sign-in (oauth2-proxy with Entra ID) | yes; the cookie secret stays |
| Slack, GitHub, OpenRouter and other API keys | no: keep them in the vault |
| Amazon RDS and Bedrock | no: they need AWS request signing |

## Azure, from start to finish

**1. The cluster** must publish an OIDC issuer:

```bash
az aks update -g <group> -n <cluster> --enable-oidc-issuer
ISSUER=$(az aks show -g <group> -n <cluster> --query oidcIssuerProfile.issuerUrl -o tsv)
```

**2. The identity.** A user-assigned managed identity (or an app registration), trusted for the pod's account:

```bash
az identity create -g <group> -n neo
az identity federated-credential create -g <group> --identity-name neo --name neo-pod \
  --issuer "$ISSUER" --audiences api://AzureADTokenExchange \
  --subject system:serviceaccount:<namespace>:neo-identity
```

With `tools.mode: agents` the pod's account is `neo-agents`: use it in the subject.

**3. The chart:**

```yaml
identity:
  enabled: true
  clientId: <client id of the identity>
  tenantId: <tenant id>
```

The chart sets `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_AUTHORITY_HOST` and `AZURE_FEDERATED_TOKEN_FILE` in the `neo` container, as Azure's own libraries expect them.

**4. Models.** Give the identity its role on the resource (for Azure OpenAI: *Cognitive Services OpenAI User*), then in `config.yaml`:

```yaml
providers:
  azure:
    base_url: https://<resource>.openai.azure.com/openai/v1
    oauth:
      grant: client_assertion
      token_url: https://login.microsoftonline.com/<tenant id>/oauth2/v2.0/token
      client_id: <client id of the identity>
      scope: https://cognitiveservices.azure.com/.default
      assertion_file: /var/run/secrets/neo-identity/token
```

**5. Teams.** Add the same federated credential (issuer, subject, audience) to the app registration of the bot, then remove `TEAMS_APP_SECRET`. neo uses the pod's identity, with the bot's `app_id`, whenever there is no secret. Tokens issued by a Kubernetes cluster are documented by Microsoft for single-tenant bots.

**6. PostgreSQL.** Turn on Microsoft Entra authentication on the server, then, connected as its Entra administrator, to the `postgres` database:

```sql
select * from pgaadauth_create_principal('neo', false, false);  -- the name of the managed identity
```

Give it the database, then put a URL **without a password** in the Secret of `postgresHa`:

```text
postgres://neo@<server>.postgres.database.azure.com:5432/neo?sslmode=require&neo_identity=azure
```

A token is asked for each time a connection opens, so a reconnection or a failover after the first token expired works. A token only travels over TLS, whatever `sslmode` says (except to this very machine).

**7. Sign-in.** Add the federated credential to the app registration of the sign-in too, then:

```yaml
sso:
  env:
    OAUTH2_PROXY_PROVIDER: entra-id
    OAUTH2_PROXY_OIDC_ISSUER_URL: https://login.microsoftonline.com/<tenant id>/v2.0
    OAUTH2_PROXY_CLIENT_ID: <client id of the sign-in app>
    OAUTH2_PROXY_ENTRA_ID_FEDERATED_TOKEN_AUTH: "true"
secrets:
  sso:
    cookieSecret: <32 random bytes>   # no clientSecret
```

The sign-in proxy reads the same token file and shows it for its own `OAUTH2_PROXY_CLIENT_ID`: the sign-in app can be another one than the managed identity, it only needs the federated credential. The token is then in two containers, `neo` and `oauth2-proxy`.

## Google Cloud SQL

With Workload Identity on GKE, the metadata server gives the token: no projected file, only an annotated account.

```yaml
identity:
  enabled: true
  annotations:
    iam.gke.io/gcp-service-account: neo@<project>.iam.gserviceaccount.com
```

Create the IAM database user for that service account and use `neo_identity=google`; the user is the account without `.gserviceaccount.com`:

```text
postgres://neo%40<project>.iam@<private IP>:5432/neo?sslmode=require&neo_identity=google
```

## Check

`neo doctor` asks for a token and names the identity that is refused, without showing any token. The server's log says the same when a connection fails.
