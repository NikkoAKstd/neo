# Réglages du serveur

Qui peut se connecter, ce que l'interface montre, les registres de l'entreprise et les profils : les sections de `config.yaml` qui concernent le serveur lui-même. [Toutes les sections](../config.md).

## `auth` — Authentification & accès

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `allowed_logins` | `Vec<String>` | `[]` | **Obligatoire**. Logins autorisés (ex : `["user@tailnet"]` ; avec un SSO, des adresses e-mail). Une entrée `*@example.com` admet tout login de ce domaine (chacun garde sa propre identité). Liste vide = tout refusé. |
| `identity_header` | `String?` | `null` | D'où vient l'identité : voir [plus bas](#doù-vient-lidentité--identity_header) |
| `readers` | `[String]` | `[]` | Logins (même syntaxe que `allowed_logins`, `*@domaine` compris) **en lecture seule** : ils voient sessions, tableaux, mémoire et réglages, ne lancent aucun tour et ne changent rien. Le rôle le plus strict gagne. Plancher de config |
| `contact` | `String?` | `null` | À qui demander l'accès (une personne, une adresse, un lien), en texte simple : montré à qui se connecte sans être admis |
| `operators` | `[String]` | `[]` | Logins qui conversent et lancent des tâches, sans toucher à la config, aux secrets (`/api/env`), aux providers, aux serveurs MCP, aux plugins, aux profils ni redémarrer le serveur. Tout autre login admis est **administrateur** |

### D'où vient l'identité : `identity_header`

- **`null`** : `Tailscale-User-Login`, posé par `tailscale serve`.
- **Le nom d'un en-tête**, `x-forwarded-email` par exemple : celui que pose un **proxy d'authentification SSO** placé à côté du serveur (oauth2-proxy : Okta, Entra ID, Keycloak, tout OIDC). C'est le mode [Kubernetes + SSO](../installation/kubernetes-sso.md).

Dans les deux cas l'en-tête n'est cru que sur une connexion **loopback** : le proxy doit tourner sur la même machine (même réseau de pod) et être le seul chemin d'accès ; le serveur n'écoute toujours qu'en loopback.

Le nom s'écrit en minuscules (`a-z`, `0-9`, `-`) et ne peut pas être `authorization`, `cookie`, `host`… Plancher de config : l'agent ne peut pas le changer.

## `interface` — Ce que l'interface web montre

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `reasoning` | `hidden` \| `collapsed` \| `shown` | `hidden` | Le raisonnement que certains modèles publient avant de répondre. `hidden` : seulement « Réflexion… 12 s » pendant l'attente. `collapsed` : une ligne à ouvrir au-dessus de la réponse. `shown` : ouvert pendant que le modèle réfléchit, replié ensuite. Pris en compte au prochain chargement de la page, sans redémarrage. Chaque personne peut choisir autrement dans **Réglages → Apparence** (retenu dans son navigateur). Dans le terminal, c'est l'option `--show-reasoning`. |
| `ratings` | `bool` | `true` | Les personnes peuvent [noter les réponses](../web/chat.md). `false` : les boutons sont masqués et aucune note n'est prise ; celles déjà données restent comptées. Pris en compte au prochain chargement de la page. |
| `share_days` | `u32` | `30` | Durée la plus longue, en jours (365 au plus), d'un [lien de lecture vers une conversation](../web/sharing.md#partager-une-conversation). Elle borne aussi les liens des [interviews](../web/sharing.md#interviews--questionner-quelquun-sans-compte). `0` : pas de lien, et ceux déjà envoyés ne s'ouvrent plus. Pris en compte tout de suite. |

## `profiles` — Profils

Un profil n'est pas décrit dans ce fichier. Il a son propre dossier, `profiles/<nom>/`, avec sa personnalité (`SOUL.md`) et ses réglages (`config.yaml`). Le plus simple est de le créer dans l'interface, page **Agents**.

Une conversation vide propose quoi demander. La personne qui crée un agent peut écrire jusqu'à quatre demandes, qui remplacent les demandes générales, dans `profiles/<nom>/profile.yaml` :

```yaml
examples:
  - Rédige l'offre d'emploi d'un préparateur de commandes
  - Que dit la convention collective sur les congés ?
```

Dans `profiles/<nom>/config.yaml`, une clé présente **remplace** celle du fichier principal ; une clé absente en hérite. Exemple :

```yaml
approvals:
  mode: manual
  deny: ["git push *"]
tools:
  network: { mode: deny }      # aucun accès réseau pour les commandes de ce profil
models:
  allowed: [rapide]            # alias déclarés dans `models` du fichier principal
```

Seul le `.env` est commun à tous les profils.

Dans le fichier principal, cette section n'a qu'une clé : `profiles.agent_create` autorise l'agent à créer un profil.

## `registries` — Registres de paquets d'entreprise

Pour les environnements sans accès direct à Internet : les paquets viennent d'un registre interne (Artifactory JFrog, Sonatype Un registre sur une adresse privée se déclare aussi comme [service interne](../administration/network-and-packages.md#services-internes-registre-serveur-git-ou-api-privés).
Nexus, Azure Artifacts, Gitea…). Les registres sont donnés **aux programmes qui installent des paquets** sous forme de
variables d'environnement : les serveurs MCP lancés par `npx`/`uvx` (`mcp_servers`, plugins) et les appels `shell_exec` /
`execute_code` (environnements par projet, `pip`, `npm`, `uv`, `go`).

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `npm` | `String?` | `null` | Registre npm (`NPM_CONFIG_REGISTRY`) |
| `pypi` | `String?` | `null` | Index « simple » PyPI (`PIP_INDEX_URL`, `UV_INDEX_URL`, `UV_DEFAULT_INDEX`) |
| `go` | `String?` | `null` | Proxy de modules Go (`GOPROXY`) |
| `token_env` | `String?` | `null` | **Nom** de la variable (`.env`) d'un jeton d'accès, envoyé en `Bearer` à npm et comme mot de passe (utilisateur `__token__`) à pip/uv |
| `username_env`, `password_env` | `String?` | `null` | Authentification Basic : noms des variables de l'identifiant et du mot de passe (ou jeton d'API) ; les deux ensemble, exclusifs avec `token_env` |
| `ca_file` | `String?` | `null` | PEM de l'autorité de certification de l'entreprise (chemin absolu) : `NODE_EXTRA_CA_CERTS`, `PIP_CERT`, `SSL_CERT_FILE`, `REQUESTS_CA_BUNDLE` |

Les URL sont en `https://` (`http://` seulement vers le loopback), sans identifiants ni paramètres. Une variable d'identifiants
absente rend le serveur MCP indisponible avec ce message : jamais de repli silencieux vers les registres publics. La section est au
**plancher de config** (l'agent ne peut pas rediriger les installations). Avec `tools.network: allowlist`, ajoutez l'hôte du registre
à `tools.network.allow`. Le contrôle OSV (`mcp.osv_check`) interroge toujours `api.osv.dev` : désactivez-le ou autorisez cet hôte
si le serveur n'a pas d'accès sortant.

```yaml
registries:
  npm: https://artifactory.example.com/artifactory/api/npm/npm-virtual/
  pypi: https://artifactory.example.com/artifactory/api/pypi/pypi-virtual/simple
  token_env: ARTIFACTORY_TOKEN        # la valeur est dans .env
  ca_file: /etc/ssl/certs/corp-ca.pem
```
