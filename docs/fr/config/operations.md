# Exploiter le serveur

Mode de déploiement, base de données, sauvegardes, mises à jour et traces : les sections de `config.yaml` pour la personne qui exploite le serveur. [Toutes les sections](../config.md).

## `data_levels` — Quelles données vont à quel modèle

| Clé | Type | Défaut | Description |
|---|---|---|---|
| `data_levels.providers` | table | `{}` | Les données les plus sensibles que chaque fournisseur peut recevoir : `public`, `internal` ou `confidential`. Noms de la section `providers:` (le modèle de `llm:` est `default`). Absent : `public` |
| `data_levels.agents` | table | `{}` | Ce sur quoi un agent travaille (ses dossiers, ses fichiers), par nom d'agent. Absent : `public` |
| `data_levels.connectors` | table | `{}` | Ce à quoi un serveur MCP donne accès. Absent : `public` |
| `data_levels.folders` | table | `{}` | Ce que contient un dossier de l'hôte, par son nom dans `tools.roots`. Un agent prend le niveau de chaque dossier qu'il peut atteindre : tous, sauf si son `config.yaml` liste les siens. Absent : `public` |

Une conversation prend le niveau le plus haut de ce que son agent **peut** atteindre (ce qui est déclaré pour lui, et tout connecteur qu'il peut utiliser). On ne lui propose que les modèles dont le fournisseur atteint ce niveau, secours et routage automatique compris ; `models.allowed` s'applique toujours, la règle la plus stricte l'emporte. Quand aucun ne convient, le tour est refusé : rien ne part chez un autre fournisseur. Sans rien de déclaré, rien ne change. L'agent ne peut pas modifier ces clés. Le chat web affiche **Données internes** ou **Données confidentielles** sous la saisie d'une conversation dont le niveau dépasse le public.

La voix, les images et les vidéos produites par les outils de l'agent, les voix clonées et la relecture des skills suivent la même règle. De même la dictée et la lecture à voix haute de l'interface web, pour l'agent de la conversation ouverte (un client qui ne nomme aucun agent est tenu au niveau de l'agent `default`). Une réponse laissée sans aucun modèle, et un enregistrement ou une lecture refusés, sont au journal d'audit (`data_levels.refused`).

**Pas encore couvert** : la recherche par le sens ; les niveaux propres aux projets et dossiers partagés ; le niveau conservé par un travail confié à un autre agent ; ce qu'une conversation confidentielle laisse en mémoire ou dans la recherche des conversations passées ; l'inscription au journal d'un refus de voix clonée, d'image ou de vidéo.

## `deployment`, `database`, `audit`, `metrics`, `db_backup`, `retention`, `enterprise` — Modes de déploiement

`deployment.mode` vaut `personal` (défaut) ou `enterprise` (alias `corp`). Le mode ne change que des valeurs par défaut et
rend quelques garde-fous obligatoires ; le détail, les rôles par groupes, le cloisonnement des sessions et le RGPD sont dans
[enterprise.md](../enterprise.md). Toutes ces sections sont au **plancher de config**.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `deployment.private_hosts` | `[String]` | `[]` | Hôtes (`nom` ou `*.domaine`) qui doivent se résoudre en adresse privée ([réseau](../network.md)) |
| `deployment.mode` | `personal` \| `enterprise` | `personal` | Mode de déploiement |
| `database.url_env` | `String?` | `null` | Nom de la variable (`.env`) qui tient l'URL `postgres://…` : la base passe sur PostgreSQL, en haute disponibilité ([high-availability.md](../high-availability.md)) ; `null` : SQLite |
| `metrics.enabled` | `bool?` | `null` | `GET /metrics` (Prometheus) ; `null` : actif en `enterprise` seulement |
| `metrics.token_env` | `String?` | `null` | Nom de la variable (`.env`) d'un jeton `Authorization: Bearer` pour le scraper |
| `audit.enabled` | `bool` | `true` | Journal d'audit chaîné ; `false` n'a d'effet qu'en `personal` |
| `audit.retention_days` | `u32` | `365` | 0 : pour toujours ; en `enterprise`, 0 ou ≥ 30 (max 36500) |
| `audit.file` | `Path?` | `null` | Copie JSON Lines (chemin absolu), pour un SIEM |
| `db_backup.enabled` | `bool` | `false` | Copie cohérente de la base SQLite toutes les `interval_h` heures (sans effet sous PostgreSQL : `pg_dump`) |
| `db_backup.interval_h` | `u32` | `24` | 1..=720 |
| `db_backup.keep` | `u32` | `7` | Copies gardées (1..=365) |
| `db_backup.dir` | `Path?` | `null` | Chemin absolu ; défaut `<données>/backups/db` |
| `retention.sessions_days` | `u32` | `0` | Supprime les conversations inactives depuis N jours (0 : jamais ; sinon 7..=36500) ; les épinglées suivent `retention.pinned_days` |
| `retention.pinned_days` | `u32` | `0` | Supprime les conversations épinglées inactives depuis N jours (0 : l'épingle garde pour toujours ; sinon de `sessions_days`, qui doit être réglé, à 36500) |
| `retention.scheduled_days` | `u32` | `0` | Jours sans activité pour les conversations ouvertes par les tâches planifiées, à la place des autres durées, épinglées comprises (0 : comme les autres ; sinon 7..=36500) |
| `retention.agents` | `Map` | `{}` | Jours sans activité pour les conversations d'un agent, à la place de `sessions_days` |
| `retention.hold` | `List` | `[]` | Logins sous séquestre : aucune de leurs conversations n'est supprimée, et leur effacement est refusé ; `conversation:<id>` suspend une seule conversation ([détails](../enterprise.md#copies-de-la-base-et-conservation)) |
| `retention.hold_told` | `bool` | `false` | La personne sous séquestre le lit dans *Mon usage* |
| `retention.images_warn_mb` | `u32?` | `null` (5120) | Volume des images envoyées au serveur, en Mio, à partir duquel les administrateurs sont prévenus. Aucun nombre maximal : une image qu'une conversation gardée montre n'est jamais retirée ; celle que rien ne montre depuis 30 jours l'est |
| `enterprise.groups_header` | `String?` | `null` | En-tête des groupes posé par le proxy SSO (`x-forwarded-groups`) |
| `enterprise.group_roles` | `{admins, operators, readers}` | `[]` | Groupes de l'IdP par rôle ; le plus strict gagne |
| `enterprise.admins` | `[String]` | `[]` | Logins administrateurs (`*@domaine` accepté) |
| `enterprise.default_role` | `String` | `operator` | Rôle d'un login sans groupe reconnu |
| `enterprise.session_isolation` | `bool` | `true` | Chaque login ne voit que ses sessions (administrateurs : toutes) |
| `enterprise.rate_limit_per_min` | `u32` | `0` | Requêtes par minute et par login (0 : sans limite) |
| `enterprise.user_daily_tokens` | `u64` | `0` | Jetons par jour UTC et par login (0 : sans limite) |
| `enterprise.user_daily_usd` | `f64` | `0` | Dollars par jour UTC et par login (0 : sans limite) |
| `enterprise.user_monthly_tokens` | `u64` | `0` | Jetons par mois civil (UTC) et par login (0 : sans limite) |
| `enterprise.user_monthly_usd` | `f64` | `0` | Dollars par mois civil et par login (0 : sans limite) |
| `enterprise.group_limits` | `Map` | `{}` | Plafonds par groupe de l'IdP : `{"Developpeurs": {monthly_usd: 100}}` |
| `enterprise.company_message` | `String?` | `null` | Un mot de l'entreprise, en texte simple avec des adresses web, montré à tous dans l'*Aide*, avec `auth.contact` |
| `enterprise.group_turns` | `Map` | `{}` | Réponses qu'une personne peut avoir en cours, par groupe du fournisseur d'identité (0 : sans limite). Dans plusieurs groupes, le plus haut ; dans aucun, `tools.max_turns_per_person` |
| `enterprise.group_agents` | `Map` | `{}` | L'agent avec lequel une nouvelle conversation commence, par groupe, quand la personne n'en choisit pas : `{"Support": "helpdesk"}`. Dans plusieurs groupes, le premier par nom de groupe dont elle peut utiliser l'agent. |
| `enterprise.code_access` | `List` | absent | Qui peut utiliser le mode Code : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-utiliser-le-mode-code)) |
| `enterprise.shared_token_access` | `List` | non défini | Qui peut utiliser le jeton GitHub ou GitLab du serveur en mode Code ([détails](../enterprise.md#qui-peut-utiliser-le-jeton-du-serveur)) |
| `enterprise.workflow_access` | `List` | non défini | Qui peut lancer le mode Matrix et les workflows : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-lancer-le-mode-matrix-et-les-workflows)) |
| `enterprise.room_access` | `List` | non défini | Qui peut utiliser les salons : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-utiliser-les-salons)) |
| `enterprise.computer_access` | `List` | non défini | Qui peut faire contrôler un ordinateur par l'agent : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-faire-contrôler-un-ordinateur)) |
| `enterprise.chat_access` | `List` | non défini | Qui peut utiliser neo depuis Slack et Teams : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-utiliser-slack-et-teams)) |
| `enterprise.api_key_access` | `List` | non défini | Qui peut créer et utiliser des clés d'API : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-avoir-des-clés-dapi)) |
| `enterprise.share_access` | `List` | non défini | Qui peut créer des liens de partage : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-créer-des-liens-de-partage)) |
| `enterprise.agent_access` | `Map` | `{}` | Qui peut utiliser un agent, par nom : logins, `*@domaine`, `group:<nom>` ([détails](../enterprise.md#qui-peut-utiliser-un-agent)) |
| `enterprise.user_limits` | `Map` | `{}` | Plafonds propres à un login : `{"chef@example.com": {daily_usd: 50}}` |
| `enterprise.scim.enabled` | `bool` | `false` | Provisionnement SCIM 2.0 sur `/scim/v2` ([enterprise.md](../enterprise.md)) |
| `enterprise.scim.token_env` | `String?` | `null` | Nom de la variable (`.env`) du jeton Bearer de l'IdP (≥ 16 caractères) |
| `enterprise.scim.require_provisioned` | `bool` | `false` | Seuls les logins provisionnés et actifs entrent (`enterprise.admins` toujours) |

## `backup.full` — Copies complètes hors du serveur

L'archive de `neo backup`, faite à intervalle régulier, chiffrée et envoyée vers S3, Azure Blob Storage, Google Cloud Storage ou un dossier monté. Fonctionnement et restauration : [Reprise après sinistre](../recovery.md#les-copies-faites-par-neo-hors-du-serveur).

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Copies programmées (`neo backup --send` n'exige que `to`) |
| `to` | `String?` | `null` | `s3://`, `azure://compte/conteneur`, `gs://`, ou le chemin absolu d'un dossier |
| `endpoint` | `String?` | `null` | Adresse d'un stockage compatible S3 (`https://`) |
| `region` | `String` | `us-east-1` | Région S3 |
| `key_env` | `String?` | `null` | Variable qui contient la clé de chiffrement (32 caractères au moins) |
| `key_kept_apart` | `bool` | `false` | Exigé avec `key_env` : vous gardez les clés loin des copies |
| `interval_h` | `u32` | `24` | 1..=720 |
| `keep_days`, `keep_weeks`, `keep_months` | `u32` | `7`, `4`, `6` | Copies gardées |
| `delete` | `bool` | `true` | `false` : neo ne supprime jamais |
| `verify_every` | `u32` | `7` | Une copie sur ce nombre est reprise et vérifiée (0 : jamais) |

## `backup` — Sauvegarde vers un dépôt Git privé

Une copie de **la configuration, des profils et des skills** dans un dépôt Git privé (GitHub, GitLab, Gitea…), à la demande
(Réglages › Système › Sauvegarde) ou toutes les `interval_h` heures. Ni `.env`, ni le coffre, ni les jetons MCP, ni la base de
conversations (pour celle-ci : `neo backup`).

Un fichier dont le texte ressemble à un secret (clé d'API, jeton, clé privée)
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

## `update` — Mises à jour

Une vérification périodique de la dernière release GitHub : une nouvelle version est notée dans le **journal** (événement
`update.available`, une fois par version, utilisable par `automations` et `webhooks`).

Avec `auto_install`, la version est installée
quand le serveur est **inactif** (aucun tour, aucun client connecté depuis `idle_min` minutes) : c'est le script de `neo update`
(celui embarqué dans ce binaire ; sommes de contrôle de la release vérifiées), suivi d'un redémarrage propre.

Sous Linux, il faut que
l'utilisateur du service puisse installer (root, ou `sudo` sans mot de passe), ou que le [service de mise à jour](../installation/vps-linux.md#depuis-les-réglages)
soit activé : le service livré n'a pas ces droits à lui seul.

Là où le serveur ne peut pas installer (ce cas, une image Docker, un sandbox Docker), rien n'est tenté : avec
`auto_install`, chaque nouvelle version est notée en `update.failed` avec la marche à suivre, et les réglages l'affichent au
lieu du bouton d'installation. `neo update` refuse aussi dans une image ou un sandbox Docker.

Sans `check`, aucune requête ne sort. Réglages › Système › Mises à jour : vérifier maintenant, installer.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `check` | `bool` | `false` | Interroge `api.github.com` périodiquement |
| `auto_install` | `bool` | `false` | Installe seul quand le serveur est inactif (exige `check`) |
| `repo` | `String` | `NikkoAKstd/neo` | `proprietaire/depot` des releases |
| `check_interval_h` | `u32` | `168` | Heures entre deux vérifications (1..=720) |
| `idle_min` | `u32` | `10` | Minutes d'inactivité avant l'installation (5..=1440) |
| `window` | `String?` | `null` | Fenêtre de maintenance (UTC) : `03:00` ou `sun 03:00`, [redémarrages](../administration/restarts.md) |

## `telemetry` — Traces et export OpenTelemetry

Chaque tour est tracé : appels modèle, outils, approbations, nouvelles tentatives, sous-agents. Les traces restent dans la base locale ; sans `otlp_endpoint`, rien ne sort. Ce qui est enregistré, comment le lire et les limites : [tracing.md](../tracing.md). Plancher de config : l'agent ne peut pas changer ces réglages.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `traces` | `bool` | `true` | Garder les traces dans la base locale |
| `sample_percent` | `u32` | `100` | Part des tours tracés (0..=100) ; `0` coupe le traçage |
| `retention_days` | `u32` | `7` | Les spans locaux, et les segments qui les relient, sont supprimés au-delà (1..=365) |
| `max_spans_per_trace` | `u32` | `1000` | Spans d'un tour au plus (10..=10000) |
| `otlp_endpoint` | `String?` | `null` | Base d'un collecteur (`https://collector:4318`), pour exporter les spans ; `http://` seulement vers le loopback |
| `headers` | `Map` | `{}` | En-têtes envoyés au collecteur (jeton, locataire) ; `${NAME}` est remplacé par un secret |
| `service_name` | `String` | `neo` | Attribut `service.name` |
| `timeout_s` | `u32` | `5` | Délai d'un envoi (1..=60) |
