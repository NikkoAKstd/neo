# Contrat : méthodes, routes et événements

Les clients (interface web, `neo --server`, applications) parlent au serveur par JSON-RPC 2.0 sur WebSocket et par des routes REST. Cette page donne la liste ; les formes exactes sont dans le [contrat relevé](tier1.md), et celles des profils dans [bot-profiles.md](bot-profiles.md).

La page est tenue à la main. **Le code fait foi** : `crates/server/src/methods/mod.rs` (`register`) et `extras.rs` pour les méthodes, `crates/server/src/rest/mod.rs` et `app.rs` pour les routes. Une pull request qui ajoute ou retire une méthode met cette page à jour.

## Transport

| Canal | Adresse | Authentification |
|---|---|---|
| WebSocket | `/api/ws` | un ticket de `POST /api/auth/ws-ticket`, dans le sous-protocole `neo-gateway-ticket.<ticket>` |
| REST | `/api/*` | `Authorization: Bearer <jeton>` |

L'interface web obtient son jeton par `POST /auth/web/session`, à partir de l'identité donnée par Tailscale ou par le proxy SSO.

---

## Méthodes JSON-RPC (WebSocket)

### Session (cycle de vie)

| Méthode | Direction | Description | Params clés |
|---------|-----------|-------------|-------------|
| `session.create` | C→S | Créer une session | `profile?`, `model?`, `project?`, `cwd?` |
| `session.list` | C→S | Lister les sessions | `profile?`, `limit?`, `offset?` |
| `session.resume` | C→S | Reprendre une session | `session_id` (runtime ou stored) |
| `session.title` | C→S | Changer le titre | `session_id`, `title` |
| `session.interrupt` | C→S | Interrompre le tour en cours | `session_id` |
| `session.events.since` | C→S | Rejouer les événements manqués | `session_id` |
| `session.compress` | C→S | Compresser l'historique (LLM) | `session_id`, `params?` |
| `session.context_breakdown` | C→S | Détail tokens par section | `session_id` |
| `session.mutate` | C→S | Modifier messages (edit/undo) | `session_id`, `ops[]` |
| `session.steer` | C→S | Orienter le tour en cours | `session_id`, `instruction` |
| `session.redirect` | C→S | Rediriger vers nouvelle session | `session_id`, `prompt` |
| `session.branch` | C→S | Forker une session | `session_id`, `title?` |
| `session.undo` | C→S | Annuler dernier tour | `session_id` |
| `session.control`, `session.control.read` | C→S | Objectifs et boucles d'hermes-agent. neo n'en a pas : toute action est refusée, l'état lu est vide | `session_id`, `action` |
| `session.close`, `session.delete` | C→S | Fermer, supprimer une session | `session_id` |
| `session.active_list`, `session.most_recent` | C→S | Sessions actives (avec l'agent, l'outil en cours et le nombre de sous-agents), dernière session | — |
| `session.cwd.set` | C→S | Changer le dossier de travail | `session_id` |
| `session.learn` | C→S | Tirer un skill ou une note de la session | `session_id` |
| `rollback.list`, `rollback.diff`, `rollback.restore` | C→S | Instantanés de fichiers | `session_id` |
| `file.attach` | C→S | Joindre un fichier | `session_id` |
| `client.capabilities`, `gateway.ping` | C→S | Ce que sait faire le client ; maintien de la connexion | — |

### Prompt / Tours

| Méthode | Description |
|---------|-------------|
| `prompt.submit` | Envoyer un message (démarre un tour) |
| `prompt.background` | Lancer un tour en arrière-plan |
| `prompt.btw` | Poser une question à côté, sans toucher à la conversation |

### Comparer des modèles

La même question à deux ou trois modèles. Rien n'est écrit dans la conversation avant `compare.keep` ; tout vit en mémoire, une comparaison par session.

| Méthode | Description | Paramètres clés |
|---------|-------------|-----------------|
| `compare.start` | Poser la question ; répond l'état | `session_id`, `text`, `models[]` (2 ou 3) |
| `compare.get` | L'état en cours, ou `null` | `session_id` |
| `compare.keep` | Écrire la question et cette réponse, et passer la session à ce modèle | `session_id`, `compare_id`, `index` |
| `compare.close` | Tout oublier | `session_id`, `compare_id` |

Événements : `compare.update` (l'état entier), `compare.delta` (`index`, `text`, et `at`, la longueur UTF-16 de la réponse avant ce morceau), `compare.kept`, `compare.closed`.

### Approbations et questions

| Méthode | Description | Paramètres clés |
|---------|-------------|-----------------|
| `approval.respond` | Répondre à une carte | `choice` : `once`, `session`, `always` ou `deny` |
| `approval.pending` | Cartes en attente | — |
| `clarify.lock`, `clarify.respond` | Prendre en charge une question de l'agent, puis y répondre | — |
| `request.answer` | Répondre à une requête du serveur | — |

### Configuration / Modèles

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `config.set` | C→S | Modifier config runtime | `key`, `value` |
| `model.options` | C→S | Modèles disponibles + paramètres | — |

### Profils (bots)

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `profiles.list` | C→S | Lister profils |
| `profiles.create` | C→S | Créer profil | `name`, `model?`, `soul?` |
| `profiles.describe` | C→S | Détail profil (permissions, modèle) | `name` |
| `profiles.configure` | C→S | Modifier config profil | `name`, `config` |
| `profiles.get_asset` | C→S | Récupérer asset (avatar, etc.) | `name`, `key` |
| `profiles.set_asset` | C→S | Définir asset | `name`, `key`, `value` |

### Sous-agents

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `subagent.list` | C→S | Lister sous-agents d'une session | `session_id` |
| `subagent.steer` | C→S | Orienter un sous-agent | `session_id`, `subagent_id`, `instruction` |
| `subagent.interrupt` | C→S | Interrompre sous-agent | `session_id`, `subagent_id` |
| `subagent.tail` | C→S | Suivre logs sous-agent | `session_id`, `subagent_id` |
| `subagent.result` | C→S | Récupérer résultat final | `session_id`, `subagent_id` |
| `subagent.wait` | C→S | Attendre fin sous-agent | `session_id`, `subagent_id` |
| `subagent.tasks` | C→S | Lister tâches déléguées | `session_id` |
| `subagent.steps` | C→S | Ce qu'une tâche a écrit et appelé, avec les arguments et la sortie de chaque appel | `session_id`, `subagent_id`, `from`, `epoch` |

### Salons

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `groups.capabilities` | C→S | Capacités du salon | `group_id` |
| `groups.list` | C→S | Lister salons | `profile?` |
| `groups.create` | C→S | Créer salon | `name`, `profiles[]` |
| `groups.state` | C→S | État salon | `group_id` |
| `groups.send` | C→S | Envoyer message au salon | `group_id`, `text` |
| `groups.stop` | C→S | Arrêter salon | `group_id` |
| `groups.approve`, `.continue`, `.retry`, `.discard`, `.disband`, `.rename`, `.settings`, `.log` | C→S | Suite d'une discussion et réglages du salon | `group_id` |

### Workspaces partagés

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `workspaces.shared.list` | C→S | Lister workspaces partagés |
| `workspaces.shared.create` | C→S | Créer workspace partagé | `name`, `owner`, `folders[]` |
| `workspaces.shared.invite` | C→S | Inviter profil | `name`, `profile`, `role` |
| `workspaces.shared.kick` | C→S | Exclure profil | `name`, `profile` |
| `workspaces.shared.leave` | C→S | Quitter workspace | `name` |
| `workspaces.shared.delete` | C→S | Supprimer workspace | `name` |
| `session.workspace.use` | C→S | Session utilise workspace | `session_id`, `name` |
| `session.workspace.move` | C→S | Déplacer session vers workspace | `session_id`, `name` |

### Projets

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `projects.tree` | C→S | Arborescence projets |
| `projects.project_sessions` | C→S | Sessions d'un projet | `project_id` |
| `projects.create` | C→S | Créer projet | `name`, `folders[]`, `workspace?` |
| `projects.update` | C→S | Modifier projet | `project_id`, `changes` |
| `projects.share` | C→S | Partager projet | `project_id`, `profiles[]` |
| `projects.delete` | C→S | Supprimer projet | `project_id` |

### Dispersion et mode Code

Extensions propres à neo, décrites dans le contrat relevé : [`fan_out.*`](tier1.md#dispersion-mode-matrix--fan_out-extension-de-neo-absente-dupstream) et [`code.*`](tier1.md#mode-code--code-extension-de-neo-absente-dupstream).

### Complétion

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `complete.path` | C→S | Complétion chemin fichier | `prefix`, `cwd?` |
| `complete.slash` | C→S | Complétion commande `/` | `prefix` |

### Insights / Extras

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `insights.get` | C→S | Métriques session/profil | `profile?`, `session_id?` |
| `llm.oneshot` | C→S | Appel LLM direct (sans session) | `model`, `messages[]`, `params?` |
| `subagent.roster` | C→S | Roster sous-agents disponibles | — |

### Skills / Extensions

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `skills.reload` | C→S | Recharger skills depuis disque |
| `mcp.servers.list` | C→S | Lister serveurs MCP |
| `mcp.servers.test` | C→S | Tester serveur MCP | `name` |
| `mcp.catalog` | C→S | Catalogue outils MCP | `server?` |
| `reload.mcp` | C→S | Recharger config MCP |
| `plugins.manage` | C→S | Gérer plugins | `action`, `plugin?` |

### Slash commands

| Méthode | Direction | Description |
|---------|-----------|-------------|
| `commands.catalog` | C→S | Catalogue commandes `/` ; `custom` : les commandes personnalisées et leurs arguments attendus |
| `slash.exec` | C→S | Exécuter commande slash | `command`, `args` |
| `command.dispatch` | C→S | Dispatch interne |

---

## Routes REST

Il y en a plus de 250 ; la liste est dans `crates/server/src/rest/mod.rs`. Les principales familles :

| Préfixe | Sujet |
|---|---|
| `/api/health`, `/api/status` | état du serveur, sans authentification |
| `/api/sessions`, `/api/profiles` | conversations, profils |
| `/api/cron/jobs` | tâches planifiées |
| `/api/skills`, `/api/mcp`, `/api/tools/toolsets` | skills, serveurs MCP, jeux d'outils |
| `/api/memory`, `/api/files` | mémoire, fichiers |
| `/api/analytics`, `/api/feed` | usage et journal |
| `/api/dashboard/agent-plugins`, `/api/dashboard/mods` | plugins et mods |
| `/metrics` | métriques Prometheus |

---

## Événements serveur → client

Ils arrivent sans `id`, tous sous la méthode `event` : `{"jsonrpc":"2.0","method":"event","params":{"type":"…","payload":{…}}}`.

| Type | Quand |
|---------|-------|
| `gateway.ready` | à l'ouverture du WebSocket |
| `session.info`, `session.title`, `session.usage` | l'état de la session a changé |
| `message.start`, `message.delta`, `message.complete` | la réponse arrive |
| `reasoning.delta`, `thinking.delta` | le raisonnement arrive |
| `tool.generating`, `tool.start`, `tool.complete` | un outil est appelé, puis a répondu |
| `request.cancel` | une carte ou une question n'est plus à traiter |
| `subagent.*`, `fan_out.update` | l'avancement des sous-agents |
| `status.update` | un état passager à afficher |

Les cartes (`approval`) et les questions (`clarify`) ne sont pas des événements : ce sont des **requêtes** du serveur au client.

---

## Codes d'erreur JSON-RPC

| Code | Constante | Signification |
|------|-----------|---------------|
| -32700 | `PARSE_ERROR` | JSON invalide |
| -32600 | `INVALID_REQUEST` | Pas une requête JSON-RPC 2.0 valide |
| -32601 | `METHOD_NOT_FOUND` | Méthode inconnue |
| -32602 | `INVALID_PARAMS` | Paramètres invalides |
| -32603 | `INTERNAL` | Erreur interne serveur |
| -32000 | `SESSION_BUSY` | Session a déjà un tour en cours |
| -32001 | `OVERLOADED` | Serveur saturé (limite in-flight) |
| 4001 | `SESSION_NOT_FOUND` | Session introuvable (app le traite comme perte) |
| 4000 | `CONTRACT_REFUSAL` | Clé inconnue refusée par gateway |

---

## Tests

- Forme des échanges : `crates/protocol/tests/` (compare [`tier1.md`](tier1.md) aux enregistrements de `tests/contract/`).
- Comportement : `crates/server/tests/` (`mcp_rest.rs`, `rest_sessions.rs`, `session_methods.rs`…).
- Envoi des méthodes : `crates/server/src/ws/dispatch.rs`.
