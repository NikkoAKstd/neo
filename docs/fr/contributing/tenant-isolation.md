# Isolation entre comptes

En [mode entreprise](../enterprise.md), ce qu'une personne possède est hors de portée des autres. Cette page dit à qui appartient chaque sorte de données et où la règle est appliquée. En mode `personal`, tous les logins admis partagent tout : rien ici ne s'applique, sauf la fermeture d'un compte désactivé.

## Règles

1. **Un identifiant n'est pas un droit.** Connaître l'identifiant d'une conversation, d'une carte ou d'un artefact n'ouvre rien.
2. **L'accès est jugé à chaque requête**, pas à l'ouverture de la connexion : chaque requête REST, chaque message WebSocket, chaque réponse à une carte.
3. **Quand l'accès change, ce qui est ouvert se ferme.** Compte désactivé ou retiré par l'IdP, autre rôle, conversations transférées ou effacées : les connexions de ce login se ferment (code 1008) et le client doit revenir, ou se voit refuser.
4. **Le travail d'un compte fermé s'arrête** : le tour en cours, ses sous-agents et ses workflows sont interrompus, ses cartes retirées, sa file vidée, ses fan-outs mis en pause. Aucun outil n'est appelé, aucun modèle non plus. Un appel déjà arrivé au démon d'outils est annulé ; ce qu'il avait déjà écrit reste.
5. **Quand la base ne répond pas, l'accès est refusé.**
6. **Une tâche travaille au nom de quelqu'un** ([Les tâches](../enterprise.md#les-tâches--au-nom-de-qui-elles-travaillent)) : une tâche planifiée ou du Kanban, et un travail confié par Oracle, appartient à qui l'a demandé et s'arrête à la fermeture de son compte. Ce que le serveur crée pour personne (tâche de l'équipe, brief et passe de nuit d'Oracle) est à l'équipe : tous lisent ses conversations, les lecteurs ne changent rien.

## Données et application

| Données | À qui | Appliqué par |
|---|---|---|
| Conversations, messages, exports, liens de lecture, entretiens | le login qui les a ouvertes (`sessions.owner`) | `Governance::can_access_session`, appelé par `roles_layer` (REST, identifiant décodé) et `SessionGuard` (WebSocket) |
| Listes, recherche, consommation, copie hors ligne | filtrées par propriétaire | `Governance::hidden_owner_filter`, dans la requête SQL |
| Questions et approbations | la conversation qui demande | `turn_with_card`, `approvals::answer` |
| Exécutions, sous-agents, fan-outs, workflows, traces, comparaisons | leur conversation : une exécution se cherche **dans** une conversation | `SessionGuard`, puis le parent dans chaque requête |
| Fichiers joints, espace de travail d'une conversation | le propriétaire de la conversation | `rest/fs.rs` (`target`) |
| Images envoyées dans le chat | qui connaît leur nom (128 bits aléatoires) ; listées nulle part | `uploads.rs` |
| Artefacts | le propriétaire de la conversation qui les a produits | `rest/artifacts.rs` ; l'outil de l'agent reste dans les siens |
| `USER.md`, règles d'approbation, voix | le login qui demande | `rest/memory.rs`, `rest/approval_rules.rs`, `voices.rs` |
| Clés de l'[API](../api.md) | le login qui les a créées ; une clé n'ouvre que `/v1`, pour les agents qu'elle nomme | `rest/api_keys.rs`, `openai_api.rs` |
| Comptes [Slack et Teams](../chat.md), et les codes qui les lient | le login qui les a liés ; un fil appartient au login qui l'a ouvert | `rest/chat.rs`, `chat/mod.rs` |
| Vecteurs de la [recherche par le sens](../documents.md#recherche-par-le-sens) | qui peut lire le document maintenant : une recherche liste d'abord son dossier, puis ne compare que ce qui est listé | `semantic.rs` (`closest`) |
| Téléphones et navigateurs prévenus | le login qui les a abonnés | `push_audience` |
| Journal de notifications | une entrée sur une conversation la suit ; les autres sont à l'équipe | `rest/feed.rs` |
| Recherche par l'agent (`session_search`) | le propriétaire de sa conversation | `owner_scope` |
| `MEMORY.md`, agents, skills, projets, espaces partagés, salons, conversation d'Oracle, tâches de l'équipe, dossiers du serveur | l'équipe | rôle (`roles.rs`) |
| Tâches planifiées et du Kanban : ce qui les lance ou les réécrit, et leurs résultats privés | leur propriétaire (`cron_jobs.owner`, `kanban_tasks.owner`), ou un administrateur | `task_owner.rs`, interrogé par `rest/cron.rs`, `rest/kanban.rs` et les outils de l'agent |
| Configuration, secrets, providers, copies, journal d'audit | les administrateurs | `roles.rs` |
| Outils d'agent qui administrent | le propriétaire de la conversation doit être administrateur **au moment de l'appel** | `role_gate.rs` |

Deux conséquences à connaître : un **salon**, un **dossier de projet** ou un **espace partagé** est un lieu d'équipe, ce qu'on y met est lu par tous ; et un administrateur voit toutes les conversations, ce qui est audité quand il change quelque chose.

## Ce qui garde cette page vraie

`crates/server/tests/tenant_isolation.rs` tourne à chaque pull request, avec deux personnes et un administrateur :

- chaque méthode WebSocket est appelée sur la conversation d'autrui, et doit refuser ;
- chaque route REST sans identifiant est lue par les deux, et ne doit rien montrer de l'autre ;
- une méthode ou une route **nouvelle** fait échouer la CI tant que personne n'a écrit qui peut l'atteindre.

Les autres tests, par menace : [Tests de non-régression de sécurité](security-tests.md).
