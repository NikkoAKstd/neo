# Automatisation et autres programmes

Les tâches planifiées, les règles sur événement, l'API et les messageries. [Toutes les sections](../config.md).

## `cron` — Tâches planifiées

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Activer le planificateur |
| `approval_timeout_s` | `u32` | `1800` | Attente carte avant refus (60..21600) |
| `retention_days` | `u32` | `30` | Purge runs terminés (1..3650) |
| `hooks.enabled` | `bool` | `true` | Une tâche peut avoir une [adresse signée](../webhooks.md) qui la déclenche. `false` : toutes répondent 404. Plancher de config |
| `hooks.max_per_minute` | `u32` | `30` | Appels acceptés par adresse et par minute (1..600) |
| `hooks.public_url` | `String` | `""` | Adresse par laquelle les émetteurs joignent neo, pour l'affichage. Vide : celle de la page |

## `automations` — Sur événement, faire (sans modèle)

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

32 règles au plus, 30 déclenchements par heure au total (`automations_per_hour` pour en changer ; un déclenchement écarté est écrit dans les notifications). Une règle ne relance jamais la tâche dont l'événement vient de sortir
(pas de boucle). Les règles sont lues au démarrage et sont au **plancher de config** (l'agent ne s'en donne pas).

```yaml
automations:
  - name: diagnostic-si-echec
    on: cron.run_finished
    status: failed
    when: { job_id: "abc123" }
    run_job: "def456"
```

## `api` — API pour d'autres programmes

Fermée par défaut. [Ce qu'elle fait et comment s'en servir](../api.md). Au plancher de la configuration ; redémarrage nécessaire.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Ouvre `/v1`. `false` : toute adresse répond 404, et aucune clé ne se crée |
| `max_per_minute` | `u32` | `60` | Appels acceptés par clé et par minute (1..6000) |
| `max_concurrent` | `u32` | `4` | Appels d'une clé en même temps (1..64) |
| `approval_timeout_s` | `u64` | `300` | Attente d'une carte avant son refus, pour les clés qui attendent (10..3600) |

## `chat` — Slack et Teams

Fermé par défaut. [Ce que cela fait et comment le relier](../chat.md). Au plancher de la configuration ; redémarrage nécessaire.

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
