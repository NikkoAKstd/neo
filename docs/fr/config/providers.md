# Providers

D'où viennent les modèles, et ce qui se passe quand l'un ne répond plus. [Toutes les sections](../config.md).

## `providers` — Providers de modèles

`llm:` déclare le provider implicite `default` ; `providers:` en ajoute (16 au plus), chacun avec `kind` (`openai-compatible`,
`openai-responses`, `anthropic-messages`, `anthropic-vertex` : Claude sur Vertex AI), `base_url` et **une** authentification : `api_key_env` (le nom de la variable de
la clé) **ou** `oauth`. Sans l'un ni l'autre, le provider n'a pas d'authentification (Ollama).

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `oauth.token_url` | `String` | **requis** | Point d'accès de jetons de l'IdP, en `https://` (`http://` seulement vers le loopback) |
| `oauth.client_id` | `String` | **requis** | Identifiant du client |
| `oauth.client_secret_env` | `String` | **requis** | Nom de la variable du secret du client (`.env`, environnement ou coffre) ; jamais le secret |
| `oauth.scope` | `String?` | `null` | `scope` demandé (Entra ID : `api://<id>/.default`) |
| `oauth.audience` | `String?` | `null` | `audience` demandé (Auth0 ; certains Keycloak) |
| `oauth.grant` | `String` | `client_credentials` | Flux : `client_credentials` ; `jwt_bearer` (compte de service Google : `client_secret_env` nomme la variable du JSON de clé, jeton signé RS256) ; `google_metadata` (serveur de métadonnées GCE/GKE, sans secret) ; `client_assertion` (client_credentials avec un jeton de fichier, ex. jeton K8s projeté) ; `token_exchange` (RFC 8693, jeton de fichier échangé) |
| `oauth.assertion_file` | `String?` | `null` | Chemin absolu du jeton (`client_assertion`, `token_exchange`) |
| `oauth.subject_token_type` | `String?` | `null` | `subject_token_type` de l'échange (défaut : JWT) |
| `headers` | `Map` | `{}` | En-têtes fixes envoyés à chaque requête (passerelles) ; `${VAR}` est remplacé par un secret ; une variable absente : rien n'est envoyé |
| `query` | `Map` | `{}` | Paramètres de requête fixes (`api-version` d'Azure) ; même `${VAR}` |
| `timeout_s` | `u32?` | `60` | Attente la plus longue, en secondes (5..900) : pour le début de la réponse, puis pour chaque silence au milieu. La durée d'une réponse n'est pas limitée. À relever pour un modèle local lent |
| `oauth.auth_method` | `String` | `client_secret_basic` | `client_secret_basic` (HTTP Basic) ou `client_secret_post` (dans le corps) |
| `api_key_envs` | `[String]` | `[]` | Clés (comptes) supplémentaires du même provider, par NOM de variable (7 au plus ; avec `api_key_env`, sans `oauth`). Quand la clé en cours atteint sa limite d'usage (`429`, `402`) ou est refusée (`401`, `403`), la requête repart avec la suivante ; la clé refusée se repose 15 min (usage) ou 60 min (identifiants) ; si toutes se reposent, celle qui revient la première est essayée. Au plancher de config comme `api_key_env` |
| `keys` | `String` | `shared` | Mode entreprise : qui paie les demandes d'une personne. `shared` : la clé ci-dessus. `personal` : la clé de chacun, obligatoire ; sans elle rien n'est envoyé. `optional` : la sienne si elle est enregistrée, sinon la clé ci-dessus. Voir [La clé de chacun](#la-clé-de-chacun) |
| `command` | `String` | **requis** (harnais) | Harnais externe seulement : exécutable du CLI (`claude`, `codex`, `kimi`), sans espace |
| `args` | `[String]` | `[]` | Harnais externe : arguments ajoutés à la commande (32 au plus) |
| `env` | `Map` | `{}` | Harnais externe : variables d'environnement transmises au CLI (16 au plus) ; `${VAR}` est remplacé par un secret |

### La clé de chacun

Avec `keys: personal` ou `optional`, chacun enregistre sa clé dans **Réglages › Intégrations › Mes clés de modèles** (ou `PUT /api/model-keys/{fournisseur}` `{"key": …}`). Elle est gardée dans le coffre, n'est plus jamais affichée, et part quand la personne est effacée.

- Elle paie les tours et les tâches planifiées de cette personne. Les appels que neo fait de lui-même (titres, résumés, routage, mémoire) utilisent la clé partagée (`api_key_env`), qui reste donc nécessaire.
- Une clé obligatoire absente ou refusée est signalée ; aucune autre ne la remplace, et un modèle de secours suit la même règle.
- Le travail sans propriétaire, et une conversation où plusieurs personnes écrivent, utilisent la clé partagée.
- Ce que paie leur clé n'est pas compté dans les budgets de la personne ni de son groupe. Cela compte toujours dans les budgets du serveur et de l'agent, et une personne dont le budget est épuisé est refusée même si sa clé paierait.
- Pas encore : la comparaison de modèles ne prend pas de clé personnelle (un modèle qui en exige une ne peut pas être comparé), et neo ne crée pas de clés dans LiteLLM.

**Harnais externes** (`kind: engine-claude-code`, `engine-codex`, `engine-kimi`, `engine-copilot`, `engine-opencode`). Un modèle servi par un tel provider n'appelle
pas d'API : chaque tour lance le CLI (`claude -p`, `codex exec --json`, `kimi --print`, `copilot -s -p`, `opencode run --format json`), relaie sa réponse, ses appels d'outils
et ses jetons dans la conversation, et reprend sa conversation d'un tour à l'autre (`<data_dir>/engine-threads/`).

Ni `base_url`
ni authentification : le CLI s'authentifie lui-même (sa connexion `~/…` ou une variable passée par `env`). Le répertoire de travail
est celui de la session s'il existe, sinon `<data_dir>/engine-workspace`. L'environnement du CLI est vidé (seuls `PATH`, `HOME`,
`LANG`, `TERM`… et `env` passent).

> **Matrice de capacités.** Chaque modèle déclaré expose ce que Neo peut en faire (`model_details[].matrix` de `/model-options`,
> affichée en pastilles dans Réglages › Modèles ; barrée avec la raison en infobulle quand non). Un modèle de harnais ne fait que
> converser (et raisonner pour Claude Code) : ni outils Neo, approbations, sous-agents, secours, routage, images, ni tâche
> planifiée, Kanban ou rôle auxiliaire — ces usages sont refusés avec la raison.

> **Sécurité.** Le harnais garde **sa propre boucle d'outils et ses propres permissions** : les approbations, hooks et outils de Neo ne s'appliquent pas à lui (réglez-le avec `args`, p. ex. `--permission-mode acceptEdits` pour Claude Code). Ces clés sont au plancher de config : seul l'administrateur (WebUI, `config.yaml`) peut déclarer ou modifier un harnais, jamais l'agent.
>
> Seul un **administrateur** peut aussi s'en servir : le tour d'une session dont le propriétaire est opérateur ou lecteur est refusé (le programme n'est pas lancé), parce que le harnais tourne sous l'utilisateur du serveur et lit tout ce que lit le serveur (base, `.env`, coffre). Pour ouvrir les harnais aux **opérateurs**, ils doivent tourner sous un uid dédié : section [Harnais sous un uid dédié](tools.md#harnais-sous-un-uid-dédié-engines).
>
> Un modèle de harnais n'a pas de secours, n'en est pas un et ne se route pas (`routing.*`). Codex, Kimi, Copilot et OpenCode sont en **bêta** (formats de sortie non vérifiés contre toutes les versions des CLI).
>
> Copilot ne renvoie que du texte (pas d'appels d'outils dans la conversation) : donnez-lui ses permissions par `args` (`--allow-tool=…`, `--allow-all-tools`), sans quoi `-p` ne peut pas agir. Pour OpenCode, le schéma des événements `--format json` n'est pas documenté officiellement : les lignes non reconnues sont ignorées, le texte brut est gardé.

```yaml
providers:
  claude-code:
    kind: engine-claude-code
    command: claude
    args: [--permission-mode, acceptEdits]
models:
  claude:
    provider: claude-code
    model: sonnet
```

Dans la WebUI (Réglages › Modèles › **Ajouter un modèle**), un provider de ce type, comme Claude sur Vertex, n'a pas de liste à lire : le formulaire demande l'identifiant du modèle (pour Claude Code, `sonnet`, `opus` ou `haiku` en suggestions) et l'écrit dans `models`, comme l'exemple ci-dessus.

**Proxy LiteLLM.** Le proxy parle l'API OpenAI : `kind: openai-compatible`, `base_url` = `https://<hôte>/v1`, et vos modèles
(`model_name` de LiteLLM) comme identifiants de modèles ; `GET /v1/models` alimente le catalogue de la WebUI.

- **Clé virtuelle** (le cas courant) : `api_key_env: LITELLM_API_KEY`, la variable contenant la clé `sk-…` émise par LiteLLM
  (`/key/generate`), avec ses propres budgets et limites côté LiteLLM.
- **Jeton de votre fournisseur d'identité** (LiteLLM derrière un SSO, authentification JWT de LiteLLM ou passerelle) : le bloc
  `oauth`, qui fait faire au serveur le flux « client credentials » (RFC 6749 §4.4).

  Il demande un jeton avec `client_id` et
  `client_secret`, l'envoie en `Authorization: Bearer`, le garde jusqu'à peu avant son expiration (une requête à la fois vers
  l'IdP, quel que soit le nombre d'appels simultanés), puis le redemande ; sur un `401` du proxy, il l'oublie et rejoue la
  requête **une fois** avec un jeton neuf.

  Un client refusé par l'IdP donne une erreur d'authentification (déclencheur
  `auth` des secours) sans jamais citer la réponse de l'IdP. Le bloc est au **plancher de config** : l'agent ne peut pas
  rediriger `token_url`, ce qui lui ferait envoyer le secret ailleurs.

```yaml
providers:
  litellm:
    kind: openai-compatible
    base_url: https://litellm.example.com/v1
    oauth:
      token_url: https://login.example.com/realms/corp/protocol/openid-connect/token   # Keycloak
      client_id: neo
      client_secret_env: LITELLM_CLIENT_SECRET
      scope: litellm
models:
  gpt:
    provider: litellm
    model: gpt-4o        # model_name déclaré dans LiteLLM
```

Recettes de l'IdP : **Okta** (application « API Services », jeton de `…/oauth2/<serveur>/v1/token`, un `scope` personnalisé du
serveur d'autorisation) ; **Entra ID** (inscription d'application + secret client, `token_url`
`https://login.microsoftonline.com/<tenant>/oauth2/v2.0/token`, `scope: api://<id de l'application LiteLLM>/.default`) ;
**Keycloak** (client avec « Client authentication » et « Service accounts roles » activés, `token_url`
`…/realms/<royaume>/protocol/openid-connect/token`). `oauth`, `headers` et `query` servent les modèles de conversation (tous les `kind`), le catalogue et les outils d'image et de voix.
`headers`, `query` et `oauth` sont au plancher de config : l'agent ne peut pas les changer.

**Recettes** (aucun `kind` par fournisseur : un mécanisme générique).

- **Vertex AI, Gemini** : `kind: openai-compatible`, `base_url: https://<région>-aiplatform.googleapis.com/v1/projects/<projet>/locations/<région>/endpoints/openapi`, modèle `google/gemini-…`, `oauth: {grant: google_metadata}` (GKE/GCE) ou `{grant: jwt_bearer, client_secret_env: SA_JSON}`.
- **Claude sur Vertex** : `kind: anthropic-vertex`, `base_url: …/projects/<projet>/locations/<région>/publishers/anthropic/models`, modèle `claude-…@date` ; l'appel est `<base_url>/<modèle>:streamRawPredict`. Pas de catalogue : déclarez les modèles à la main.
- **Azure AI Foundry / Azure OpenAI** : `headers: {api-key: "${AZURE_KEY}"}` et `query: {api-version: "2024-10-21"}` ; ou `oauth` Entra ID, `scope: https://cognitiveservices.azure.com/.default`.
- **Passerelles** : Cloudflare AI Gateway (`cf-aig-authorization: "Bearer ${CF_AIG}"`), Portkey (`x-portkey-api-key`), Kong, agentgateway, Azure APIM (`Ocp-Apim-Subscription-Key`), LiteLLM : `base_url` de la passerelle + les en-têtes qu'elle attend.

## `default_provider` — Le provider par défaut

`default_provider: <nom>` désigne, parmi `providers`, celui des modèles qui n'en nomment pas (jamais `default`). Avec lui, l'adresse et la variable de clé viennent de ce provider et le modèle de `default_model` ; la section `llm:` n'est plus lue ni écrite. Il se choisit dans Réglages › Modèles › Fournisseurs (redémarrage requis, hors de portée de l'agent : plancher de l'outil `config`).

**Ancienne forme.** Un fichier qui a encore `llm:` (et le provider/modèle `default`) est converti **au démarrage du serveur** :

- un provider nommé d'après son adresse (`https://openrouter.ai/api/v1` donne `openrouter` ; un provider déjà déclaré avec la même adresse et la même variable de clé est réutilisé) ;
- un alias de modèle d'après son identifiant (celui d'un modèle déjà déclaré s'il correspond) ;
- `default_provider` et `default_model` posés, `llm:` retiré, les modèles qui visaient le provider `default` repointés.

L'ancien fichier est gardé en `config.yaml.bak`. Les anciens noms `default` (provider et modèle) restent résolus : sessions, profils et routages qui les citent continuent de marcher. Si la conversion échoue (fichier invalide, limites de 16 providers ou 64 modèles), le serveur l'écrit dans son journal et l'ancienne forme continue de marcher.

## `fallback` — Modèles de secours et limites de débit

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `on` | `[String]` | `[rate_limit, server_error, timeout, network]` | Échecs qui font passer aux `fallbacks` d'un modèle (aussi `auth`, `context_exceeded`). `[]` : jamais |
| `cooldown_secs` | `u64` | `30` | Un modèle qui vient d'échouer est évité ce temps (0..600) |
| `max_switches` | `usize` | `4` | Bascules au plus par appel (0..4) |
| `rate_limit_retries` | `u32` | `2` | Quand le fournisseur répond « trop de requêtes » (429) et qu'aucun secours n'a pris le relais, combien de fois le tour attend puis réessaie (0..10) |
| `rate_limit_max_wait_secs` | `u32` | `30` | Attente la plus longue acceptée avant un tel essai (1..600) : un `Retry-After` plus long arrête le tour avec l'erreur |
| `transient_retries` | `u32` | `2` | Erreur du fournisseur (5xx), réseau, ou réponse coupée avant son premier mot, sans qu'un secours ait pris le relais : combien de fois réessayer, en attendant de plus en plus (0..5). Après un délai dépassé : une fois au plus |
| `order` | `String` | `listed` | `listed` : les secours dans l'ordre de la liste ; `cheapest` : du moins cher au plus cher (`price_input` + `price_output`, les prix inconnus en dernier) |

Un secours dont on sait qu'il ne peut pas prendre la requête (fenêtre, images, outils) est sauté. Ce que déclenche chaque échec, étape par étape : [Quand un fournisseur échoue](../administration/provider-failures.md).

Plancher de config. Pris en compte au redémarrage du serveur.

## `llm` — Modèle & provider (ancienne forme)

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `base_url` | `String` | `https://openrouter.ai/api/v1` | Adresse de l'API (ex. `http://localhost:11434/v1` pour Ollama) |
| `model` | `String` | `openai/gpt-4o-mini` | Modèle par défaut |
| `api_key_env` | `String` | `OPEN_ROUTER_KEY` | Nom de la variable de `.env` qui contient la clé |

Le reste (plusieurs modèles, secours, effort de raisonnement, prix) se déclare dans `providers`, `models`, `fallback` et `routing`.
