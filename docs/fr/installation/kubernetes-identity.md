# Identité du pod, sans secret gardé

Dans le cloud d'une entreprise, un secret client ou un mot de passe de base gardé dans un fichier marche jusqu'à ce que quelqu'un le renouvelle, et une fuite marche tout aussi longtemps. Avec l'identité du pod, neo n'en garde aucun : Kubernetes écrit un jeton valable une heure, le renouvelle, et le cloud l'échange contre ses propres jetons. Le chart Helm ne donne ce jeton qu'au conteneur `neo` : les outils de l'agent, les serveurs MCP et les moteurs ne le voient jamais.

> **Ce qui a été essayé.** Le rendu du chart (`scripts/test-helm-chart.sh`), un vrai serveur PostgreSQL avec un faux fournisseur d'identité, et oauth2-proxy avec les réglages ci-dessous. Rien n'a été essayé sur un vrai annuaire Azure ou Google Cloud. Les commandes des clouds viennent de la documentation des fournisseurs.

Partez de [Kubernetes et SSO](kubernetes-sso.md) et, pour la base, de [Haute disponibilité](../high-availability.md).

## Ce qui peut se passer de secret

| Quoi | Sans secret |
|---|---|
| Modèles (Azure OpenAI, une passerelle derrière votre fournisseur d'identité) | oui, `oauth.grant: client_assertion` |
| Microsoft Teams | oui |
| PostgreSQL (Azure Database for PostgreSQL, Cloud SQL) | oui, `neo_identity` dans l'URL |
| Connexion (oauth2-proxy avec Entra ID) | oui ; le secret du cookie reste |
| Slack, GitHub, OpenRouter et les autres clés d'API | non : gardez-les dans le coffre |
| Amazon RDS et Bedrock | non : il leur faut la signature des requêtes d'AWS |

## Azure, du début à la fin

**1. Le cluster** doit publier un émetteur OIDC :

```bash
az aks update -g <groupe> -n <cluster> --enable-oidc-issuer
ISSUER=$(az aks show -g <groupe> -n <cluster> --query oidcIssuerProfile.issuerUrl -o tsv)
```

**2. L'identité.** Une identité managée affectée par l'utilisateur (ou une inscription d'application), qui fait confiance au compte du pod :

```bash
az identity create -g <groupe> -n neo
az identity federated-credential create -g <groupe> --identity-name neo --name neo-pod \
  --issuer "$ISSUER" --audiences api://AzureADTokenExchange \
  --subject system:serviceaccount:<espace de noms>:neo-identity
```

Avec `tools.mode: agents`, le compte du pod est `neo-agents` : mettez-le dans le sujet.

**3. Le chart :**

```yaml
identity:
  enabled: true
  clientId: <client id de l'identité>
  tenantId: <tenant id>
```

Le chart pose `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_AUTHORITY_HOST` et `AZURE_FEDERATED_TOKEN_FILE` dans le conteneur `neo`, comme les bibliothèques d'Azure les attendent.

**4. Les modèles.** Donnez à l'identité son rôle sur la ressource (pour Azure OpenAI : *Cognitive Services OpenAI User*), puis dans `config.yaml` :

```yaml
providers:
  azure:
    base_url: https://<ressource>.openai.azure.com/openai/v1
    oauth:
      grant: client_assertion
      token_url: https://login.microsoftonline.com/<tenant id>/oauth2/v2.0/token
      client_id: <client id de l'identité>
      scope: https://cognitiveservices.azure.com/.default
      assertion_file: /var/run/secrets/neo-identity/token
```

**5. Teams.** Ajoutez la même identité fédérée (émetteur, sujet, audience) à l'inscription d'application du bot, puis retirez `TEAMS_APP_SECRET`. neo utilise l'identité du pod, avec l'`app_id` du bot, dès qu'il n'y a pas de secret. Microsoft documente les jetons émis par un cluster Kubernetes pour les bots à un seul locataire.

**6. PostgreSQL.** Activez l'authentification Microsoft Entra sur le serveur, puis, connecté comme son administrateur Entra, dans la base `postgres` :

```sql
select * from pgaadauth_create_principal('neo', false, false);  -- le nom de l'identité managée
```

Donnez-lui la base, puis mettez dans le Secret de `postgresHa` une URL **sans mot de passe** :

```text
postgres://neo@<serveur>.postgres.database.azure.com:5432/neo?sslmode=require&neo_identity=azure
```

Un jeton est demandé à chaque ouverture de connexion : une reconnexion ou une bascule après l'expiration du premier jeton marche donc. Un jeton ne circule que sur TLS, quoi que dise `sslmode` (sauf vers cette machine même).

**7. La connexion.** Ajoutez aussi l'identité fédérée à l'inscription d'application de la connexion, puis :

```yaml
sso:
  env:
    OAUTH2_PROXY_PROVIDER: entra-id
    OAUTH2_PROXY_OIDC_ISSUER_URL: https://login.microsoftonline.com/<tenant id>/v2.0
    OAUTH2_PROXY_CLIENT_ID: <client id de l'application de connexion>
    OAUTH2_PROXY_ENTRA_ID_FEDERATED_TOKEN_AUTH: "true"
secrets:
  sso:
    cookieSecret: <32 octets aléatoires>   # pas de clientSecret
```

Le proxy de connexion lit le même fichier de jeton et le présente pour son propre `OAUTH2_PROXY_CLIENT_ID` : l'application de connexion peut être une autre que l'identité managée, il lui faut seulement l'identité fédérée. Le jeton est alors dans deux conteneurs, `neo` et `oauth2-proxy`.

## Google Cloud SQL

Avec Workload Identity sur GKE, c'est le serveur de métadonnées qui donne le jeton : pas de fichier projeté, seulement un compte annoté.

```yaml
identity:
  enabled: true
  annotations:
    iam.gke.io/gcp-service-account: neo@<projet>.iam.gserviceaccount.com
```

Créez l'utilisateur IAM de la base pour ce compte de service et utilisez `neo_identity=google` ; l'utilisateur est le compte sans `.gserviceaccount.com` :

```text
postgres://neo%40<projet>.iam@<IP privée>:5432/neo?sslmode=require&neo_identity=google
```

## Vérifier

`neo doctor` demande un jeton et nomme l'identité refusée, sans montrer aucun jeton. Le journal du serveur dit la même chose quand une connexion échoue.
