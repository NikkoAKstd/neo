# Modes de déploiement : `personal` et `enterprise`

Neo se déploie dans l'un de deux modes (`deployment.mode` dans `config.yaml`) :

- **`personal`** (défaut) : un opérateur, éventuellement quelques proches de confiance. Rien ne contraint l'usage
  individuel : tout le monde voit toutes les sessions, aucun quota par personne, aucune limite de requêtes.
- **`enterprise`** (alias `corp`) : une organisation. Chaque login ne voit que ses conversations, les rôles viennent
  des groupes de l'IdP, le journal d'audit est obligatoire, `/metrics` est actif et les plafonds par login s'appliquent.

Le mode ne change que des **valeurs par défaut** et rend **obligatoires** quelques garde-fous. Tout ce qui sert aussi à
une personne seule (langue anglaise, journal d'audit, copies de la base, conservation des conversations, métriques)
existe dans les deux modes.

| | `personal` | `enterprise` |
|---|---|---|
| Interface en français / anglais | oui | oui |
| Copies périodiques de la base (`db_backup`) | opt-in | opt-in (recommandé) |
| Conservation des conversations (`retention`) | opt-in | opt-in |
| Journal d'audit (`audit`) | actif, désactivable | **toujours actif**, rétention 0 ou ≥ 30 jours |
| Métriques Prometheus (`/metrics`) | opt-in | actives par défaut |
| Sessions de chaque login | toutes visibles | **chacun voit les siennes** (administrateurs : toutes) |
| Rôles | `auth.readers` / `auth.operators` | les mêmes, **plus** les groupes de l'IdP et `enterprise.admins` |
| Limite de requêtes par login | non | `enterprise.rate_limit_per_min` |
| Plafonds de jetons / dollars par login | non | `enterprise.user_daily_*`, `enterprise.user_limits` |
| Provisionnement SCIM 2.0 | non | `enterprise.scim` |
| Page Réglages › Organisation | oui (administrateurs) | oui (administrateurs) |

Toutes ces sections sont au **plancher de config** : l'outil `config` de l'agent ne peut pas les modifier. Un
redémarrage applique un changement.

## Passer en mode entreprise

Prérequis : un **proxy d'authentification SSO** devant le serveur (oauth2-proxy avec Okta, Entra ID, Keycloak… — le
mode Ingress de [kubernetes-options.md](installation/kubernetes-options.md)), qui pose l'identité (`auth.identity_header`) et, si possible, les
groupes.

```yaml
auth:
  allowed_logins: ["*@example.com"]
  identity_header: x-forwarded-email

deployment:
  mode: enterprise

enterprise:
  groups_header: x-forwarded-groups      # oauth2-proxy : ajoutez « groups » à OAUTH2_PROXY_SCOPE
  group_roles:
    admins: ["neo-admins"]
    operators: ["neo-users"]
    readers: ["auditeurs"]
  admins: ["dsi@example.com"]            # pour démarrer, ou sans IdP qui transmet les groupes
  default_role: operator                 # un login sans groupe reconnu
  rate_limit_per_min: 600
  user_daily_usd: 10.0
  user_limits:
    "chef@example.com": { daily_usd: 50.0 }

audit:
  retention_days: 400
  file: /var/log/neo/audit.jsonl # pour un SIEM (facultatif)

metrics:
  token_env: NEO_METRICS_TOKEN        # jeton du scraper Prometheus, dans .env

db_backup:
  enabled: true
  keep: 14

retention:
  sessions_days: 365
```

### Rôles

Les trois rôles sont ceux de `auth` : **administrateur** (tout), **opérateur** (converse et lance des tâches, sans config,
secrets, providers, MCP, plugins ni profils) et **lecteur** (lecture seule). En mode entreprise :

1. un login listé dans `auth.readers` / `auth.operators` ne peut jamais monter au-dessus de ce rôle ;
2. un login de `enterprise.admins` est administrateur ;
3. sinon, ses groupes décident : le rôle **le plus strict** parmi ses groupes reconnus (`readers` l'emporte sur
   `operators`, qui l'emporte sur `admins`) ;
4. sans groupe reconnu : `default_role` (`operator` par défaut ; un administrateur se déclare, il ne se devine pas).

Les groupes sont lus à la connexion (WebUI ou CLI), **seulement sur une connexion loopback** (le proxy), et retenus en
base : une requête qui ne passe que par un jeton garde le rôle de la dernière connexion.

### Cloisonnement des conversations

Chaque session créée retient son **propriétaire** (le login qui l'a ouverte), dans les deux modes. En mode entreprise
avec `session_isolation: true` (défaut) :

- la liste des sessions, la recherche plein texte et l'outil `session_search` de l'agent ne montrent que les
  conversations du login ;
- reprendre, lire, modifier, exporter ou supprimer la session d'un autre est refusé (403 en REST, erreur en
  WebSocket), et le refus est **audité** ;
- la copie d'une conversation (*Bifurquer*) appartient à la même personne que l'original ;
- un téléphone n'est prévenu que des conversations de sa personne. Un appareil abonné avant cette règle ne reçoit rien tant
  qu'elle n'y a pas ouvert une fois Réglages › Apparence ;
- les administrateurs voient tout, mais ne sont pas prévenus des conversations des autres ;
- une session sans propriétaire (créée avant la mise à jour, ou par une tâche de l'équipe) reste visible de tous ; pour
  les autres, voir [Les tâches](#les-tâches--au-nom-de-qui-elles-travaillent).

Pour confier le travail d'un collaborateur qui part : Réglages › Organisation, menu de la personne, **Confier son
travail à…**, ou `POST /api/users/{login}/transfer?to={autre login}`. Ses conversations, ses artefacts et leurs dossiers
changent de main ; l'historique d'un artefact garde qui a écrit chaque version. Ce que les agents ont retenu de la
personne ne la suit pas. Pour répartir le travail entre plusieurs personnes, **Confier ses conversations à…** et **Confier ses artefacts à…** (ou `&only=conversations`, `&only=artifacts`) déplacent une part à la fois. La personne qui reprend reçoit une notification, sur les appareils où elle les a autorisées, qui dit de qui vient le travail et combien. Une conversation reprise dit en tête de qui elle vient, et un artefact repris le dit à côté de sa date.

### Les tâches : au nom de qui elles travaillent

Une tâche planifiée et une tâche du Kanban ont un **propriétaire** : la personne qui l'a créée, ou qui parlait à l'agent qui l'a créée (Oracle compris). Le propriétaire vient de la connexion, jamais de la requête ni de l'agent.

- La tâche travaille **en son nom** : son rôle, son budget du jour, sa mémoire quand les résultats sont privés ; les demandes d'accord lui parviennent et les conversations de la tâche sont les siennes.
- **Qui lit les résultats** se choisit sur la tâche : son propriétaire seulement (par défaut pour les tâches planifiées) ou l'équipe (par défaut sur le tableau). Les conversations d'une tâche partagée avec l'équipe sont lues par tous et écrites par son seul propriétaire.
- **Quelqu'un d'autre qui change ce que fait une tâche** (consigne, modèle, fournisseur ou destination) la reprend à son nom : elle ne tourne jamais avec les comptes d'une personne dont les mots ont été réécrits. Seuls son propriétaire ou un administrateur la lancent ou la reprennent.
- **Les tâches de l'équipe** n'ont pas de propriétaire et travaillent avec l'identité du serveur. Seul un administrateur en crée une (`"owner": "team"`) ou donne une tâche à l'équipe. Les tâches antérieures à cette règle sont à l'équipe et tournent comme avant ; la page Récurrences propose de leur donner un propriétaire.
- **Confier** : le propriétaire ou un administrateur propose une tâche à quelqu'un, qui doit accepter (boutons sur la tâche, ou `POST …/owner` et `…/owner/accept` sous `/api/cron/jobs/{id}` et `/api/plugins/kanban/tasks/{id}`).
- **Quand le compte du propriétaire est fermé**, ou passe en lecture seule, ses tâches sont aussitôt mises en pause et les administrateurs prévenus : audit `task.paused`, et les webhooks qui demandent l'événement `task.paused` (`webhooks.targets`). Une tâche qui n'a pas tourné, budget compris, dit pourquoi.

En mode `personal`, rien ne change.

### Mémoire : celle de l'équipe et celle de chacun

En mode entreprise, les agents tiennent deux sortes de mémoire :

- **`MEMORY.md` est celle de l'équipe** : projets, outils, conventions. Les conversations de tout le monde s'en servent.
- **`USER.md` est propre à chaque personne** : ce qu'un agent apprend sur quelqu'un ne sert que dans ses propres
  conversations, quel que soit l'agent. La page Mémoire et la recherche ne montrent que le vôtre ; un administrateur a
  aussi le sien, pas une vue sur celui des autres.

Une conversation sans propriétaire (tâche de l'équipe) n'utilise que la mémoire de l'équipe. De même pour
la commande `neo` lancée sur le serveur lui-même, qui n'a pas de login.

Les fichiers sont dans `<données>/people/<empreinte du login>/USER.md`, lisibles par le seul compte du serveur. Ils sont
dans les archives de `neo backup`, pas dans la copie envoyée vers un dépôt Git. La revue périodique
(`memory.consolidation`) ne relit que la mémoire de l'équipe.

**Quand vous passez au mode entreprise**, ou mettez à jour un serveur qui y est déjà, l'ancien `memories/USER.md`, commun
à tous, n'est plus donné aux agents. Rien ne le supprime : regardez ce qu'il contient, déplacez ce qui concerne l'équipe
dans `MEMORY.md`, puis supprimez-le. Une conversation ouverte avant garde la mémoire de son départ ; les nouvelles suivent
la règle ci-dessus.

Un service de mémoire externe (`memory.provider: http`) reçoit l'identifiant de la conversation, pas celui de la
personne : neo ne peut pas séparer ce qu'il renvoie. Avec `sync_turns`, n'en branchez qu'un qui sépare les conversations.

### Outils d'agent réservés à l'administrateur

Ce que l'API REST refuse à un opérateur, son agent ne le fait pas non plus : les outils `config`, `profile_create`,
`profile_update`, `project_share` et `plugin_install` n'aboutissent que si le **propriétaire de la session** est
administrateur (le refus est dit à l'agent, et compté dans `neo_access_denied_total`).

Il en va de même des modèles
servis par un harnais externe (`engine-*`), qui tourne sous l'uid du serveur : seul `engines.sandbox: true` (démon `neo-toolrunner --engine`,
uid dédié `neo-engine`) permet, avec `engines.allow_operators: true`, de les ouvrir aux **opérateurs** (jamais aux lecteurs) ; voir
`docs/fr/contributing/security/threat-model-engine.md`. Une session sans propriétaire (créée par le serveur) n'est pas concernée.

### Limites et plafonds par login

- `rate_limit_per_min` : requêtes REST et messages WebSocket par minute et par login ; au-delà, **429**.
- `user_daily_tokens` / `user_daily_usd` : consommation par jour UTC et par login (le propriétaire de la session),
  sous-agents compris. Le plafond atteint, un nouveau tour est refusé avec un message. `user_limits` donne un plafond
  propre à un login ou à un domaine (`*@example.com`) ; l'entrée exacte l'emporte.
- `user_monthly_tokens` / `user_monthly_usd` : de même par mois civil (UTC).
- `group_limits` : plafonds d'un groupe de l'IdP (`{"Developpeurs": {monthly_usd: 100}}`). Dans plusieurs groupes, le plus haut s'applique ; il remplace le défaut, et un plafond posé sur le login vaut aussi, le plus strict gagnant. Le message et *Réglages › Usage › Mon usage* nomment le groupe. Un bandeau prévient à partir de 80 %.
- Le bilan du mois (*Réglages › Consommation*) montre aussi aux administrateurs ce que chaque personne et chaque groupe ont dépensé ; une personne de plusieurs groupes compte dans chacun. Il n'est pas ventilé par agent.
- Les plafonds globaux de `budget` s'appliquent toujours en plus.

Un login peut être **désactivé** (Réglages › Organisation, ou `POST /api/users/{login}/disable`) : il est refusé

Dans *Réglages › Organisation › Utilisateurs*, **Préparer son départ**, au menu d'une personne, montre ce qu'elle a : conversations, artefacts, tâches planifiées, tâches du Kanban non terminées, liens de partage, clés d'API, comptes Slack et Teams liés et connexions à des services (des nombres et des noms seulement, aucun contenu ; `GET /api/users/{login}/departure`). **Effacer ses données** dit d'abord ce qui sera supprimé et propose de le confier ; après une désactivation ou un effacement, neo nomme les connexions GitHub ou GitLab qu'il a retirées, à révoquer là-bas aussi.
(403) même si l'IdP l'admet encore. **L'effet est immédiat** : ses onglets et terminaux ouverts sont déconnectés, et
les agents au travail dans ses conversations s'arrêtent avant leur prochain appel d'outil. Un changement de rôle ou un
transfert de conversations déconnecte le login de la même façon : il revient avec ce qu'il a désormais. Un administrateur ne
peut pas se désactiver lui-même. Désactiver **ferme aussi ce qui survivrait au compte** : les liens qu'il a partagés, et les liens vers ses conversations, cessent de fonctionner et leurs copies sont effacées ; ses connexions GitHub et GitLab sont retirées du coffre (révoquez aussi l'accès chez GitHub ou GitLab : neo ne le leur demande pas). Un compte réactivé refait ses liens et se reconnecte.

À qui appartient chaque sorte de données, et où c'est appliqué : [Isolation entre comptes](contributing/tenant-isolation.md).

### Qui peut utiliser un agent

Chaque agent est ouvert à tout le monde, sauf si `enterprise.agent_access` lui donne une liste :

```yaml
enterprise:
  agent_access:
    rh: ["group:RH", "ann@example.com"]   # logins, *@domaine, groupes de l'annuaire
    finance: []                           # administrateurs seuls
```

Pour qui n'est pas sur la liste, l'agent n'existe pas : il n'est pas listé, aucune conversation ne peut être ouverte avec lui (interface, API, Slack ou Teams), une requête REST qui le nomme (`?profile=`, `/api/profiles/<nom>`, `profile` dans le corps) répond « introuvable », ses projets et les fichiers de leurs dossiers n'existent pas, la recherche dans la mémoire l'ignore, et ses tâches planifiées ou Kanban pour lui ne s'exécutent pas. Un salon n'est ouvert qu'à ceux qui peuvent utiliser **tous** ses agents. L'accès est revérifié à chaque tour : qui quitte un groupe garde ses anciennes conversations en lecture et ne peut plus y écrire. Les administrateurs gardent accès à tout. `neo doctor` signale une liste qui nomme un agent ou un groupe inconnu, ou sur laquelle ne figure personne qui s'est connecté. Il fait de même pour les listes des fonctionnalités ci-dessous (une liste vide n'est pas signalée : elle veut dire les administrateurs seuls).

**Pas encore protégé** : un autre agent qui a le même dossier, ou un terminal, peut lire les fichiers d'un projet fermé ; les listes d'artefacts, de tâches et le tableau ne montrent d'un agent fermé que ce qui est à vous ; la liste des espaces partagés écarte les agents fermés. Oracle refuse de confier ou de montrer le travail d'un agent de travail fermé à la personne qui demande , et sa page web en écarte le travail ; ses notes et sa synthèse ne sont pas vérifiées. Ne comptez pas sur cette seule liste pour des données qu'un tiers ne doit jamais voir.

### Qui peut utiliser le mode Code

`enterprise.code_access: ["group:Devs", "ann@example.com"]` réserve le mode Code à une liste (absent : tout le monde ; `[]` : administrateurs seuls). Pour les autres, le menu Code n'est pas là, aucune session de code ne peut être ouverte, et un tour dans une session de code ouverte avant est refusé.

Pour voir ce qu'une personne peut utiliser : Paramètres › Organisation, le menu de la personne, **Voir ses agents** (`GET /api/users/{login}/access`, réservé aux administrateurs).

### Qui peut utiliser le jeton du serveur

`enterprise.shared_token_access: ["group:Devs"]` réserve à une liste le jeton GitHub ou GitLab du serveur (le secret nommé dans `code`), en mode Code (absent : tout le monde ; `[]` : les administrateurs seuls). Les autres [se connectent avec leur compte](web/code.md) : sans cela, aucun dépôt n'est listé, lu ni suivi pour eux. Cela ne couvre pas un jeton donné aux outils d'un agent par `tools.credentials` ou par un serveur MCP.

### Qui peut avoir des clés d'API

`enterprise.api_key_access: ["group:Devs"]` réserve les [clés d'API](api.md) à une liste (absent : tout le monde ; `[]` : les administrateurs seuls). Les autres n'en créent pas, et leurs clés existantes sont refusées ; elles remarchent si la personne revient dans la liste.

### Qui peut faire contrôler un ordinateur

`enterprise.computer_access: ["group:Support"]` réserve le [contrôle d'un ordinateur](computer-use.md), sur le bureau isolé ou sur l'ordinateur prêté par la personne, à une liste (absent : tout le monde ; `[]` : les administrateurs seuls). Pour les autres, l'outil de l'agent refuse et ne fait rien. La règle regarde le propriétaire de la conversation.

### Qui peut lancer le mode Matrix et les workflows

`enterprise.workflow_access: ["group:Devs"]` réserve le mode Matrix et les workflows à une liste (absent : tout le monde ; `[]` : les administrateurs seuls). Pour les autres, l'agent est refusé quand il essaie d'en lancer ou d'en reprendre un, et rien ne s'exécute. Une exécution déjà en cours n'est pas arrêtée.

### Qui peut utiliser les salons

`enterprise.room_access: ["group:Devs"]` réserve les salons à une liste (absent : tout le monde ; `[]` : les administrateurs seuls). Pour les autres, la page Salons dit pourquoi elle est fermée, aucun salon n'est listé ni ouvert, et leurs tâches planifiées ne publient rien dans un salon. Les messages des webhooks et des tableaux, configurés par un administrateur, ne sont pas concernés.

### Qui peut utiliser Slack et Teams

`enterprise.chat_access: ["group:Devs"]` réserve neo dans [Slack et Teams](chat.md) à une liste (absent : tout le monde ; `[]` : les administrateurs seuls). Les autres en sont avertis et rien ne s'exécute, même par un bouton d'approbation qu'ils pressent.

### Qui peut utiliser Oracle

Le menu n'affiche pas Code, Oracle, Salons, Tâches ni Récurrentes à qui n'y a pas droit.

`enterprise.kanban_access: ["group:Devs"]` réserve le Kanban à une liste (absent : tout le monde ; `[]` : administrateurs seuls). Les autres reçoivent un refus de sa page et des outils de l'agent sur le tableau, et leurs tâches ne s'exécutent plus : elles attendent une personne.

`enterprise.oracle_access: ["group:Devs"]` réserve [Oracle](oracle.md) à une liste (absent : tout le monde ; `[]` : administrateurs seuls). Pour les autres, la page dit pourquoi elle est fermée, et la conversation d'Oracle ne peut être ni lue ni écrite. Ce qu'Oracle fait de lui-même (briefs, passage de nuit, travaux confiés) n'est pas concerné.

### Qui peut utiliser les tâches planifiées

`enterprise.cron_access: ["group:Devs"]` réserve les [tâches planifiées](config/automation.md) à une liste (absent : tout le monde ; `[]` : administrateurs seuls). Pour les autres, la page dit pourquoi elle est fermée, l'agent ne peut ni lire ni préparer de tâche, et les tâches dont ils sont propriétaires sont sautées tant qu'ils ne sont pas de retour sur la liste. Les tâches de l'équipe, sans propriétaire, continuent.

### Qui peut créer des liens de partage

`enterprise.share_access: ["group:Support"]` réserve les [liens de partage](web/chat.md) à une liste (absent : tout le monde ; `[]` : les administrateurs seuls). Les autres n'en créent pas, et les liens qu'ils avaient créés ne s'ouvrent plus ; ils se rouvrent si la personne revient dans la liste.

*Réglages › Organisation* montre aux administrateurs les fonctionnalités réservées à une liste, et pour qui.

## Provisionnement SCIM 2.0

L'IdP (Okta, Entra ID, Keycloak, OneLogin…) peut créer, désactiver et ranger les logins dans des groupes par SCIM 2.0,
au lieu d'attendre leur première connexion. Un collaborateur qui part est coupé **dès** que l'IdP le désactive, même si
sa session SSO court encore.

```yaml
enterprise:
  scim:
    enabled: true
    token_env: NEO_SCIM_TOKEN         # dans .env : un jeton aléatoire d'au moins 16 caractères
    require_provisioned: true            # seuls les logins provisionnés et actifs entrent
```

- **Point d'entrée** : `https://<hôte>/scim/v2` ; authentification `Authorization: Bearer <jeton>` (« HTTP Header » /
  « OAuth Bearer Token » dans l'IdP). Ces routes ne passent pas par le SSO : avec oauth2-proxy, laissez-les passer
  (`OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/scim/`) ; le jeton les protège.
- **Utilisateurs** (`/Users`) : `userName` est le login (l'adresse que transmet le proxy SSO) et doit être admis par
  `auth.allowed_logins`. `active: false` désactive ; `DELETE` désactive et retire des groupes, **sans effacer** les
  conversations (l'effacement RGPD reste `DELETE /api/users/{login}`). Un login déjà venu se connecter est adopté
  avec ses sessions. `userName` ne change pas : un renommage est refusé (`mutability`) ; déprovisionnez puis
  reprovisionnez.
- **Groupes** (`/Groups`) : leurs noms (`displayName`) comptent comme les groupes de l'en-tête du proxy pour
  `enterprise.group_roles`. Un changement de groupe s'applique à la requête suivante du login.
- **Pris en charge** : création, lecture, remplacement (`PUT`), `PATCH` (y compris la forme d'Entra ID, `"False"` en
  texte et `members[value eq "…"]`), suppression, pagination, filtres `eq` sur `userName`, `externalId`, `id` et
  `displayName`. Pas de `bulk`, ni de tri, ni d'ETag (annoncé dans `/ServiceProviderConfig`).
- `require_provisioned: true` : un login que l'IdP n'a pas provisionné est refusé (403), sauf ceux de
  `enterprise.admins` (pour ne jamais s'enfermer dehors).
- Chaque opération est **auditée** sous l'acteur `scim` (`scim.user.create`, `scim.group.patch`…) ; un jeton faux,
  `scim.auth` refusé.

Quand l'annuaire désactive ou supprime une personne qui a encore un travail en cours, des tâches planifiées ou des tâches Kanban non terminées, les administrateurs sont prévenus : entrée d'audit `account.work_left`, fil d'activité, webhooks, et notification sur les appareils de ceux nommés dans `enterprise.admins`. Rien n'est confié tout seul : voir « Préparer son départ » ci-dessus.

## Journal d'audit

Le serveur note qui a fait quoi : connexions (`auth.login`), chaque écriture REST (`rest.POST /api/…` avec son statut),
chaque méthode WebSocket qui change quelque chose (`ws.turn.start`, `ws.approval.respond` avec le choix…), chaque refus
(`denied`), et les actions d'administration (`user.disable`, `user.purge`, `audit.export`, `db_backup.manual`…). **Aucun
contenu** de conversation n'y entre.

- Stocké en base (table `audit_log`), chaque ligne **chaînée** à la précédente par une empreinte SHA-256 : une ligne
  modifiée ou supprimée au milieu se détecte (`GET /api/audit/verify`, bouton « Vérifier la chaîne »).
- `audit.file` : une copie JSON Lines, une ligne par événement, à faire suivre par votre agent de logs.
- `GET /api/audit?actor=&action=&before_id=&limit=` pour lire, `GET /api/audit/export` pour tout exporter (JSONL).
- `audit.retention_days` : les lignes plus anciennes sont supprimées chaque heure (la chaîne reste vérifiable à partir
  de la plus ancienne gardée).

En mode personnel, le journal est actif par défaut (utile pour savoir ce qu'un agent a fait en votre absence) ;
`audit.enabled: false` le coupe.

## Métriques Prometheus

`GET /metrics` (format texte Prometheus), actif en entreprise, opt-in en personnel (`metrics.enabled: true`). Lecture
réservée à un administrateur ou, pour un scraper, à `Authorization: Bearer <jeton>` avec le jeton nommé par
`metrics.token_env`. Aucune étiquette ne porte de login ni de contenu.

| Métrique | Type | Description |
|---|---|---|
| `neo_info{version,mode}` | gauge | Version et mode |
| `neo_http_requests_total{status}` | counter | Requêtes HTTP par classe de statut (`2xx`…) |
| `neo_ws_connections` | gauge | Connexions WebSocket ouvertes |
| `neo_running_turns` | gauge | Tours en cours |
| `neo_turns_total{outcome}` | counter | Tours terminés (`ok`, `error`, `interrupted`) |
| `neo_turn_duration_seconds` | histogram | Durée des tours |
| `neo_waiting_turns` | gauge | Messages qui attendent une place de réponse |
| `neo_turn_wait_seconds` | histogram | Temps qu'un tour a attendu sa place (0 quand une était libre) |
| `neo_turns_refused_total{reason}` | counter | Messages refusés : file pleine (`queue_full`) ou mémoire (`memory`) |
| `neo_tokens_total{direction}` | counter | Jetons d'entrée et de sortie |
| `neo_tool_calls_total`, `neo_tool_errors_total` | counter | Appels d'outils |
| `neo_access_denied_total`, `neo_rate_limited_total` | counter | Refus de rôle / cloisonnement, 429 |
| `neo_audit_events_total` | counter | Entrées d'audit écrites |
| `neo_db_backups_total`, `neo_db_backup_failures_total` | counter | Copies de la base |
| `neo_db_errors_total` | counter | Opérations de la base en échec (disque plein, fichier abîmé, connexion perdue) ; le journal dit lesquelles |
| `neo_sessions_purged_total` | counter | Sessions supprimées par la rétention |

Pour les traces, voir `telemetry` (OpenTelemetry) dans [`telemetry`](config/operations.md#telemetry--traces-et-export-opentelemetry).

## Copies de la base et conservation

- `db_backup` : une copie **cohérente** de la base SQLite (`VACUUM INTO`, sans arrêter le serveur) toutes les
  `interval_h` heures, dans `dir` (défaut `<données>/backups/db`), fichiers `neo-<date>.db` en mode 0600, les
  `keep` dernières gardées. « Copier la base maintenant » dans Réglages › Organisation, ou `POST /api/db-backup`.
  Restaurer : arrêter le serveur, remplacer `neo.db` par une copie, redémarrer. Sur Kubernetes, placez `dir` sur un
  volume sauvegardé (snapshot) : la copie est locale. Sur PostgreSQL ([haute disponibilité](high-availability.md)),
  ces copies sont désactivées : sauvegardez la base avec `pg_dump` ou les sauvegardes de l'offre gérée.
- `retention.sessions_days` : les conversations **sans activité** depuis ce nombre de jours sont supprimées (chaque
  heure, par lots) ; les sessions en cours ne le sont jamais, et les **épinglées** seulement selon `retention.pinned_days`.
- Avant de changer une durée, un administrateur peut voir dans Réglages › Organisation combien de conversations la règle en vigueur supprime dans les 7 jours. Chaque personne voit le nombre des siennes dans Réglages › Usage, sous **Mon usage**.
- `retention.pinned_days` : les conversations épinglées ont leur propre durée, au moins égale à la précédente ; sans elle (0), l'épingle garde pour toujours.
- `retention.agents: { rh: 180 }` donne aux conversations d'un agent leur propre durée, plus courte ou plus longue, même quand `sessions_days` vaut 0. Une épinglée attend toujours au moins `pinned_days`.
- `retention.hold: ["ann@example.com"]` place des personnes sous séquestre, par exemple le temps d'un litige : leurs conversations ne sont pas supprimées par les durées, ni elles ni personne ne peut en supprimer une (ni un agent qui en détient), et `DELETE /api/users/{login}` est refusé. Notez le motif et une date de revue en commentaire dans `config.yaml`. Une entrée `conversation:<id>` suspend une seule conversation, quel que soit son propriétaire (l'identifiant est dans son adresse, après `?id=`) ; son propriétaire ne peut pas être effacé pendant ce temps. Avec `retention.hold_told: true`, la personne lit dans *Mon usage* qu'elle est sous séquestre. Le séquestre ne fige pas le contenu : rembobiner ou relancer un message modifie toujours une conversation.
- Enregistrer, dans *Réglages › Configuration*, une durée qui supprime plus de conversations que celle écrite, ou retirer quelqu'un de la suspension, demande une confirmation qui dit combien (`confirm: true` par l'API). Une modification faite à la main dans `config.yaml` n'est pas demandée.
- *Réglages › Organisation* montre aux administrateurs les durées générales, celles de chaque agent, le nombre de séquestres, et combien de conversations les durées ont supprimées ces 30 derniers jours (d'après le journal d'audit).

Ne confondez pas avec `backup` (dépôt Git privé) : celui-ci sauvegarde la configuration, les profils et les skills,
jamais les conversations.

### Combien de temps les copies gardent ce qui a été supprimé

Supprimer une conversation, appliquer une durée ou effacer une personne ne réécrit pas les copies déjà faites. Ce qui a été supprimé reste dans chacune jusqu'à ce qu'elle expire :

| Copie | Garde ce qui a été supprimé |
|---|---|
| `db_backup` | tant que `keep` copies plus récentes n'ont pas été faites : environ 7 jours avec les réglages par défaut (7 copies, une par jour) |
| [Copies hors du serveur](recovery.md) | jusqu'à `keep_months` mois (6 par défaut) ; avec `delete: false`, aussi longtemps que le stockage les garde |
| Copie faite avant une conversion de la base (`backups/upgrades/`) | tant que trois conversions plus récentes n'ont pas eu lieu |
| `backup` vers un dépôt Git | pour toujours, dans son historique, pour ce qu'elle copie (jamais les conversations) |
| PostgreSQL, instantanés de disque, vos propres archives | aussi longtemps que vous ou votre fournisseur les gardez |

Restaurer l'une de ces copies fait revenir ce qui a été supprimé depuis : effacez de nouveau les personnes effacées entre-temps.

## Données personnelles (RGPD)

- **Accès / portabilité** : `GET /api/users/{login}/export` (le login lui-même, ou un administrateur) rend un JSON
  avec le profil du login, ses sessions et leurs messages, sa consommation, et ce que les agents retiennent de la
  personne (`memory`). Il contient aussi ses artefacts, ses tâches planifiées et Kanban, ses liens partagés, ses clés d'API (noms seuls), ses comptes Slack et Teams liés, ses règles d'approbation, les questions posées à des personnes et les dépôts surveillés. Aucun secret n'y figure.
- **Effacement** : `DELETE /api/users/{login}` (administrateur) supprime ses sessions, leurs messages, ses artefacts, ses tâches planifiées, ses clés d'API, ses règles d'approbation, ses jetons de connexion, les dépôts qu'il surveille, sa
  consommation, sa fiche, son `USER.md`, ses liens partagés, ses connexions GitHub et GitLab et les abonnements de ses téléphones. Le `MEMORY.md` de l'équipe n'est pas fouillé : vérifiez que rien n'y nomme
  la personne. Ce qui reste pour les autres (une carte Kanban, un commentaire, un message dans un salon, une version de l'artefact d'autrui) ne nomme plus la personne. Les entrées d'audit restent (obligation de traçabilité) ; leur durée de vie est
  `audit.retention_days`.
- **Minimisation** : la rétention des conversations (`retention.sessions_days`) et de l'audit se règle.

Réglages › Organisation offre les mêmes actions (Exporter, Effacer).

![Réglages : organisation](../assets/screenshots/web/settings-organization.png)

## Haute disponibilité

Par défaut, le serveur garde **une seule instance** par dossier de données (SQLite, un seul écrivain ; `replicas: 1`
sur Kubernetes) : la disponibilité repose sur un redémarrage rapide et sur les copies de la base. Avec
`database.url_env`, la base passe sur **PostgreSQL** et plusieurs serveurs la partagent, un seul actif à la fois : si
l'actif tombe, un standby prend le relais en quelques secondes. Mise en place, passage d'une base existante
(`neo db copy-to-postgres`) et composant Kubernetes : [`high-availability.md`](high-availability.md).
