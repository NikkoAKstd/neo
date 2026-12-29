# Kubernetes : fonctionnement et options

Cette page complète les deux modes d'installation sur Kubernetes : [accès par Tailscale](kubernetes-tailscale.md) et [connexion par SSO](kubernetes-sso.md). Commencez par l'un des deux.

| Je veux… | Section |
|---|---|
| comprendre ce qui tourne dans le pod | [Comment ça s'assemble](#comment-ça-sassemble) |
| changer un réglage, sauvegarder, redémarrer, utiliser la CLI | [Au quotidien](#au-quotidien) |
| passer par un proxy LiteLLM | [Proxy LiteLLM](#modèles-derrière-un-proxy-litellm) |
| donner à l'agent des fichiers et des commandes | [Activer les outils](kubernetes-tools.md) |
| lancer les commandes dans d'autres pods, un par profil ou par sous-agent | [Autres pods](kubernetes-tools-pods.md) |
| lancer des serveurs MCP locaux | [Serveurs MCP stdio](kubernetes-mcp.md) |
| utiliser Claude Code ou Codex comme moteur | [Harnais externes](kubernetes-tools.md#harnais-externes-claude-code-codex) |
| ne pas dépendre d'un seul pod | [Haute disponibilité](#haute-disponibilité-postgresql) |

Le déploiement est un chart [Helm](https://helm.sh), `deploy/helm/neo`, publié avec chaque version stable sous `oci://ghcr.io/nikkoakstd/charts/neo`. Ses réglages sont listés dans [`values.yaml`](../../../deploy/helm/neo/values.yaml) ; une installation par espace de noms.

> Ces options ont été essayées sur un cluster [K3s](https://k3s.io) à un nœud (Kubernetes 1.37), à une chose près : ce nœud n'avait pas de cgroup v2 utilisable, donc pas le confinement des commandes. Les commandes du conteneur `tools` sont essayées ailleurs, [à chaque version](../contributing/real-conditions.md). Chaque section dit ce qui a été vérifié.

<!-- Anciennes ancres : un lien vers une section déplacée arrive ici. -->
<a id="activer-les-outils"></a><a id="les-fichiers-de-lagent"></a><a id="harnais-externes-claude-code-codex"></a><a id="serveurs-mcp-stdio"></a>

- [Activer les outils](kubernetes-tools.md) : commandes, fichiers de l'agent, harnais externes.
- [Outils dans d'autres pods](kubernetes-tools-pods.md) : les commandes tournent hors du pod de neo.
- [Serveurs MCP stdio](kubernetes-mcp.md) : dans un pod à part.

## Comment ça s'assemble

Le serveur n'écoute que sur l'adresse locale du pod (`127.0.0.1:9119`). Il ne croit l'identité d'une personne que si la requête vient de là, avec l'en-tête posé par le conteneur voisin : `tailscale` ou `oauth2-proxy`.

```
 Tailscale                                         Ingress + SSO
 tailnet (HTTPS)                                   navigateur ─▶ Ingress (HTTPS) ─▶ Service :80
      │                                                                              │
 ┌────┴──── pod ──────────────────────┐            ┌────────────────────────── pod ──┴───────────────┐
 │ tailscale ─▶ 127.0.0.1:9119 ◀ neo│            │ oauth2-proxy :4180 ─▶ 127.0.0.1:9119 ◀ neo    │
 │ (`serve`)   en-tête Tailscale       │            │ (OIDC, cookie) X-Forwarded-Email                  │
 └─────────────────────────────────────┘            └──────────────────────────────────────────────────┘
```

- **Tailscale** : `tailscale serve` pose `Tailscale-User-Login`. Ne jamais activer Tailscale Funnel.
- **Ingress + SSO** : `oauth2-proxy` fait la connexion à l'IdP (OIDC, cookie chiffré), puis transmet les requêtes au
  serveur avec l'e-mail dans `X-Forwarded-Email` — après avoir **retiré** celui que le client aurait envoyé
  (`OAUTH2_PROXY_SKIP_AUTH_STRIP_HEADERS=true`, posé par le chart). Le serveur le lit parce que
  `auth.identity_header: x-forwarded-email` est réglé dans sa config.
- Les données (`config.yaml`, base SQLite, mémoires, coffre chiffré) sont dans **un seul volume**, monté sur `/data`. Un seul pod tourne à la fois : SQLite n'admet qu'un écrivain.
- Les sondes de santé lancent `curl` dans le conteneur, car le cluster ne peut pas joindre l'adresse locale du pod.

### L'image

`scripts/docker-build.sh --push --tag <registre>/neo:X.Y.Z`, ou `docker build -t <registre>/neo:X.Y.Z .` puis `docker push`.

- BuildKit est requis (caches de `cargo` et de `npm`). Le premier build compile tout le projet : compter une bonne
  dizaine de minutes, beaucoup moins ensuite grâce au cache.
- Trois étages : l'interface (`node:20`), les binaires (`rust:1.94.1`, la version de `rust-toolchain.toml`, `--locked`),
  puis `debian:bookworm-slim` avec `ca-certificates`, `curl` et `git`. L'utilisateur est `10001` (non root), les données
  sont dans `/data` (`NEO_HOME`), l'interface dans `/usr/local/share/neo/web`.
- Une autre architecture : `scripts/docker-build.sh -- --platform linux/arm64` (lent hors machine native).
- Chaque release publie `ghcr.io/nikkoakstd/neo:X.Y.Z` pour amd64 et arm64 ; `latest` désigne la dernière version stable (voir
  `.github/workflows/docker.yml`).

## Au quotidien

### Modifier la configuration

Le plus simple : les réglages de l'interface web, écrits dans `/data/config.yaml`. À la main, copiez le fichier, modifiez-le, renvoyez-le, puis redémarrez :

```bash
POD=$(kubectl -n neo get pod -o name | head -n1 | cut -d/ -f2)
kubectl -n neo cp "$POD:/data/config.yaml" config.yaml -c neo
kubectl -n neo cp config.yaml "$POD:/data/config.yaml" -c neo
```

### Redémarrer

Bouton « Redémarrer le serveur » (*Réglages › Système*). Le pod reste en place, le conteneur est relancé. À faire après l'ajout d'un modèle.

### Utiliser la CLI

```bash
kubectl -n neo exec -it deploy/neo -c neo -- neo
```

### Sauvegarder

Faites un instantané du volume `neo-data` avec votre fournisseur de stockage, ou copiez `/data` avec `kubectl cp`. Avec les outils, les fichiers de l'agent sont sur un autre volume, `neo-tools-work` ([les fichiers de l'agent](kubernetes-tools.md#les-fichiers-de-lagent)).

### Ressources et réseau

- Demande : 0,1 cœur et 128 Mio. Limite : 512 Mio de mémoire pour le serveur, qui refuse de nouveaux tours vers 300 Mio.
- Le serveur doit joindre votre fournisseur de modèles ; `tailscale`, les serveurs de Tailscale ; `oauth2-proxy`, votre fournisseur d'identité. Une `NetworkPolicy` de sortie doit les laisser passer.

## Modèles derrière un proxy LiteLLM

Si les modèles passent par le proxy LiteLLM de votre entreprise, déclarez-le dans `config.yaml` (le bloc `providers:` ; pour le poser dès l'installation, passez votre fichier entier avec `--set-file config=config.yaml`) avec une **clé virtuelle** (`api_key_env`) ou, derrière un SSO, un **jeton de votre IdP** obtenu
par le flux OAuth « client credentials » (`oauth:`) : le serveur le demande, le renouvelle seul et ne le montre jamais.

Dans les deux cas le secret va dans le Secret des modèles (`neo-llm`) (`LITELLM_API_KEY` ou `LITELLM_CLIENT_SECRET`). Le pod doit pouvoir joindre
le proxy et le point d'accès de jetons de l'IdP (une `NetworkPolicy` d'egress doit les laisser passer).

Détails et recettes
Okta, Entra ID, Keycloak : [`providers`](../config/providers.md#providers--providers-de-modèles).

## Haute disponibilité (PostgreSQL)

Par défaut le déploiement tourne avec **un seul pod** (`replicas: 1`, stratégie `Recreate`) : SQLite n'a qu'un écrivain.
`postgresHa.enabled: true` passe la base sur PostgreSQL et fait tourner **deux pods**, un
actif et un standby qui prend le relais en quelques secondes :

1. créez le Secret `neo-postgres` : `kubectl -n neo create secret generic neo-postgres --from-literal=url='postgres://…?sslmode=require'` ;
2. mettez `postgresHa: {enabled: true}` dans `values.yaml`, avec une StorageClass qui permet **ReadWriteMany** (`storage.className` : NFS, EFS, Azure Files...) ;
3. `helm install`. **Une installation existante** passe d'abord ses données sur un nouveau volume et dans PostgreSQL : [les étapes](../high-availability.md#sur-kubernetes).

Un seul pod est prêt, l'actif : c'est normal. Une mise à jour se termine par un passage de main que vous déclenchez
([mettre à jour](../high-availability.md#mettre-à-jour)). Préférez la variante Ingress. Essayé sur K3s avec PostgreSQL 16 :
installation, passage depuis SQLite, mise à jour, éviction et bascule. Détails, délais de bascule et limites :
[`high-availability.md`](../high-availability.md).
