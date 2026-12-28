# Référence complète — `config.yaml`

`config.yaml` règle le serveur et la CLI. Il est dans le dossier de données : `~/.neo/config.yaml` sur un poste, `/var/lib/neo/config.yaml` sur un serveur Linux, `/data/config.yaml` dans Kubernetes. Il est créé au premier lancement.

La plupart des réglages se changent aussi dans l'interface web (*Réglages*). Cette page explique les sections ; [`examples/config.example.yaml`](../examples/config.example.yaml) montre **toutes** les clés avec leur valeur par défaut et leurs limites. Les tests vérifient que cet exemple reste complet.

Des mots reviennent souvent :

- **provider** : le fournisseur qui sert les modèles (OpenRouter, Anthropic, Ollama…) ;
- **plancher de config** : un réglage que l'agent ne peut jamais changer lui-même, seulement un humain ;
- **profil** (ou *agent*) : une personnalité avec ses propres réglages, sa mémoire et ses droits ;
- **tour** : un message de vous et tout ce que l'agent fait pour y répondre.

> **Règle d'or** : **Jamais de secrets** dans `config.yaml`. Les clés API vont dans `.env` (0600) et sont référencées par leur nom de variable via `*_env`.

---

## Structure générale

```yaml
# Exemple minimal
auth:
  allowed_logins: ["vous@example.com"]
llm:
  base_url: https://openrouter.ai/api/v1
  api_key_env: OPEN_ROUTER_KEY        # le NOM de la variable, pas la clé
  model: openai/gpt-4o-mini
```

Le fichier est vérifié au démarrage. Une clé inconnue ou une valeur hors limites empêche le serveur de démarrer, avec un message qui la nomme. `neo config validate` fait la même vérification.

---

## Sections

### `auth` — Authentification & accès

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `allowed_logins` | `Vec<String>` | `[]` | **Obligatoire**. Logins autorisés (ex : `["user@tailnet"]` ; avec un SSO, des adresses e-mail). Une entrée `*@example.com` admet tout login de ce domaine (chacun garde sa propre identité). Liste vide = tout refusé. |
| `identity_header` | `String?` | `null` | D'où vient l'identité. `null` : `Tailscale-User-Login`, posé par `tailscale serve`. `x-forwarded-email` (par exemple) : l'en-tête d'un **proxy d'authentification SSO** placé à côté du serveur (oauth2-proxy : Okta, Entra ID, Keycloak, tout OIDC) — le mode [Kubernetes + SSO](installation/kubernetes-sso.md). Dans les deux cas l'en-tête n'est cru que sur une connexion **loopback** : le proxy doit tourner sur la même machine (même réseau de pod) et être le seul chemin d'accès ; le serveur n'écoute toujours qu'en loopback. Nom en minuscules (`a-z`, `0-9`, `-`) ; ni `authorization`, `cookie`, `host`… Plancher de config : l'agent ne peut pas le changer. |
| `readers` | `[String]` | `[]` | Logins (même syntaxe que `allowed_logins`, `*@domaine` compris) **en lecture seule** : ils voient sessions, tableaux, mémoire et réglages, ne lancent aucun tour et ne changent rien. Le rôle le plus strict gagne. Plancher de config |
| `operators` | `[String]` | `[]` | Logins qui conversent et lancent des tâches, sans toucher à la config, aux secrets (`/api/env`), aux providers, aux serveurs MCP, aux plugins, aux profils ni redémarrer le serveur. Tout autre login admis est **administrateur** |

### `interface` — Ce que l'interface web montre

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `reasoning` | `hidden` \| `collapsed` \| `shown` | `hidden` | Le raisonnement que certains modèles publient avant de répondre. `hidden` : seulement « Réflexion… 12 s » pendant l'attente. `collapsed` : une ligne à ouvrir au-dessus de la réponse. `shown` : ouvert pendant que le modèle réfléchit, replié ensuite. Pris en compte au prochain chargement de la page, sans redémarrage. Chaque personne peut choisir autrement dans **Réglages → Apparence** (retenu dans son navigateur). Dans le terminal, c'est l'option `--show-reasoning`. |
| `share_days` | `u32` | `30` | Durée la plus longue, en jours (365 au plus), d'un [lien de lecture vers une conversation](web.md#partager-une-conversation). Elle borne aussi les liens des [interviews](web.md#interviews--questionner-quelquun-sans-compte). `0` : pas de lien, et ceux déjà envoyés ne s'ouvrent plus. Pris en compte tout de suite. |

### `model_ranking` — Classement des modèles par capacité

Les listes de modèles (sélecteur de conversation, usages du routage, onglet Modèles) mettent en haut les plus capables, d'après l'**indice d'intelligence d'[Artificial Analysis](https://artificialanalysis.ai)** (0 à 100). `api_key_env` nomme le secret (coffre ou `.env`, `ARTIFICIAL_ANALYSIS_API_KEY` par défaut, vide pour ne jamais appeler) qui contient une clé d'API (le palier gratuit suffit : `GET /api/v2/language/models/free`, 100 requêtes par 24 h) ; `refresh_hours` (1 à 168, 24 par défaut) espace les lectures. Le serveur lit le classement en arrière-plan, le garde dans `<home>/model_ranking.json` (il survit à un redémarrage et à une panne), et ne fait **aucune requête sans clé**. Sans clé, ou si le service ne répond pas, il se rabat sur la table intégrée `crates/core/src/score_table.rs`, générée par `ARTIFICIAL_ANALYSIS_API_KEY=… scripts/model-table/gen_scores.py` (vide tant que le script n'a pas été lancé). Un modèle absent des deux n'a pas de score et passe en dernier. La correspondance est exacte, sans organisation, date ni ordre des mots (`claude-sonnet-4-5` = `claude-4.5-sonnet`). La clé se colle dans Réglages › Modèles › Classement par capacité : elle va au coffre du serveur, sert aussitôt (sans redémarrage) et l'écran dit si elle est acceptée (`POST /api/model/ranking/refresh`) ; après un échec, le serveur attend 15 minutes avant de réessayer seul. Réglage hors de portée de l'agent (plancher de l'outil `config`). Artificial Analysis demande d'être cité comme source : l'écran le fait.

### `default_provider` — Le provider par défaut

`default_provider: <nom>` désigne, parmi `providers`, celui des modèles qui n'en nomment pas (jamais `default`). Avec lui, l'adresse et la variable de clé viennent de ce provider et le modèle de `default_model` ; la section `llm:` n'est plus lue ni écrite. Il se choisit dans Réglages › Modèles › Fournisseurs (redémarrage requis, hors de portée de l'agent : plancher de l'outil `config`).

**Ancienne forme.** Un fichier qui a encore `llm:` (et le provider/modèle `default`) est converti **au démarrage du serveur** : un provider nommé d'après son adresse (`https://openrouter.ai/api/v1` donne `openrouter` ; un provider déjà déclaré avec la même adresse et la même variable de clé est réutilisé), un alias de modèle d'après son identifiant (celui d'un modèle déjà déclaré s'il correspond), `default_provider` et `default_model` posés, `llm:` retiré, les modèles qui visaient le provider `default` repointés. L'ancien fichier est gardé en `config.yaml.bak`. Les anciens noms `default` (provider et modèle) restent résolus : sessions, profils et routages qui les citent continuent de marcher. Si la conversion échoue (fichier invalide, limites de 16 providers ou 64 modèles), le serveur l'écrit dans son journal et l'ancienne forme continue de marcher.

### `llm` — Modèle & provider (ancienne forme)

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `base_url` | `String` | `https://openrouter.ai/api/v1` | Adresse de l'API (ex. `http://localhost:11434/v1` pour Ollama) |
| `model` | `String` | `openai/gpt-4o-mini` | Modèle par défaut |
| `api_key_env` | `String` | `OPEN_ROUTER_KEY` | Nom de la variable de `.env` qui contient la clé |

Le reste (plusieurs modèles, secours, effort de raisonnement, prix) se déclare dans `providers`, `models`, `fallback` et `routing`.

### `registries` — Registres de paquets d'entreprise

Pour les environnements sans accès direct à Internet : les paquets viennent d'un registre interne (Artifactory JFrog, Sonatype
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

### `automations` — Sur événement, faire (sans modèle)

Des règles qui réagissent à un événement du serveur (ceux du journal de notifications) en lançant une **tâche planifiée**, sans
qu'un modèle décide quoi que ce soit. Pour appeler une URL (signée, avec reprises), utilisez `webhooks.targets`.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `name` | `String` | **requis** | Nom unique (a-z, 0-9, `-`, `_`) |
| `on` | `String` | **requis** | `update.available`, `update.failed`, `cron.run_finished`, `kanban.task_done`, `kanban.task_blocked`, `subagent.finished`, `turn.failed` ou `skill.created` |
| `status` | `String?` | `null` | Statut exact de l'événement (`failed`…) ; absent : tous |
| `when` | `Map` | `{}` | Champs de l'événement qui doivent valoir ces textes (`job_id`…), 4 au plus |
| `run_job` | `String` | **requis** | Identifiant de la tâche planifiée à lancer |
| `cooldown_s` | `u64` | `60` | Délai minimal entre deux déclenchements de la règle (10..=86400) |

32 règles au plus, 30 déclenchements par heure au total. Une règle ne relance jamais la tâche dont l'événement vient de sortir
(pas de boucle). Les règles sont lues au démarrage et sont au **plancher de config** (l'agent ne s'en donne pas).

```yaml
automations:
  - name: diagnostic-si-echec
    on: cron.run_finished
    status: failed
    when: { job_id: "abc123" }
    run_job: "def456"
```

### `backup` — Sauvegarde vers un dépôt Git privé

Une copie de **la configuration, des profils et des skills** dans un dépôt Git privé (GitHub, GitLab, Gitea…), à la demande
(Réglages › Système › Sauvegarde) ou toutes les `interval_h` heures. Ni `.env`, ni le coffre, ni les jetons MCP, ni la base de
conversations (pour celle-ci : `neo backup`). Un fichier dont le texte ressemble à un secret (clé d'API, jeton, clé privée)
n'est **pas** envoyé : son chemin est signalé, jamais son contenu. Le jeton (`token_env`, nom d'une variable de `.env`, droit
d'écriture sur le dépôt) passe par un en-tête HTTP de Git, jamais dans l'URL ni dans le dépôt ; aucun `--force`.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Sauvegarde périodique (la manuelle n'exige que `repo`) |
| `repo` | `String?` | `null` | Dépôt en `https://`, sans identifiants |
| `branch` | `String` | `main` | Branche |
| `token_env` | `String?` | `null` | Nom de la variable (`.env`) du jeton d'accès |
| `interval_h` | `u32` | `24` | Période, en heures (1..=720) |

**Restaurer** remplace `config.yaml`, `profiles/`, `skills/` et `commands/` par le contenu du dépôt (relu et re-scanné ; refusé s'il contient
quelque chose qui ressemble à un secret). L'ancienne version est gardée dans `<données>/avant-restauration-<date>/` ; un
redémarrage applique la configuration restaurée. Pour migrer vers un nouveau serveur : installer Neo, déclarer le même `backup`
(avec le jeton), puis « Restaurer ». La section est au **plancher de config** et réservée à l'administrateur.

### `update` — Mises à jour

Une vérification périodique de la dernière release GitHub : une nouvelle version est notée dans le **journal** (événement
`update.available`, une fois par version, utilisable par `automations` et `webhooks`). Avec `auto_install`, la version est installée
quand le serveur est **inactif** (aucun tour, aucun client connecté depuis `idle_min` minutes) : c'est le script de `neo update`
(celui embarqué dans ce binaire ; sommes de contrôle de la release vérifiées), suivi d'un redémarrage propre. Sous Linux, il faut que
l'utilisateur du service puisse installer (root, ou `sudo` sans mot de passe), ou que le [service de mise à jour](installation/vps-linux.md#depuis-les-réglages)
soit activé : le service livré n'a pas ces droits à lui seul. Là où le serveur ne peut pas installer (ce cas, une image Docker, un sandbox Docker), rien n'est tenté : avec
`auto_install`, chaque nouvelle version est notée en `update.failed` avec la marche à suivre, et les réglages l'affichent au
lieu du bouton d'installation. `neo update` refuse aussi dans une image ou un sandbox Docker. Sans `check`, aucune requête ne sort. Réglages › Système › Mises à jour : vérifier maintenant, installer.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `check` | `bool` | `false` | Interroge `api.github.com` périodiquement |
| `auto_install` | `bool` | `false` | Installe seul quand le serveur est inactif (exige `check`) |
| `repo` | `String` | `NikkoAKstd/neo` | `proprietaire/depot` des releases |
| `check_interval_h` | `u32` | `168` | Heures entre deux vérifications (1..=720) |
| `idle_min` | `u32` | `10` | Minutes d'inactivité avant l'installation (5..=1440) |

### `telemetry` — Traces et export OpenTelemetry

Chaque tour est tracé : appels modèle, outils, approbations, nouvelles tentatives, sous-agents. Les traces restent dans la base locale ; sans `otlp_endpoint`, rien ne sort. Ce qui est enregistré, comment le lire et les limites : [tracing.md](tracing.md). Plancher de config : l'agent ne peut pas changer ces réglages.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `traces` | `bool` | `true` | Garder les traces dans la base locale |
| `sample_percent` | `u32` | `100` | Part des tours tracés (0..=100) ; `0` coupe le traçage |
| `retention_days` | `u32` | `7` | Les spans locaux plus anciens sont supprimés (1..=365) |
| `max_spans_per_trace` | `u32` | `1000` | Spans d'un tour au plus (10..=10000) |
| `otlp_endpoint` | `String?` | `null` | Base d'un collecteur (`https://collector:4318`), pour exporter les spans ; `http://` seulement vers le loopback |
| `headers` | `Map` | `{}` | En-têtes envoyés au collecteur (jeton, locataire) ; `${NAME}` est remplacé par un secret |
| `service_name` | `String` | `neo` | Attribut `service.name` |
| `timeout_s` | `u32` | `5` | Délai d'un envoi (1..=60) |

### `deployment`, `database`, `audit`, `metrics`, `db_backup`, `retention`, `enterprise` — Modes de déploiement

`deployment.mode` vaut `personal` (défaut) ou `enterprise` (alias `corp`). Le mode ne change que des valeurs par défaut et
rend quelques garde-fous obligatoires ; le détail, les rôles par groupes, le cloisonnement des sessions et le RGPD sont dans
[enterprise.md](enterprise.md). Toutes ces sections sont au **plancher de config**.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `deployment.mode` | `personal` \| `enterprise` | `personal` | Mode de déploiement |
| `database.url_env` | `String?` | `null` | Nom de la variable (`.env`) qui tient l'URL `postgres://…` : la base passe sur PostgreSQL, en haute disponibilité ([high-availability.md](high-availability.md)) ; `null` : SQLite |
| `metrics.enabled` | `bool?` | `null` | `GET /metrics` (Prometheus) ; `null` : actif en `enterprise` seulement |
| `metrics.token_env` | `String?` | `null` | Nom de la variable (`.env`) d'un jeton `Authorization: Bearer` pour le scraper |
| `audit.enabled` | `bool` | `true` | Journal d'audit chaîné ; `false` n'a d'effet qu'en `personal` |
| `audit.retention_days` | `u32` | `365` | 0 : pour toujours ; en `enterprise`, 0 ou ≥ 30 (max 36500) |
| `audit.file` | `Path?` | `null` | Copie JSON Lines (chemin absolu), pour un SIEM |
| `db_backup.enabled` | `bool` | `false` | Copie cohérente de la base SQLite toutes les `interval_h` heures (sans effet sous PostgreSQL : `pg_dump`) |
| `db_backup.interval_h` | `u32` | `24` | 1..=720 |
| `db_backup.keep` | `u32` | `7` | Copies gardées (1..=365) |
| `db_backup.dir` | `Path?` | `null` | Chemin absolu ; défaut `<données>/backups/db` |
| `retention.sessions_days` | `u32` | `0` | Supprime les conversations inactives depuis N jours (0 : jamais ; sinon 7..=36500) ; jamais les épinglées |
| `enterprise.groups_header` | `String?` | `null` | En-tête des groupes posé par le proxy SSO (`x-forwarded-groups`) |
| `enterprise.group_roles` | `{admins, operators, readers}` | `[]` | Groupes de l'IdP par rôle ; le plus strict gagne |
| `enterprise.admins` | `[String]` | `[]` | Logins administrateurs (`*@domaine` accepté) |
| `enterprise.default_role` | `String` | `operator` | Rôle d'un login sans groupe reconnu |
| `enterprise.session_isolation` | `bool` | `true` | Chaque login ne voit que ses sessions (administrateurs : toutes) |
| `enterprise.rate_limit_per_min` | `u32` | `0` | Requêtes par minute et par login (0 : sans limite) |
| `enterprise.user_daily_tokens` | `u64` | `0` | Jetons par jour UTC et par login (0 : sans limite) |
| `enterprise.user_daily_usd` | `f64` | `0` | Dollars par jour UTC et par login (0 : sans limite) |
| `enterprise.user_limits` | `Map` | `{}` | Plafonds propres à un login : `{"chef@example.com": {daily_usd: 50}}` |
| `enterprise.scim.enabled` | `bool` | `false` | Provisionnement SCIM 2.0 sur `/scim/v2` ([enterprise.md](enterprise.md)) |
| `enterprise.scim.token_env` | `String?` | `null` | Nom de la variable (`.env`) du jeton Bearer de l'IdP (≥ 16 caractères) |
| `enterprise.scim.require_provisioned` | `bool` | `false` | Seuls les logins provisionnés et actifs entrent (`enterprise.admins` toujours) |

### `providers` — Providers de modèles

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
| `command` | `String` | **requis** (harnais) | Harnais externe seulement : exécutable du CLI (`claude`, `codex`, `kimi`), sans espace |
| `args` | `[String]` | `[]` | Harnais externe : arguments ajoutés à la commande (32 au plus) |
| `env` | `Map` | `{}` | Harnais externe : variables d'environnement transmises au CLI (16 au plus) ; `${VAR}` est remplacé par un secret |

**Harnais externes** (`kind: engine-claude-code`, `engine-codex`, `engine-kimi`, `engine-copilot`, `engine-opencode`). Un modèle servi par un tel provider n'appelle
pas d'API : chaque tour lance le CLI (`claude -p`, `codex exec --json`, `kimi --print`, `copilot -s -p`, `opencode run --format json`), relaie sa réponse, ses appels d'outils
et ses jetons dans la conversation, et reprend sa conversation d'un tour à l'autre (`<data_dir>/engine-threads/`). Ni `base_url`
ni authentification : le CLI s'authentifie lui-même (sa connexion `~/…` ou une variable passée par `env`). Le répertoire de travail
est celui de la session s'il existe, sinon `<data_dir>/engine-workspace`. L'environnement du CLI est vidé (seuls `PATH`, `HOME`,
`LANG`, `TERM`… et `env` passent).

> **Matrice de capacités.** Chaque modèle déclaré expose ce que Neo peut en faire (`model_details[].matrix` de `/model-options`,
> affichée en pastilles dans Réglages › Modèles ; barrée avec la raison en infobulle quand non). Un modèle de harnais ne fait que
> converser (et raisonner pour Claude Code) : ni outils Neo, approbations, sous-agents, secours, routage, images, ni tâche
> planifiée, Kanban ou rôle auxiliaire — ces usages sont refusés avec la raison.

> **Sécurité.** Le harnais garde **sa propre boucle d'outils et ses propres permissions** : les approbations, hooks et outils de Neo
> ne s'appliquent pas à lui (réglez-le avec `args`, p. ex. `--permission-mode acceptEdits` pour Claude Code). Ces clés sont au
> plancher de config : seul l'administrateur (WebUI, `config.yaml`) peut déclarer ou modifier un harnais, jamais l'agent. Seul un **administrateur** peut aussi s'en servir : le tour d'une session dont le propriétaire est opérateur ou lecteur est refusé (le programme n'est pas lancé), parce que le harnais tourne sous l'utilisateur du serveur et lit tout ce que lit le serveur (base, `.env`, coffre). Pour ouvrir les harnais aux **opérateurs**, ils doivent tourner sous un uid dédié : section « Harnais sous un uid dédié » ci-dessous. Un modèle
> de harnais n'a pas de secours, n'en est pas un et ne se route pas (`routing.*`). Codex, Kimi, Copilot et OpenCode sont en **bêta** (formats de sortie
> non vérifiés contre toutes les versions des CLI). Copilot ne renvoie que du texte (pas d'appels d'outils dans la conversation) : donnez-lui
> ses permissions par `args` (`--allow-tool=…`, `--allow-all-tools`), sans quoi `-p` ne peut pas agir. Pour OpenCode, le schéma des événements `--format json`
> n'est pas documenté officiellement : les lignes non reconnues sont ignorées, le texte brut est gardé.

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
  `oauth`, qui fait faire au serveur le flux « client credentials » (RFC 6749 §4.4) : il demande un jeton avec `client_id` et
  `client_secret`, l'envoie en `Authorization: Bearer`, le garde jusqu'à peu avant son expiration (une requête à la fois vers
  l'IdP, quel que soit le nombre d'appels simultanés), puis le redemande ; sur un `401` du proxy, il l'oublie et rejoue la
  requête **une fois** avec un jeton neuf. Un client refusé par l'IdP donne une erreur d'authentification (déclencheur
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

### `tools` — Outils isolés

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | **Activer les outils** (fichiers, shell, web, code). Nécessite `neo-tools.service` actif. |
| `socket` | `String` | `"/run/neo/tools.sock"` | Socket Unix du démon outils |
| `root_socket` | `String?` | `null` | **Développement seulement.** Socket du démon d'outils **root** (`neo-tools-root.socket`). Voir `docs/fr/contributing/security/root-tools.md` |
| `root_profiles` | `Vec<String>` | `[]` | **Développement seulement.** Profils dont le shell et les fichiers tournent sous **root** sur l'hôte (ex. `[default]`). Vide : aucun. Exige `root_socket` ; 8 profils au plus. Jamais modifiable par l'agent ni par `config.set` |
| `approval_timeout_s` | `u32` | `300` | Délai réponse carte (10..600) |
| `max_rounds` | `usize` | `50` | Tours d'outils au plus par tour (1..200) |
| `max_turn_s` | `u64` | `1800` | Durée maximale (protection, pas une contrainte) d'un tour (s) avant annulation (« turn exceeded the maximum duration »), 60..14400. Le temps passé à attendre une approbation compte. Pris en compte au redémarrage du serveur |
| `max_concurrent_turns` | `usize` | `2` | Tours en même temps sur tout le serveur (1..8) : le chat, le Kanban, les tâches planifiées et les salons se partagent ces places, le message d'une personne d'abord. Pris en compte au redémarrage du serveur |
| `shell.timeout_s` | `u32` | `60` | Timeout commande shell (1..300) |
| `shell.compact_output` | `bool` | `true` | Raccourcit la sortie des commandes courantes (tests, compilation, git…) avant que le modèle la lise, avec rtk s'il est installé. Voir [compact-output.md](administration/compact-output.md) |
| `limits.memory_mb` | `u64` | `0` | Mémoire d'une commande, en Mio (64..1048576) ; au-delà, la commande est arrêtée. `0` : la moitié de la mémoire du démon d'outils, 256 au moins. Jamais plus que ce que le démon a : [plus de mémoire pour les commandes](administration/isolated-tools.md#plus-de-mémoire-pour-les-commandes) |
| `limits.processes` | `u64` | `0` | Processus et fils d'exécution d'une commande (16..32768). `0` : selon la mémoire, 64 au moins |
| `limits.cpu_percent` | `u64` | `0` | Temps processeur d'une commande, en pourcentage d'un cœur (10..25600 ; 200 : deux cœurs). `0` : la moitié des cœurs, un au moins |
| `code_intel.enabled` | `bool` | `false` | Offre `code_intel` : où un nom est défini ou utilisé, et les erreurs de syntaxe, d'après un index du code. En lecture seule. Voir [code-intelligence.md](code-intelligence.md) |
| `code_intel.language_server` | `bool` | `false` | Éditeur seulement (`neo acp` avec ses outils sur votre machine) : demander d'abord à rust-analyzer. Il peut exécuter du code du dépôt : dépôts de confiance uniquement |
| `lazy` | `Vec<String>` | sept outils | Outils qui ne sont pas décrits au modèle à chaque appel, ce qui économise environ 3 000 tokens : il les trouve avec `tool_search` quand il en a besoin. Par défaut `artifact_live`, `cronjob_manage`, `interview`, `session_search`, `send_message`, `skill_create`, `skill_manage` ; `[]` : tous les outils sont décrits |
| `allow.always` | `Vec<String>` | `[]` | Accords donnés pour de bon (64 au plus). Se remplit par « toujours » sur une carte ; chaque clé vaut pour une action exacte, **y compris dans les tâches planifiées**, sans personne devant l'écran |

L'agent n'a pas à lire un long fichier en entier : `read_file` peut lister ce qu'il définit (fonctions, types, sections, avec leurs lignes), puis n'en lire qu'un élément. Cela marche pour Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, Ruby, PHP et Markdown, sans réglage. Sur le code de neo, une telle liste pèse environ 8 % de la taille des fichiers.

Ce que rendent les outils est court, sans réglage : une recherche écrit le chemin de chaque fichier une seule fois, au-dessus de ses lignes, et un fichier relu peu après sans avoir changé donne une ligne qui le dit (l'agent reçoit le texte de nouveau s'il insiste, ou s'il a modifié un fichier entre-temps).

Dossiers de l'hôte (`tools.roots`) : [dossiers-hote.md](administration/host-folders.md). Réseau et paquets (`tools.network`, `tools.packages`) : [reseau-et-paquets.md](administration/network-and-packages.md). Un démon par profil (`tools.profile_socket`) : [outils-isoles.md](administration/isolated-tools.md#6-un-démon-doutils-par-profil).

> Le quota d'espace de travail (200 Mio par profil) n'est **pas** dans ce fichier : c'est `--quota-bytes` dans le service `neo-tools` (voir [outils-isoles.md](administration/isolated-tools.md#1-ce-quun-outil-peut-faire)).

### `approvals` — Quand demander un accord

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `mode` | `String` | `manual` | `manual` : une carte pour chaque action à risque. `smart` : carte seulement si un motif dangereux est reconnu. `off` : aucune carte, sauf le plancher de sécurité |
| `deny` | `[String]` | `[]` | Commandes toujours refusées, sans carte (motifs avec `*`, 64 au plus) |
| `allow` | `[String]` | `[]` | Commandes toujours acceptées (texte exact ou motif), après le plancher |
| `cron_mode` | `String` | `card` | Pour les tâches sans personne devant l'écran : `card`, `smart`, `deny` (conseillé) ou `approve` |
| `suggest_rules` | `bool` | `true` | Quand une personne accepte toujours la même commande, lui proposer de [ne plus demander](web.md). `false` : les règles déjà acceptées ne s'appliquent plus non plus |

### `web` — Outils web

Il n'y a pas d'interrupteur général : `web_fetch` est offert dès que `tools.enabled` vaut `true`.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `search.provider` | `String` | `"tavily"` | Fournisseur de `web_search` : `tavily`, `brave`, `exa`, `searxng` ou `duckduckgo`. Sans fournisseur utilisable (clé absente), l'outil n'est pas proposé |
| `search.api_key_env` | `String` | `"TAVILY_API_KEY"` | Nom de la variable de la clé Tavily |
| `search.key_env` | `Map` | `{}` | Nom de la variable d'un autre fournisseur (défauts : `BRAVE_SEARCH_API_KEY`, `EXA_API_KEY`) |
| `search.fallbacks` | `[String]` | `[]` | Fournisseurs essayés ensuite si le premier échoue (5 au plus en tout) |
| `extract.enabled` | `bool` | `false` | Offre `web_extract` : le texte lisible de plusieurs pages |
| `policy.deny`, `policy.allow` | `[String]` | `[]` | Sites interdits, ou seuls sites permis (sous-domaines compris) |
| `browser.enabled` | `bool` | `false` | Offre l'outil `browser` : un vrai navigateur pour l'agent (ci-dessous) |
| `browser.max_chars` | `usize` | `20000` | Caractères du texte d'une page rendus par action (2000..40000) ; l'agent peut demander la suite |
| `browser.idle_s` | `u64` | `600` | Secondes sans action avant la fermeture du navigateur d'une conversation (60..3600) |

#### `web.browser` — Un navigateur pour l'agent

Avec `web.browser.enabled: true`, l'agent peut **ouvrir une page, la lire, cliquer, écrire, choisir dans une liste, appuyer sur une touche, défiler, revenir en arrière et la capturer**. Le JavaScript de la page s'exécute : c'est l'outil des sites que `web_fetch` ne sait pas lire.

- **Ce qui demande votre accord** : cliquer, écrire, choisir, appuyer sur une touche. La carte nomme le site et l'élément tels que le navigateur les voit (jamais comme le modèle les raconte), et l'action est refusée si la page a changé entre-temps. « Pour cette session » vaut pour **un site**. Répondre « OK » à une question de la page (« Supprimer ? ») se demande à part ; sans cela, la réponse est « Annuler ». Ouvrir, lire, défiler et capturer ne demandent rien, comme `web_fetch`.
- **Où il tourne** : dans le démon d'outils, jamais dans le serveur. Chromium garde son propre bac à sable, dans son cgroup et dans un espace de noms réseau **vide** dont la seule sortie est le proxy filtrant : adresses publiques en 80 et 443 seulement, pour la page comme pour ses images, ses scripts et ses redirections. `web.policy` et `tools.network` s'appliquent (`deny` : pas de navigateur ; `allowlist` : ses hôtes seulement).
- **Ce qu'il n'a pas** : vos comptes, vos cookies, vos mots de passe. Le profil est créé vide pour chaque conversation et effacé avec elle ou après `idle_s`. Ni téléchargement, ni envoi de fichier, ni extension.
- **Les captures** sont rangées dans l'espace de travail (`browser/`) et publiées comme artefacts : vous les voyez dans la conversation. Le modèle les regarde avec `vision_analyze`, si un modèle de vision est réglé.
- **Limites** : 1 Gio et 2 navigateurs ouverts à la fois par démon ; un cadre servi par un autre site n'est pas lu ; les sites qui bloquent les robots le bloquent aussi (il ne se déguise pas). Les commandes de l'agent tournent sous le même compte système que le navigateur : une commande que vous approuvez pourrait lire son profil tant qu'il est ouvert.

**Installation** (Linux, démon systemd) :

```bash
sudo apt install chromium
sudo install -D -m 0644 deploy/neo-tools.service.d/browser.conf.example /etc/systemd/system/neo-tools.service.d/browser.conf
sudo systemctl daemon-reload && sudo systemctl restart neo-tools
```

Le drop-in autorise les espaces de noms qu'il faut à l'isolement et relève la mémoire du démon (Chromium ne tient pas dans les 400 Mo de l'unité). Puis `web.browser.enabled: true`, redémarrage du serveur, et le **diagnostic** des réglages dit si le navigateur démarre. Un Chromium installé ailleurs se donne au démon par `--browser CHEMIN`. L'image Docker et le déploiement Kubernetes n'embarquent pas Chromium.

### `computer` — Écran, souris et clavier

L'outil `computer` : l'agent regarde un écran et s'en sert comme une personne. Le guide est dans [computer-use.md](computer-use.md). Réservé à l'humain (l'outil `config` de l'agent ne peut pas changer cette section).

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `desktop.enabled` | `bool` | `false` | Un **bureau isolé** par conversation, sur la machine du démon d'outils |
| `desktop.size` | `String` | `"1280x800"` | Taille de cet écran : `1280x800`, `1024x768`, `1280x1024` ou `1440x900` |
| `desktop.idle_s` | `u64` | `900` | Secondes sans action de l'agent avant la fermeture du bureau (60..7200) |
| `share.enabled` | `bool` | `false` | Accepte qu'une personne prête **son propre ordinateur** à ses conversations (`neo computer share`) |

### `budget` — Plafonds de consommation

Tous facultatifs (absent = pas de plafond) ; réservés à l'humain (l'outil `config` de l'agent ne peut pas les changer).

| Clé | Rôle |
|---|---|
| `turn_rounds` | tours d'outils au plus par tour (jamais plus que `tools.max_rounds`) |
| `turn_tokens` | tokens (entrée + sortie) au plus par tour |
| `turn_usd` | dollars au plus par tour |
| `daily_tokens` | tokens au plus par jour UTC, agent principal **et sous-agents**, tous les profils |
| `daily_usd` | dollars au plus par jour UTC |
| `profiles.<nom>` | mêmes clés, qui remplacent champ par champ celles du dessus pour ce profil |

Un plafond par tour atteint clôt le tour par une réponse en clair (les outils sont refusés) ; un plafond du jour atteint refuse le tour suivant avec un message. Les dollars se calculent avec `price_input` / `price_output` du modèle (par million de tokens) : un modèle sans prix déclaré prend le **prix indicatif de la table intégrée** quand elle le connaît (identifiant exact ; `scripts/model-table/gen_prices.py` la régénère depuis le catalogue public d'OpenRouter, prix de revente), sinon il compte 0 $, et le démarrage le signale si un plafond en dollars existe. Les tâches planifiées suivent les plafonds du profil `default`. Quand le fournisseur rapporte le coût réellement facturé (OpenRouter : `usage.cost`, remise de cache comprise), neo le cumule (`usage_ledger.cost_nusd`, en nano-dollars) et il prime sur l'estimation par tarif, qui ne sert plus que pour les fournisseurs sans coût rapporté ; l'historique antérieur garde l'estimation. Le décompte du jour se lit dans la table `usage_ledger`. Les tokens d'entrée que le fournisseur relit de son cache comptent au `price_cache_read` du modèle ; à défaut, à la remise publiée pour ce modèle, appliquée à `price_input` ; et au plein tarif si aucune remise n'est connue, pour qu'un plafond ne soit jamais dépassé sans qu'on le voie. L'écriture dans le cache, que certains fournisseurs facturent un peu plus cher que l'entrée, compte au prix d'entrée.

### `routing` — Un modèle par usage

`routing.<usage>` nomme un alias de `models` pour un usage (titres, compression, sous-agents `delegation`, `cron`, `kanban`…). **`routing.plan`** : le modèle d'une conversation en **mode plan** — un modèle fort explore en lecture seule et rédige le plan, tandis que la conversation et ses sous-agents (`routing.delegation`, ou le `model:` d'un [agent personnalisé](cli.md#agents-personnalisés)) tournent sur un modèle rapide ; approuver le plan rend la main au modèle de la conversation. L'effort de raisonnement et le mode rapide de la conversation ne s'appliquent pas au modèle du plan. Les plafonds en dollars de `budget:` comptent les tours de plan au prix du modèle de la conversation.

#### `routing.auto` — Routage automatique par difficulté

Un modèle « routeur » (**Jev** de TypeSafe, disponible sur OpenRouter) classe chaque tour en `simple`, `intermediate` ou `complex` ; le tour tourne sur le modèle que vous avez déclaré pour ce palier (tous ses tours d'outils compris ; le palier est choisi une fois, d'après le message).

```yaml
models:
  jev:    {provider: openrouter, model: typesafe/jev-1.14}   # le routeur : il ne sert jamais de chat
  rapide: {provider: openrouter, model: …}
  moyen:  {provider: openrouter, model: …}
  fort:   {provider: openrouter, model: …}
routing:
  auto:
    router: jev
    simple: rapide
    intermediate: moyen
    complex: fort
    fallback_tier: intermediate   # si Jev échoue, tarde ou doute
    min_confidence: 0.5           # 0 (défaut) : on suit toujours le gagnant
    timeout_s: 8
```

**Ce n'est pas systématique** : `auto` (nom réglable par `alias:`) est un alias virtuel qu'on choisit comme n'importe quel modèle. Seul ce qui le nomme est routé ; un agent qui nomme un autre modèle garde ce modèle, sans appel au routeur :

| Où | Comment |
|----|---------|
| conversation | `/model auto` (CLI), le sélecteur de modèle de la WebUI, `neo chat --model auto` |
| profil | `default_model: auto` |
| agent personnalisé | `model: auto` dans `agents/<nom>.md` (routé d'après la tâche déléguée) |
| sous-agents | `routing.delegation: auto` |

Jev n'est pas un modèle de chat : neo l'appelle par l'API Decisions d'OpenRouter (`POST <base_url>/decisions`, une question `choice` dont les critères sont les trois paliers) avec la clé du provider du routeur, et ne lui envoie que le message (6 000 caractères au plus). `instructions`, `simple_hint`, `intermediate_hint` et `complex_hint` remplacent les descriptions intégrées des paliers. `effort_instructions`, `effort_low_hint`, `effort_medium_hint` et `effort_high_hint` font de même pour la question de l'effort (`effort: router`). Dans la WebUI, le formulaire montre cette grille en clair, modifiable, avec « Rétablir la grille d'origine » ; un texte identique à l'intégré est enregistré vide. Les travaux d'arrière-plan (titres, résumés, cron…) ne passent jamais par le routeur : `auto` y vaut le modèle du `fallback_tier`. Autoriser `auto` dans `models.allowed` d'un profil autorise ses trois paliers. Le journal du serveur note le palier choisi de chaque tour (jamais le message). **Coûts** : le registre du jour (`usage_ledger`, widget Dépenses, plafonds `budget:` du jour et du tour) compte chaque appel sous le modèle du palier qui l'a servi, à son prix ; l'appel à Jev lui-même y figure aussi, sous le modèle du routeur, au coût facturé que sa réponse rapporte (`usage.cost`), sinon à son prix déclaré. Pour un sous-agent, il compte dans la session de son parent. **Par palier** : `GET /api/analytics/cost` renvoie `by_tier` (`simple`, `intermediate`, `complex` et `router` : dollars, jetons et appels des seuls tours routés, qui ne se mélangent donc pas à un modèle de palier utilisé en direct) ; `GET /api/analytics/usage` et `/models` comptent les sessions par modèle qui a servi l'appel (les modèles des paliers et le routeur, jamais `auto`). Plancher de config (coûts) ; demande un redémarrage.

**Effort de raisonnement.** `effort` choisit qui règle l'effort du tour routé (le raisonnement se facture comme de la sortie, donc il pèse sur le coût plus que Jev ne le fait) :

| `effort` | Effet |
|---|---|
| `off` (défaut) | l'effort de la conversation ne change pas |
| `tier` | un effort par palier : `simple_effort` (défaut `low`), `intermediate_effort` (`medium`), `complex_effort` (`high`) ; sans appel de plus |
| `router` | Jev choisit `low`, `medium` ou `high` par une seconde question de la même requête Decisions ; en cas d'échec ou de doute (`min_confidence`), l'effort du palier |

`max_effort` (défaut `high`) plafonne l'effort routé, quel que soit le mode. Niveaux acceptés : `none` (l'effort par défaut du fournisseur), `minimal`, `low`, `medium`, `high`, `xhigh`, `max` ; `low`, `medium` et `high` y sont des positions dans l'échelle du modèle (voir ci-dessous), et un modèle sans raisonnement l'ignore. L'effort routé remplace celui de la conversation pour ce tour seulement, et seulement quand le modèle choisi est `auto`. Le journal du serveur le note (`-> complex (fort), effort high`). Dans la WebUI (Réglages › Configuration › Modèles et routage), la carte « Routage automatique par difficulté » est un formulaire dans l'ordre où on le remplit (routeur, un modèle par palier, effort, avancé), enregistré d'un bloc. Chaque tour routé affiche aussi, très discrètement, le palier évalué et l'effort : une petite ligne grise sous la première réponse de la WebUI (« Complexe · effort élevé », non conservée au rechargement), une note `… complex · effort high → modèle` dans la CLI, et un événement `routed` en `--json` ; quand le routeur n'a pas pu trancher (erreur, délai, doute sous `min_confidence`), le palier de repli est signalé « (repli) » et le journal du serveur en donne la cause (`[fallback: …]`) (`status.update` de type `routed` côté WebUI/RPC).

### Quel effort est envoyé

La règle ne dépend que des niveaux du modèle, jamais de son nom : ceux de `reasoning_levels` s'il est déclaré, sinon ceux que publie le provider (relus toutes les six heures), sinon ceux de la table intégrée.

| Provider | Où Neo lit les niveaux |
|---|---|
| OpenRouter | son catalogue, pour toutes les familles (GPT, Claude, Gemini, Qwen, DeepSeek, Mistral, Grok…) |
| API d'Anthropic (`kind: anthropic-messages`) | la liste des modèles de votre compte (`GET /v1/models`), sinon la table |
| OpenAI, DeepSeek, Qwen, Gemini, Mistral, xAI, Moonshot, Z.ai, Groq… en direct, passerelles compatibles, Claude sur Vertex | la table intégrée |
| Claude Code, Codex, OpenCode (`kind: engine-…`) | ce que dit leur programme, sans appel à un modèle ; à défaut, pour les deux premiers, la table |
| Copilot | la table intégrée |
| Kimi | nulle part : son programme n'a pas de niveaux |

La table (`crates/core/src/effort_table.rs`) vient de [models.dev](https://models.dev), un recensement ouvert (licence MIT) ; `scripts/model-table/gen_efforts.py` la régénère. Un modèle sorti après votre version de Neo n'y est pas encore : `neo models update`, ou Réglages › Modèles › *Fiches des modèles*, télécharge le recensement du jour (efforts, images, prix, contexte) dans `<data_dir>/model_catalog.json` ; il passe devant les tables intégrées, derrière votre `config.yaml`, et s'applique sans redémarrage. Le serveur n'interroge jamais ce site de lui-même. Un modèle inconnu propose `low`, `medium` et `high` ; pour lui donner ses vrais niveaux, déclarez `reasoning_levels`.

| Qui demande | Niveau envoyé |
|---|---|
| vous | le niveau accepté le plus proche ; à égale distance, le plus bas |
| personne | le niveau médian ; entre deux, le plus bas |
| `auto`, `low` | le plus bas |
| `auto`, `medium` | le médian |
| `auto`, `high` | `high`, sinon le plus élevé en dessous |

`xhigh` et `max` ne partent que si vous les choisissez : ils ne comptent pas dans l'échelle des quatre dernières lignes. Quand le médian ou le plus bas ne peut être que `high`, Neo envoie `none` si le modèle l'accepte (exemple : `none`, `high`, `xhigh`). Niveaux inconnus : `low` sans choix, sinon le niveau demandé, plafonné à `high`. Un provider qui refuse un effort que vous n'avez pas choisi (400 ou 422) reçoit la requête sans lui. Rien n'est envoyé à un modèle que le catalogue dit sans raisonnement.

**API d'Anthropic.** L'effort part dans `output_config.effort`, seulement quand les niveaux sont connus. L'adresse d'Anthropic compatible OpenAI ignore l'effort : préférez `kind: anthropic-messages`.

**Harnais externes.** Le niveau que vous choisissez est passé au programme (`--effort` pour Claude Code, `model_reasoning_effort` pour Codex, `--variant` pour OpenCode, `--reasoning-effort` pour Copilot). Sans choix, ou sans niveaux connus, rien n'est passé : il garde son propre réglage. Les modes `ultra` et `persistent` de Codex ne sont pas proposés : ils changent sa façon de travailler, pas seulement l'effort ; mettez-les dans `args` au besoin.

Pendant la boucle d'outils d'un tour, le raisonnement est renvoyé à OpenRouter, DeepSeek et Moonshot ; il n'est pas enregistré.

```yaml
routing:
  auto:
    router: jev
    simple: rapide
    intermediate: moyen
    complex: fort
    effort: router        # off | tier | router
    max_effort: high
```

**Quels modèles derrière Jev ?** Relevé du 2026-12-16 sur OpenRouter (modèles qui gèrent les outils, hors `:batch`). Prix en dollars par million de tokens (entrée / sortie) ; coût d'un tour type de 20 000 tokens en entrée et 1 000 en sortie, sans cache ; score de l'Artificial Analysis Intelligence Index (AA), rapporté à Claude Sonnet 5.5 (55 = 100 %). Les scores viennent d'agrégateurs tiers (version de l'index pas toujours indiquée, un même modèle parfois donné à deux scores) et mesurent un raisonnement général, **pas la fiabilité des appels d'outils en boucle** : validez un candidat sur vos cas avec [`neo eval`](cli.md#cas-de-test--neo-eval) avant de le mettre derrière un palier. Les prix bougent et varient d'un hébergeur à l'autre ; déclarez `price_input` / `price_output` dans `models`.

| Palier | Modèle | Score AA | % Sonnet 5.5 | Prix | Coût / tour |
|---|---|---|---|---|---|
| simple | `deepseek/deepseek-v4.1-flash-1214` | 41 | 75 % | 0,035 $ / 0,22 $ | 0,0009 $ |
| simple | `anthropic/claude-haiku-5.5` | 37 | 67 % | 0,10 $ / 0,50 $ | 0,0025 $ |
| simple | `meta/muse-ember` | 36 | 65 % | 0,10 $ / 0,50 $ | 0,0025 $ |
| simple | `minimax/minimax-m3.1-flash` | 29 | 53 % | 0,075 $ / 0,30 $ | 0,0018 $ |
| simple | `z-ai/glm-5.3-flash` | 28 | 51 % | 0,042 $ / 0,18 $ | 0,0010 $ |
| intermediate | `openai/gpt-6.2-sol` | 57 | 104 % | 2 $ / 10 $ | 0,050 $ |
| intermediate | `google/gemini-3.7-flash` (score déclaré par Google) | 56 | 102 % | 0,75 $ / 3,75 $ | 0,019 $ |
| intermediate | `anthropic/claude-sonnet-5.5` | 55 | 100 % | 2 $ / 10 $ | 0,050 $ |
| intermediate | `minimax/minimax-m4` | 47 | 85 % | 0,80 $ / 3,10 $ | 0,019 $ |
| intermediate | `deepseek/deepseek-v4.1-flash-1214` | 41 | 75 % | 0,035 $ / 0,22 $ | 0,0009 $ |
| complex | `anthropic/claude-opus-5.5` | 59 | 107 % | 4 $ / 20 $ | 0,100 $ |
| complex | `openai/gpt-6-astra` | 57 | 104 % | 10 $ / 50 $ | 0,250 $ |
| complex | `openai/gpt-6.2-sol` | 57 | 104 % | 2 $ / 10 $ | 0,050 $ |
| complex | `google/gemini-3.7-flash` (score déclaré par Google) | 56 | 102 % | 0,75 $ / 3,75 $ | 0,019 $ |
| complex | `anthropic/claude-sonnet-5.5` | 55 | 100 % | 2 $ / 10 $ | 0,050 $ |

Pour rester chez Claude : Haiku 5.5 (simple), Sonnet 5.5 (intermediate), Opus 5.5 (complex), soit environ 0,0025 $, 0,05 $ et 0,10 $ par tour. Attention à l'identifiant exact : `deepseek-v4.1-flash-1017` ne fait que 32 et coûte 0,50 $ en sortie. L'appel à Jev lui-même coûte de l'ordre de 0,00002 $ (483 tokens d'entrée, sortie gratuite).

Contrat vérifié le 2026-12-16 par un appel réel : `POST https://openrouter.ai/api/v1/decisions` avec `model: typesafe/jev-1.14` répond `answers.tier.choice` (`complex`), `probabilities` et `usage.cost` en dollars. L'identifiant `typesafe/jev-1.14` ne figure pas dans `GET /models` (seul `typesafe/jev-router` y est) : déclarez-le quand même dans `models` (la WebUI le fait pour vous : Réglages › Modèles et routage › « Modèle de décision »). N'utilisez pas `typesafe/jev-router` : c'est un routeur de chat, `/decisions` répond `400 Model … does not exist` et chaque tour retombe sur le palier de repli. Un modèle de décision annonce la sortie `decisions` dans le catalogue d'OpenRouter.

### `models.<alias>.max_output_tokens` — La plus longue réponse

La réflexion compte dans cette limite. Déclarée sur un modèle (Réglages → Modèles), elle est envoyée à tous les fournisseurs ; celui qui la refuse (400 ou 422) reçoit la requête sans elle. Sans elle, rien n'est envoyé et le fournisseur applique la sienne, sauf l'API d'Anthropic, qui en exige une : Neo demande alors ce qu'Anthropic publie pour le modèle, au plus 64 000 jetons, ou 16 384 (64 000 à `xhigh` et `max`) si rien n'est publié.

Quand un modèle atteint la limite :

- **une réponse** est continuée d'elle-même, deux fois au plus, et gardée en un seul message. Si elle n'est toujours pas finie, elle est marquée *incomplète* dans la conversation, dans le rapport d'une tâche planifiée ou d'un sous-agent, et dans la sortie JSON (`finish_reason: "length"`) ;
- **un appel d'outil** coupé avant sa fin n'est jamais lancé : le modèle est invité à travailler par étapes plus petites ;
- **un résumé**, comme toute autre réponse que Neo lit lui-même, est refusé : une conversation n'est jamais remplacée par la moitié d'un résumé.

### `compression.prune_tool_results` — Longues conversations allégées

`true` par défaut. Dans une longue conversation, l'essentiel de ce qui est renvoyé au modèle à chaque appel vient de vieux résultats d'outils : fichiers lus, sorties de commandes, pages web. Quand la conversation est grande, neo remplace les anciens par une ligne dans ce que lit le **modèle** ; les derniers restent entiers, et vous voyez toujours tout. L'agent relance l'outil s'il a besoin du contenu.

- **Par gros paquets, jamais un par un** : chaque retrait fait relire une fois la conversation au prix fort par le fournisseur ; neo attend donc qu'un paquet libère au moins 32 000 tokens et 40 % de la conversation.
- **Grands modèles seulement** : il agit quand le seuil du résumé (`compression.threshold` × la fenêtre du modèle) atteint 200 000 tokens, par exemple avec une fenêtre de 1M. En dessous, le résumé suffit.
- Jamais retirés : ce que vous avez écrit, les réponses, les modifications, les skills, les rapports de sous-agents, les résultats MCP.
- Avec `compression.enabled: false`, rien n'est retiré.

### `compression.resume_idle_minutes` — Reprise économe

0 par défaut (désactivé), 0..=1440. Quand une conversation reprend après au moins ce nombre de minutes d'inactivité (le cache de prompt du fournisseur a alors expiré) et que son historique dépasse environ 8 000 tokens, il est résumé AVANT le tour par le même chemin que `session.compress` (modèle `routing.compression`, derniers tours conservés), au lieu d'être renvoyé en entier au prix fort. Jamais pour une tâche planifiée ni un tour caché, ni pour une conversation servie par un harnais externe ; en cas d'échec du résumé, l'historique reste intact. Le résumé est destructif (les messages remplacés sont supprimés) : à activer en connaissance de cause. Se règle dans `config.yaml` ou dans Réglages → Configuration (clé `compression.resume_idle_minutes`) ; pris en compte au redémarrage du serveur.

### `code` — Mode Code (sessions sur un dépôt GitHub ou GitLab)

| Clé | Type | Défaut | Rôle |
|---|---|---|---|
| `enabled` | `bool` | `true` | Propose le mode Code (WebUI et `/code`). Il demande aussi `tools.enabled`, `git` sur le serveur et un démon d'outils qui peut [isoler ses commandes](troubleshooting.md#le-mode-code-ne-peut-pas-isoler-ses-commandes) |
| `token_env` | `string` | `""` | NOM du secret qui porte le jeton GitHub partagé. Vide : `GITHUB_TOKEN`, puis `GH_TOKEN` |
| `client_id` | `string` | `""` | Identifiant d'une *OAuth App* GitHub avec le *device flow* activé : chacun se connecte alors avec son compte. Ce n'est pas un secret |
| `clone_depth` | `u32` | `50` | Commits d'historique d'un clone (`0` : tout) |
| `git_timeout_s` | `u64` | `300` | Durée maximale d'un clone ou d'un push (10..1800) |
| `keep_days` | `u32` | `14` | Le dossier d'une session inactive depuis ce nombre de jours est détruit si tout est poussé (1..365) |
| `branch_prefix` | `string` | `neo/` | Préfixe des branches créées pour une session |
| `api_url`, `web_url` | `string` | GitHub.com | Adresses de GitHub ; les changer toutes les deux pour GitHub Enterprise Server |
| `gitlab.token_env` | `string` | `""` | NOM du secret qui porte le jeton GitLab partagé. Vide : `GITLAB_TOKEN` |
| `gitlab.client_id` | `string` | `""` | Identifiant (*Application ID*) d'une application OAuth GitLab : chacun se connecte alors avec son compte. Ce n'est pas un secret |
| `gitlab.web_url` | `string` | `https://gitlab.com` | Adresse de GitLab ; la changer pour un GitLab hébergé chez vous. Son API est à `<adresse>/api/v4` |
| `watch.enabled` | `bool` | `true` | Propose de suivre la PR d'une session |
| `watch.interval_s` | `u64` | `120` | Pause entre deux passages sur les PR suivies (30..3600) |
| `watch.max_rounds` | `u32` | `5` | Relances de l'agent sans intervention de la personne avant la pause (1..50) |
| `issues.enabled` | `bool` | `true` | Permet de confier les issues d'un dépôt à l'agent, avec une étiquette |
| `issues.interval_s` | `u64` | `120` | Pause entre deux passages sur ces issues (30..3600) ; un webhook l'évite |
| `issues.max_per_day` | `u32` | `10` | Sessions ouvertes par 24 h pour des issues, tous dépôts confondus (1..500) ; les suivantes attendent |
| `watch.authors` | `[string]` | `[]` | Comptes écoutés en plus de ceux qui peuvent écrire dans le dépôt, par exemple un robot de relecture (`nom[bot]` sur GitHub, son nom d'utilisateur sur GitLab) |

**Accès à GitHub.** Le jeton doit pouvoir lire et écrire le contenu des dépôts, et ouvrir des pull requests. Pour suivre une PR il lit aussi ses contrôles (*Checks*, ou à défaut *Actions*) et ses commentaires ; pour les issues confiées à Neo, les issues et les droits des collaborateurs (*Issues* et *Metadata* en lecture).

**Accès à GitLab.** Deux façons, au choix ou ensemble :

- *Un jeton partagé* : dans GitLab, créez un jeton personnel, de projet ou de groupe avec le droit `api` et le rôle *Developer* au moins. Posez-le dans le secret `GITLAB_TOKEN` (Réglages › Configuration).
- *La connexion de chacun* : dans GitLab, *Applications*, créez une application **non confidentielle** avec le droit `api` (l'adresse de redirection est demandée mais ne sert pas : mettez l'adresse de neo). Copiez son *Application ID* dans `code.gitlab.client_id`. Il faut GitLab 17.9 ou plus récent. GitLab limite cette connexion à deux heures : neo la renouvelle seul.

**Où sont les jetons.** La connexion d'une personne passe avant le secret partagé ; elle est gardée dans le coffre (`NEO_VAULT_KEY`). Le jeton reste dans le processus du serveur, qui fait lui-même les clones et les push : ni l'agent ni le démon d'outils ne le voient.

**Secrets d'un environnement.** Ils sont dans le même coffre, un par variable, et exigent `security.redact_tool_output: true`. Règles et limite : [web.md](web.md).

### `fallback` — Modèles de secours et limites de débit

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `on` | `[String]` | `[rate_limit, server_error, timeout, network]` | Échecs qui font passer aux `fallbacks` d'un modèle (aussi `auth`, `context_exceeded`). `[]` : jamais |
| `cooldown_secs` | `u64` | `30` | Un modèle qui vient d'échouer est évité ce temps (0..600) |
| `max_switches` | `usize` | `4` | Bascules au plus par appel (0..4) |
| `rate_limit_retries` | `u32` | `2` | Quand le fournisseur répond « trop de requêtes » (429) et qu'aucun secours n'a pris le relais, combien de fois le tour attend puis réessaie (0..10) |
| `rate_limit_max_wait_secs` | `u32` | `30` | Attente la plus longue acceptée avant un tel essai (1..600) : un `Retry-After` plus long arrête le tour avec l'erreur |
| `transient_retries` | `u32` | `2` | Erreur du fournisseur (5xx), réseau, ou réponse coupée avant son premier mot, sans qu'un secours ait pris le relais : combien de fois réessayer, en attendant de plus en plus (0..5). Après un délai dépassé : une fois au plus |
| `order` | `String` | `listed` | `listed` : les secours dans l'ordre de la liste ; `cheapest` : du moins cher au plus cher (`price_input` + `price_output`, les prix inconnus en dernier) |

Un secours dont on sait qu'il ne peut pas prendre la requête (fenêtre, images, outils) est sauté. Ce que déclenche chaque échec, étape par étape : [Quand un fournisseur échoue](administration/provider-failures.md).

Plancher de config. Pris en compte au redémarrage du serveur.

### `delegation` — Sous-agents

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `max_children` | `u8` | `3` | Sous-agents max en parallèle (1..5) |
| `max_rounds` | `usize` | `50` | Tours d'outils au plus par sous-agent (1..200) |
| `child_timeout_s` | `u64` | `600` | Durée maximale d'un sous-agent, en secondes (60..14400), y compris ceux du mode Matrix : au-delà il est arrêté. Plancher de config (coûts). Redémarrage requis |
| `llm_concurrency` | `usize` | `2` | Appels au modèle que les sous-agents font en même temps, sur tout le serveur (1..16) ; le mode Matrix a sa propre limite, `fan_out.concurrency`. L'attente compte dans `child_timeout_s`. Plancher de config (coûts). Redémarrage requis |
| `explore_rounds` | `usize` | `25` | Tours d'outils d'un `explore` (1..200), jamais plus que `max_rounds`. Plancher de config (coûts). Redémarrage requis |
| `worktrees` | `bool` | `false` | Un sous-agent peut travailler dans sa propre copie Git (*worktree*), avec une carte à chaque fois. Plancher de config |
| `fallback` | `bool` | `false` | Un sous-agent sur un modèle **moins cher** que celui de son parent (`routing.delegation`, `model:` d'un agent personnalisé) qui **échoue** (erreur du modèle) ou **boucle** (atteint `max_rounds`) est relancé **une fois** sur le modèle du parent, à partir de la même tâche. Ses jetons comptent au prix de chaque modèle (budget et widget Dépenses) ; pas pour un sous-agent avec worktree ; jamais après une interruption ou un délai dépassé. Plancher de config (coûts) |
| `fan_out.enabled` | `bool` | `true` | Propose le **mode Matrix** (voir plus bas). `false` : il disparaît de la WebUI, de la CLI et des outils |
| `fan_out.concurrency` | `u8` | `6` | Sous-agents d'une dispersion au travail en même temps (1..16), en plus de `max_children` |
| `fan_out.max_agents` | `u16` | `60` | Sous-agents d'une dispersion, toutes phases comprises (1..200) ; les éléments en trop ne sont pas traités, et le rapport le dit |
| `fan_out.confirm_above` | `u16` | `25` | Au-delà de ce nombre d'agents, une carte demande votre accord avant de lancer (0..200 ; `0` : toujours) |
| `workflow.enabled` | `bool` | `false` | Propose l'outil `workflow` : des [graphes de tâches dépendantes](workflows.md), chacune vérifiée avant la suivante. Plancher de config (coûts) |
| `workflow.max_tasks`, `max_depth`, `max_fan_out` | `u8` | `20`, `8`, `8` | Taille d'un graphe : tâches, plus longue chaîne, tâches qui en attendent une même (1..50, 1..20, 1..20) |
| `workflow.concurrency`, `max_retries` | `u8` | `3`, `2` | Tâches au travail à la fois (1..8), nouveaux essais qu'une tâche peut demander (0..5) |
| `workflow.max_tokens`, `max_cost_usd`, `max_seconds` | `u64` | `2000000`, `0`, `3600` | Ce qu'une exécution peut dépenser : jetons, dollars entiers (0 : aucune limite propre), secondes de travail |
| `workflow.auto_resume` | `bool` | `false` | Au démarrage du serveur, reprendre les exécutions coupées quand rien ne l'interdit ([workflows](workflows.md#reprise)) |

**Mode Matrix** (dispersion en sous-agents, outil `fan_out`). L'agent décompose un travail en phases : un sous-agent par élément (« relis chacun de ces fichiers »), puis au besoin un par trouvaille pour la vérifier, puis un seul pour la synthèse. Seule la synthèse revient dans la conversation ; le détail reste chez les sous-agents. L'outil n'est offert à l'agent que si **vous** l'avez voulu : interrupteur de la session (WebUI : pastille du modèle, sous l'effort ; CLI : `/matrix` ou `/effort`), ou les mots « mode Matrix » dans votre message, pour ce message seulement. Chaque agent est un appel de modèle de plus : le modèle bon marché de `routing.delegation` et le budget quotidien s'y appliquent. Une seule dispersion à la fois par session ; `max_children` ne la limite pas. Ces quatre clés sont au plancher de config (l'agent ne peut pas les changer) et demandent un redémarrage.

**Résultats.** Les sous-agents lancés par `delegate_task` travaillent en arrière-plan, et ce qu'ils ont trouvé revient dans la conversation sous la forme d'une nouvelle réponse de l'agent, une fois qu'ils ont tous fini. Celui qui a fini attend les plus lents une minute au plus : passé ce délai, son résultat arrive d'abord. Un serveur qui s'arrête ne perd aucun résultat : le suivant remet ceux qui étaient prêts et dit à l'agent quels sous-agents ont été coupés. Le bouton *Arrêter* arrête aussi les sous-agents de la conversation, et rien ne revient alors.

Un sous-agent **interrompu** (redémarrage du serveur compris), **en échec** ou **hors délai** garde son historique : `delegate_task` action `continue` le fait repartir là où il s'est arrêté, avec ses outils ; un appel resté sans réponse lui est signalé comme tel. Rien n'est relancé tout seul, sauf une dispersion du mode Matrix, qui [continue après un redémarrage](web.md). Seules les 50 tâches les plus récentes gardent un historique, qui est aussi ce que vous voyez en [suivant un sous-agent](web.md) ; il disparaît avec la session. Une tâche réussie n'est pas relancée.

**Explorer.** Pour répondre à « où est-ce fait ? » ou « comment ça marche ? », l'agent peut confier la question à un sous-agent en lecture seule (outil `explore`) qui fouille les fichiers et ne rend que sa réponse, avec des références `fichier:ligne`. Ce qu'il a ouvert ne remplit pas la conversation. Il tourne sur le modèle de `routing.delegation` et compte dans `max_children` ; ses tokens comptent dans l'usage de la conversation. Un fichier `<dossier de données>/agents/explore.md` le remplace : voir les [agents personnalisés](cli.md#agents-personnalisés).

### `cron` — Tâches planifiées

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Activer le planificateur |
| `approval_timeout_s` | `u32` | `1800` | Attente carte avant refus (60..21600) |
| `retention_days` | `u32` | `30` | Purge runs terminés (1..3650) |
| `hooks.enabled` | `bool` | `true` | Une tâche peut avoir une [adresse signée](webhooks.md) qui la déclenche. `false` : toutes répondent 404. Plancher de config |
| `hooks.max_per_minute` | `u32` | `30` | Appels acceptés par adresse et par minute (1..600) |
| `hooks.public_url` | `String` | `""` | Adresse par laquelle les émetteurs joignent neo, pour l'affichage. Vide : celle de la page |

### `api` — API pour d'autres programmes

Fermée par défaut. [Ce qu'elle fait et comment s'en servir](api.md). Au plancher de la configuration ; redémarrage nécessaire.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Ouvre `/v1`. `false` : toute adresse répond 404, et aucune clé ne se crée |
| `max_per_minute` | `u32` | `60` | Appels acceptés par clé et par minute (1..6000) |
| `max_concurrent` | `u32` | `4` | Appels d'une clé en même temps (1..64) |
| `approval_timeout_s` | `u64` | `300` | Attente d'une carte avant son refus, pour les clés qui attendent (10..3600) |

### `chat` — Slack et Teams

Fermé par défaut. [Ce que cela fait et comment le relier](chat.md). Au plancher de la configuration ; redémarrage nécessaire.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `public_url` | `String` | `""` | Adresse à laquelle on ouvre neo, mise dans les messages ; vide : aucun lien |
| `language` | `en` \| `fr` | `en` | Langue de ce que neo écrit lui-même (l'agent suit la question) |
| `max_per_minute` | `u32` | `20` | Messages acceptés par login et par minute (1..600) |
| `approval_timeout_s` | `u64` | `900` | Attente d'une carte ou d'une question dans un fil (30..86400) |
| `slack.enabled` | `bool` | `false` | Se connecte à Slack |
| `slack.app_token_env`, `slack.bot_token_env` | `String` | `SLACK_APP_TOKEN`, `SLACK_BOT_TOKEN` | Noms des variables (coffre ou `.env`) des jetons `xapp-…` et `xoxb-…` |
| `slack.agent` | `String` | `default` | Agent des messages directs |
| `slack.channels` | liste | `[]` | Canaux ouverts : `{id, agent}`. Tout autre reste fermé |
| `teams.enabled` | `bool` | `false` | Ouvre `POST /api/chat/teams` ; `false` : 404 |
| `teams.app_id`, `teams.tenant_id` | `String` | `""` | Identifiant d'application (client) du bot, et de son annuaire |
| `teams.secret_env` | `String` | `TEAMS_APP_SECRET` | Nom de la variable (coffre ou `.env`) du secret client |
| `teams.agent` | `String` | `default` | Agent des discussions personnelles |
| `teams.channels` | liste | `[]` | Canaux ouverts : `{id, agent}`. Tout autre reste fermé |

### `semantic` — Recherche par le sens

Éteinte par défaut. [Ce qu'elle fait, avec un exemple entièrement local](documents.md#recherche-par-le-sens). Plancher de configuration ; redémarrage requis.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Recherche par le sens dans les documents. `false` : ni index, ni appel |
| `provider` | `String` | `""` | Un nom de `providers`, du genre `openai-compatible` ; `<base_url>/embeddings` est appelé |
| `model` | `String` | `""` | Le modèle d'embeddings, tel que le nomme le fournisseur. Un autre refait l'index |
| `send_to` | `String` | `""` | La machine qui peut recevoir **tout le texte** des documents : l'hôte du `base_url` du fournisseur, recopié. Inutile pour `localhost`. Rien ne part tant que c'en est une autre |
| `query_prefix`, `document_prefix` | `String` | `""` | Ce que certains modèles veulent devant une question et devant un passage (`"query: "` et `"passage: "` pour e5) |
| `max_tokens_per_day` | `u64` | `5000000` | L'index s'arrête à ce total, tous appels comptés, et reprend le lendemain (UTC). `0` : sans limite |
| `usd_per_million` | `f64` | `0` | Prix du modèle en dollars par million de jetons, pour les dépenses et les budgets |
| `timeout_ms` | `u64` | `3000` | Ce qu'une recherche attend le modèle (200..20000) ; au-delà, les mots répondent |

### `skills` — Skills

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `true` | Activer le système de skills |
| `disabled` | `Vec<String>` | `[]` | Noms de skills désactivés par défaut (l'app prime via SQLite) |
| `index_max_bytes` | `u32` | `8192` | Budget index skills dans le prompt (1024..32768) |
| `locked` | `[String]` | `[]` | Skills que l'interface ne peut pas supprimer |
| `require_evaluation` | `bool` | `false` | Un skill écrit ou modifié par l'agent n'est servi qu'après la réussite de ses [cas d'essai](skills.md#les-cas-dessai) |
| `model_review` | `bool` | `false` | Un modèle sans outil relit chaque version où les contrôles ne trouvent rien, et peut la retenir pour vous ([skills](skills.md#la-vie-dun-skill-de-lagent)) |

Les skills sont dans `skills/` du dossier de données (non réglable). Création par l'agent, hub et tri automatique : voir l'[exemple complet](../examples/config.example.yaml).

### `memory` — Mémoire persistante

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `memory_enabled` | `bool` | `true` | Activer `MEMORY.md` (notes agent) |
| `user_profile_enabled` | `bool` | `true` | Activer `USER.md` (profil utilisateur ; un par personne en [mode entreprise](enterprise.md#mémoire--celle-de-léquipe-et-celle-de-chacun)) |
| `memory_char_limit` | `u32` | `8000` | Budget caractères mémoire agent (200..32000) ; ≈ 40 entrées de 200 caractères |
| `user_char_limit` | `u32` | `4000` | Budget caractères profil user (100..16000) |
| `write_approval` | `bool` | `false` | `true` = demander carte pour `memory.add/patch/remove` |
| `review_interval` | `u32` | `6` | **Mémorisation automatique** : tous les N tours d'une conversation, un second appel du modèle (créneau `skills_hub`, outil `memory` seul) relit l'échange et la mémoire actuelle et écrit ce qui vaut d'être retenu (préférences, corrections, faits stables) sans que vous ayez à le demander ; une note « Remembered — … » apparaît dans la conversation. 0 = jamais (0..200). Au plancher de l'outil `config`. Les écritures repassent par les garde-fous de l'outil (plafond, motifs de menace, `write_approval`) |
| `consolidation.enabled` | `bool` | `false` | Revue périodique : un modèle relit `MEMORY.md` / `USER.md` et **propose** une version dédoublonnée et fusionnée. Réservé à l'humain (l'outil `config` ne le change pas) |
| `consolidation.interval_days` | `u32` | `7` | Jours entre deux revues (1..90) |
| `consolidation.min_entries` | `u32` | `8` | Un fichier de moins d'entrées n'est pas revu (3..200) |

**Consolidation de la mémoire.** La revue (toutes les `interval_days`, ou à la demande par le bouton « Proposer une consolidation » de la page Mémoire) envoie le texte de la mémoire au modèle du créneau `skills` du routage, sans outil, et n'accepte qu'une réponse **strictement plus courte** et sans motif de menace. Rien n'est écrit : la proposition est un fichier `<données>/memory-proposals/<profil>/<memory|user>.json` que la page Mémoire montre (entrées gardées, retirées, ajoutées). *Appliquer* sauvegarde d'abord l'ancien texte dans `<données>/memory-backups/<profil>/` puis remplace le fichier ; une proposition périmée (le fichier a changé depuis) est refusée (409) et supprimée. REST : `GET /api/memory/consolidation`, `POST /api/memory/consolidation/run`, `POST /api/memory/consolidation/{profil}/{memory|user}/approve|reject`. Une seule mémoire sans `memory.per_profile`, une par profil avec.

### `mcp` — Model Context Protocol

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Activer MCP (nécessite `neo-mcp.service` pour stdio) |
| `socket` | `String` | `"/run/neo/mcp.sock"` | Socket démon MCP |
| `max_live` | `u8` | `2` | Serveurs stdio max simultanés (1..2) |
| `idle_timeout_s` | `u32` | `300` | Arrêt inactivité stdio (60..3600) |
| `acquire_timeout_s` | `u32` | `30` | Timeout acquisition serveur (5..60) |
| `init_timeout_s` | `u32` | `30` | Timeout init serveur (5..120) |
| `call_timeout_s` | `u32` | `120` | Timeout appel outil (5..600) |
| `memory_max_mb` | `u32` | `128` | RAM max par serveur stdio (64..256) |
| `allow_launchers` | `bool` | `false` | Autoriser `npx`, `uvx`, etc. (hygiène, pas frontière) |
| `npm_packages` | `[string]` | `[]` | Paquets npm permis par `npx -y <paquet>@x.y.z` (version `x.y.z` stricte, rien d'autre) sans `allow_launchers` ; se remplit depuis Réglages › MCP › « Ajouter un serveur npm » (`POST /api/mcp/npm-install`). Le démon MCP ne voit pas cette liste : il accepte cette forme exacte, la liste est appliquée par le serveur |
| `max_schema_bytes_per_session` | `u32` | `24576` | Ce que les schémas d'outils MCP envoyés à chaque tour peuvent peser par session (4096..65536). Les serveurs se servent dans l'ordre alphabétique ; **un serveur qui ne tient plus est chargé à la demande** : ses outils ne sont pas envoyés, l'agent les trouve avec `tool_search` et les appelle avec `tool_call` (mêmes approbations). Le relever évite ce détour mais coûte des jetons à chaque tour. Ne touche que les nouvelles conversations. |

#### Code Mode (`tools.mcp_code_mode`)

Défaut `false`. Activé, un script d'`execute_code` (Python) appelle les outils MCP de sa session avec `neo_tools.mcp_call("mcp__serveur__outil", **args)` (noms et paramètres via `tool_search`) : il enchaîne plusieurs appels, filtre les résultats en code et n'imprime que l'utile, au lieu d'un tour de modèle par appel. Chaque appel suit la politique d'un appel du modèle : outils figés de la session, carte d'approbation marquée `via execute_code` (donc `require_approval` des serveurs, forcé pour les plugins, reste respecté), plafond de sortie ; 50 appels par script. Un sous-agent n'y a jamais accès. Redémarrage nécessaire.

### `http_tools` — Outils HTTP d'un profil (`<profil>/config.yaml`)

Clé réservée à la `config.yaml` d'un **profil** (éditeur d'agent, nœud « Outils personnalisés »). Chaque entrée devient un appel nommé que l'outil `http_call` exécute ; seul l'agent qui en déclare reçoit `http_call`.

```yaml
http_tools:
  meteo:
    description: Météo actuelle d'une ville
    method: GET            # GET | POST | DELETE
    url: https://api.exemple.com/v1/meteo?ville={{ville}}
    headers: { Authorization: "Bearer ${METEO_KEY}" }   # secrets : ${NOM}, valeur dans .env
    params: [{ name: ville, description: Nom de la ville, required: true }]
    timeout_s: 20
```

Limites : 16 outils, 8 paramètres, 8 en-têtes ; https seulement, hôte littéral, `{{param}}` jamais dans l'hôte, pas de redirection, adresses privées refusées.

### `mcp_servers` — Définition des serveurs MCP

Où les serveurs sont définis. On les écrit dans `config.yaml`, ou, en **administrateur**, depuis Réglages → MCP (« Ajouter un serveur MCP », bouton « Supprimer » par serveur ; `POST /api/mcp/servers`, `PUT|DELETE /api/mcp/servers/{nom}`). La WebUI écrit la même entrée, validée comme au démarrage (https seulement pour une URL, en-têtes et `env` en `${SECRET}`, chemin absolu pour une commande, lanceurs `npx`/`uvx` refusés sans `mcp.allow_launchers`). Une **commande** lance un programme sur l'hôte : elle exige la case « Je confirme » (`confirm_command`). Tout est consigné au journal d'audit (`mcp.server.add|update|delete`) et prend effet pour les nouvelles conversations.

```yaml
mcp_servers:
  mon-serveur-stdio:
    command: "/usr/bin/python3"
    args: ["/opt/mcp/mon-serveur.py", "--stdio"]
    env:
      API_KEY: "${MON_API_KEY}"     # ${NOM} lu dans .env
    require_approval: true          # carte par appel (false = pas de carte)
  
  mon-serveur-http:
    url: "https://mcp.example.com/mcp"   # HTTPS obligatoire
    headers:
      Authorization: "Bearer ${MCP_TOKEN}"
    tools:
      include: []     # [] = tous, sinon liste outils autorisés
      exclude: []     # outils à exclure
      ask: []         # outils qui demandent à chaque appel
      allow: []       # outils appelés sans carte
```

| Clé | Type | Requis | Description |
|-----|------|--------|-------------|
| `command` | `String` | stdio | Binaire à lancer |
| `args` | `Vec<String>` | stdio | Arguments |
| `env` | `Map<String,String>` | non | Variables d'env (avec `${VAR}` résolu depuis `.env`) |
| `require_approval` | `bool` | non | `true` = carte par appel |
| `url` | `String` | HTTP | URL endpoint MCP (HTTPS) |
| `headers` | `Map<String,String>` | non | Headers HTTP (avec `${VAR}`) |
| `tools.include` | `Vec<String>` | non | Outils à exposer ([] = tous) |
| `tools.exclude` | `Vec<String>` | non | Outils à cacher |
| `tools.ask` | `Vec<String>` | non | Outils qui affichent une carte à chaque appel, quoi que dise `require_approval` ; « toujours » n'est pas proposé |
| `tools.allow` | `Vec<String>` | non | Outils appelés sans carte (`exclude`, puis `ask`, l'emportent ; ignoré pour un plugin) |
| `network` | `bool` | non | stdio seulement : `false` = lancé sans aucun réseau, ou pas du tout (`true` par défaut) |

Quelle règle l'emporte, et ce qui se passe quand un droit est retiré : [droits des serveurs et des outils MCP](administration/mcp-permissions.md).

> **Préférer HTTP à stdio** : pas de mémoire locale, pas de processus à nous, isolation naturelle. Voir `docs/fr/contributing/security/threat-model-skills-mcp-memory.md`.

#### Client OAuth d'un serveur (`mcp_servers.<nom>.oauth`)

Pour un serveur `auth: oauth`, Neo enregistre par défaut lui-même un client chez le fournisseur (enregistrement dynamique). Les fournisseurs qui n'en offrent pas (**Gmail / Google Workspace** : `https://gmailmcp.googleapis.com/mcp/v1`) exigent un client créé à la main (type « Application Web », adresse de retour `<adresse publique>/api/mcp/oauth/callback`). On le déclare ici ; le secret n'est **jamais** dans la configuration : seul le nom de la variable (`.env` ou coffre).

```yaml
mcp:
  oauth:
    redirect_base: "https://neo.exemple.fr"
    allowed_hosts: [accounts.google.com, oauth2.googleapis.com, www.googleapis.com]
mcp_servers:
  gmail:
    url: "https://gmailmcp.googleapis.com/mcp/v1"
    auth: oauth
    oauth:
      client_id: "123-abc.apps.googleusercontent.com"
      client_secret_env: GMAIL_CLIENT_SECRET     # GMAIL_CLIENT_SECRET=… dans .env
      scope: "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/gmail.compose"
      offline: true                              # access_type=offline + prompt=consent
```

| Clé | Défaut | Description |
|-----|--------|-------------|
| `grant` | `authorization_code` | `authorization_code` (navigateur, PKCE, bouton « Autoriser ») ou `client_credentials` (aucun navigateur : « Autoriser » obtient le jeton tout de suite, il est redemandé à l'expiration ; pour un accès machine à machine, pas pour une boîte mail) |
| `client_id` | requis | Identifiant du client |
| `client_secret_env` | `null` | Nom de la variable du secret ; requis pour `client_credentials` |
| `scope` | `null` | Permissions demandées, séparées par des espaces |
| `offline` | `false` | Jeton de rafraîchissement durable (Google) ; `authorization_code` seulement |
| `token_url` | `null` | Point d'accès de jetons en https ; sinon découvert (son hôte doit être dans `mcp.oauth.allowed_hosts`) |
| `send_resource` | `true` | Envoie `resource` (RFC 8707) ; à couper si le fournisseur le refuse |

Au clic sur **Autoriser**, les hôtes que la connexion du serveur réclame sont ajoutés d'eux-mêmes à `mcp.oauth.allowed_hosts` (huit au plus, consigné au journal d'audit) : ajouter un serveur est un geste de l'administrateur, qui lui fait confiance pour désigner où se connecter (et où envoyer le secret du client). Les adresses privées restent refusées.

WebUI : Réglages → MCP, « Client OAuth » sous le serveur (`GET|PUT /api/mcp/servers/{nom}/oauth`, jamais de secret rendu, consigné `mcp.server.oauth_client`). Le champ masqué « Secret du client » range la valeur dans le coffre chiffré (`PUT /api/env`), sous `MCP_<SERVEUR>_CLIENT_SECRET` si aucun nom n'est donné ; le secret est pris en compte sans redémarrage. Le coffre exige une clé (`vault.key_file` : fichier en 0600 hors du dossier de données, contenant 32 octets en base64 ; ou la variable `NEO_VAULT_KEY`) ; une variable de même nom dans `.env` reste prioritaire. Un client déclaré ne réutilise pas les jetons d'un autre client et son secret n'est pas recopié avec les jetons.

### `plugins` — Plugins

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `[String]` | `[]` | Plugins toujours actifs, que l'interface ne peut pas désactiver |
| `disabled` | `[String]` | `[]` | Plugins jamais actifs ; cette liste gagne toujours |
| `app_activation` | `bool` | `true` | L'interface peut activer et désactiver un plugin installé |
| `install.enabled` | `bool` | `false` | L'interface peut installer depuis les sources de `install.sources` ; un plugin installé arrive désactivé |
| `clone_timeout_seconds` | `u64` | `300` | Délai de chaque étape Git d'une installation (1..3600) |

### `profiles` — Profils

Un profil n'est pas décrit dans ce fichier. Il a son propre dossier, `profiles/<nom>/`, avec sa personnalité (`SOUL.md`) et ses réglages (`config.yaml`). Le plus simple est de le créer dans l'interface, page **Agents**.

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

---

## Variables d'environnement (`.env`)

Fichier **0600**, jamais commité. Exemple :

```bash
# .env
OPEN_ROUTER_KEY=sk-or-v1-...
TAVILY_API_KEY=tvly-...
NOTES_API_KEY=...
MCP_TOKEN=...
```

Toute clé référencée par `*_env` ou `${VAR}` dans `config.yaml` **doit** exister ici.

---

## Priorité des sources

1. **Valeurs par défaut** de neo
2. **`config.yaml`** (fichier)
3. **Variables d'env** (pour secrets seulement, via `*_env` / `${VAR}`)
4. **CLI `neo config set`** → écrit dans `config.yaml` (atomique, backup `.bak`)

---

## Validation & diagnostic

```bash
# Vérifier que config.yaml se charge
neo config validate

# Voir le fichier (les clés n'y sont pas : elles sont dans .env)
neo config show

# Voir la valeur effective d'un réglage
neo config get tools.shell.timeout_s

# Changer une valeur (écrit dans config.yaml)
neo config set tools.shell.timeout_s 120
```

---

## Exemple : un serveur avec outils, web et tâches planifiées

```yaml
auth:
  allowed_logins: ["alice@example.com", "bob@example.com"]

providers:
  openrouter:
    kind: openai-compatible
    base_url: https://openrouter.ai/api/v1
    api_key_env: OPEN_ROUTER_KEY
models:
  rapide:
    provider: openrouter
    model: openai/gpt-4o-mini
default_provider: openrouter
default_model: rapide

tools:
  enabled: true
  network:
    mode: allowlist
    allow: ["@registries"]

web:
  search:
    provider: tavily
    api_key_env: TAVILY_API_KEY

cron:
  enabled: true
approvals:
  cron_mode: deny          # une tâche planifiée n'attend pas de carte

mcp:
  enabled: true
mcp_servers:
  notes:
    command: /usr/bin/python3
    args: ["/opt/mcp/notes.py", "--stdio"]
    env:
      API_KEY: "${NOTES_API_KEY}"
    require_approval: true
```

`tools.network` demande aussi un réglage du démon : voir [réseau et paquets](administration/network-and-packages.md).

---

## Clés obsolètes / refusées

| Clé | Raison | Remplacement |
|-----|--------|--------------|
| `tools.workspace_quota_mb` | Quota géré par `--quota-bytes` dans l'unité systemd du démon | `systemctl edit neo-tools` |
| `web.enabled` | N'existe pas | rien : les outils web suivent `tools.enabled` |
| `llm.api_key` | Secret en clair interdit | `llm.api_key_env` + `.env` |
| `mcp_servers.*.env` valeurs en clair | Secrets interdits | `${VAR}` résolu depuis `.env` |

---

## Pages liées

- [Outils isolés](administration/isolated-tools.md), [serveurs MCP](administration/mcp-servers.md), [dossiers de l'hôte](administration/host-folders.md)
- [Mode entreprise](enterprise.md), [haute disponibilité](high-availability.md)
- [Skills, MCP et mémoire](skills.md)
- [Modèles de menace](contributing/security/README.md)

## Outils MCP : par outil et par agent

Trois niveaux, du plus large au plus étroit ; un outil n'est proposé à un agent que si les trois le laissent passer.

1. **Par outil, pour tous** : `mcp_servers.<serveur>.tools.exclude: [outil, …]` (ou `include`). WebUI : Réglages › MCP, les interrupteurs sous chaque serveur (la liste vient du dernier « Tester »).
2. **Par agent, décidé par l'administrateur** : `mcp.agent_tools.<agent>: ["serveur/outil", "serveur/*"]`. Un agent absent de la table a tous les outils restants. WebUI : Réglages › MCP, « Limites et sécurité des serveurs MCP » (réglage JSON `mcp.agent_tools`) ; la carte de chaque agent (Réglages › Agents) en résume le résultat.
3. **Par agent, choisi par l'agent** : `tools.mcp_tools: ["serveur/outil", …]` dans la `config.yaml` du profil. Il ne fait que restreindre le niveau 2 (un outil que l'administrateur ne lui a pas donné reste absent) ; `[]` : aucun outil MCP. WebUI : constructeur d'agent › Serveurs MCP.

Les listes sont lues à la création d'une conversation : une conversation ouverte n'en reçoit pas de nouveaux. Elles sont rejugées à chaque appel : un outil retiré y est refusé aussi. Une liste illisible n'offre rien (jamais « tout »).

## Harnais sous un uid dédié (`engines`)

Par défaut, un harnais externe est lancé par le serveur, sous son uid, et seul un administrateur peut s'en servir. La section `engines:` (réservée à
un humain : plancher de l'outil `config`, jamais modifiable par l'agent) le fait tourner dans un démon à part, sous l'uid `neo-engine`, qui ne voit
ni le coffre, ni la base, ni les sessions du serveur.

```yaml
engines:
  sandbox: true                              # défaut false : le harnais tourne dans neo-toolrunner --engine
  socket: /run/neo/engine.sock       # défaut ; sous Kubernetes : /run/neo-engine/engine.sock
  allow_operators: false                     # true : les opérateurs (jamais les lecteurs) peuvent aussi s'en servir ; exige sandbox
```

- Avec `sandbox: true`, `command:` du provider est un **nom nu** (`claude`) cherché par le démon dans ses propres dossiers ; la CLI installée depuis l'application
  (sous les données du serveur) n'est pas utilisée. Installez-la pour l'uid `neo-engine` (voir `deploy/neo-engine.service`).
- Le dossier de travail est une racine déclarée **`rw`** du démon (`/etc/neo/engine-roots`, ou `--root`) correspondant au `cwd` de la session, sinon un
  espace privé par session. Une racine `ro` est refusée au harnais.
- `limits.timeout_secs` est plafonné à 7200 s dans ce mode (0 vaut 7200 s) ; `limits.memory_mb` fixe `NODE_OPTIONS` et le sous-cgroup en prend le quadruple (au moins 1 Gio).
- Installation : `sudo deploy/install.sh --engine` (VPS), `engine.enabled: true` du chart Helm (Kubernetes). Modèle de menace, limites et ce qui n'a pas été
  vérifié : `docs/fr/contributing/security/threat-model-engine.md`.
