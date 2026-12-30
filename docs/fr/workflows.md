# Workflows : des tâches dépendantes entre sous-agents

Un **workflow** est un graphe de tâches, chacune confiée à son sous-agent. Une tâche démarre quand celles qu'elle attend sont terminées **et ont passé leur vérification**, et elle lit leurs livrables. Les tâches indépendantes avancent en même temps. Un seul rapport revient dans la conversation à la fin.

Désactivé par défaut :

```yaml
delegation:
  workflow:
    enabled: true
```

Demandez ensuite avec vos mots (« planifie ce changement, réalise-le, teste-le puis relis-le »). L'agent envoie le graphe avec l'outil `workflow` et **une carte vous le montre avant que rien ne démarre**, à chaque lancement.

## Quand utiliser quoi

| Besoin | Outil |
|---|---|
| Un ou quelques travaux indépendants | `delegate_task` |
| La même étape sur beaucoup d'éléments, puis une synthèse | `fan_out` ([mode Matrix](web/sub-agents.md#mode-matrix)) |
| Des étapes qui dépendent les unes des autres, ou des branches qui se rejoignent, chacune à vérifier | `workflow` |
| Un travail suivi sur des jours, attribué à des personnes ou à des agents | le [tableau Kanban](web/projects.md#tâches) |

## Une tâche

| Champ | Signification |
|---|---|
| `id`, `goal` | Son nom (`a-z`, `0-9`, `_`, `-`) et ce que son agent doit faire |
| `needs` | Les tâches qu'elle attend et lit |
| `agent`, `toolsets`, `context`, `worktree` | Comme pour un sous-agent : [agent personnalisé](cli/customize.md#agents-personnalisés), outils réduits, contexte en plus, copie Git propre |
| `output_schema` | Un schéma JSON simple que sa réponse finale doit respecter |
| `check` | Comment son livrable est vérifié (ci-dessous) |
| `retries` | Essais supplémentaires après un échec, avec la raison de l'échec |
| `max_rounds`, `timeout_s`, `max_tokens` | Son budget : tours d'outils, secondes, et les jetons au-delà desquels elle n'est plus retentée |

### Les vérifications

Un agent qui dit avoir réussi n'est pas une vérification. **Une tâche attendue par d'autres doit avoir un `output_schema` ou un `check`** ; sinon le graphe est refusé. Une tâche que personne n'attend peut n'en avoir aucun : le rapport dit alors qu'elle n'a *pas été vérifiée*.

| Vérification | Réussit quand | Nature |
|---|---|---|
| `output_schema` | la réponse est un JSON conforme | déterministe |
| `expect` / `forbid` | les textes sont tous présents / tous absents (casse ignorée) | déterministe |
| `command` | la commande, lancée dans le dossier de la session, sort avec 0 | déterministe |
| `review` | un autre agent, qui ne peut que lire, approuve le livrable selon vos critères | jugement d'un modèle |

Elles passent dans cet ordre et s'arrêtent au premier échec. Une `command` suit les mêmes approbations, règles, hooks et isolation qu'une commande lancée par le modèle : la question peut vous être posée. Elle ne se combine pas avec `worktree`.

## Exemple : planifier, réaliser, tester, relire

```json
{
  "title": "Corriger la lecture des dates",
  "tasks": [
    {"id": "plan", "goal": "Trouver pourquoi les dates en semaines ISO échouent et lister les changements à faire",
     "toolsets": ["read"],
     "output_schema": {"type": "object", "properties": {"steps": {"type": "array", "items": {"type": "string"}}}, "required": ["steps"]}},
    {"id": "implement", "goal": "Appliquer le plan", "needs": ["plan"], "retries": 1,
     "check": {"command": "cargo build"}},
    {"id": "test", "goal": "Ajouter les tests des semaines ISO", "needs": ["implement"], "retries": 1,
     "check": {"command": "cargo test"}},
    {"id": "review", "goal": "Résumer le changement", "needs": ["test"], "toolsets": ["read"],
     "check": {"review": "Chaque étape du plan est faite et rien d'autre n'a changé"}}
  ]
}
```

## Limites

Un graphe est contrôlé avant de démarrer : aucun cycle, et au plus `max_tasks` tâches, `max_depth` dans une chaîne, `max_fan_out` en attente d'une même.

Une exécution dépense au plus `max_tokens`, `max_cost_usd` et `max_seconds` (voir [`delegation`](config/agents.md#delegation--sous-agents)) ; un appel peut demander des `limits` plus strictes, jamais plus larges.

Un agent part avec ce qu'il reste à l'exécution (et à sa tâche, `max_tokens`) : une fois dépensé, ses appels d'outils sont refusés, il dit en texte où il en est, et l'essai échoue. Des agents au travail en même temps reçoivent chacun ce qui restait à leur départ : ensemble, ils peuvent dépasser une limite de ce que les autres dépensent entre-temps ; l'appel qui la franchit est payé.

La limite de temps les coupe aussi. Les budgets du jour s'appliquent aussi.

## Échec, annulation, résultats partiels

- Un essai raté est retenté autant de fois que la tâche l'a demandé. Une partie de ses changements est peut-être déjà faite ; le nouvel essai en est averti.
- Une tâche qui échoue pour de bon fait **sauter** celles qui l'attendent, directement ou non. Les autres branches continuent. Avec `fail_fast: true`, tout s'arrête.
- L'action `cancel` de `workflow`, ou `workflow.cancel`, arrête les agents au travail ; le rapport donne ce qui est terminé. Interrompre la conversation annule l'exécution sans envoyer de rapport.
- Le statut d'une exécution est `completed`, `partial`, `failed`, `cancelled`, `limit` ou `interrupted`.
- Une seule exécution à la fois par conversation.

## Reprise

Le graphe et l'état de chaque tâche sont enregistrés avec la conversation (les 50 dernières exécutions). `resume` (action de `workflow`, ou `workflow.resume`) ne relance que ce qui n'est pas terminé ; des `limits` peuvent être redonnées. Une tâche qui travaillait repart de son propre historique quand c'est possible, et sait qu'un appel sans résultat a pu avoir lieu ou non.

Après un redémarrage, une exécution est `interrupted` : celle d'un serveur arrêté, ou d'un terminal ou d'un éditeur `neo` disparu (une exécution qu'un autre processus vivant mène lui est laissée). **Rien ne repart tout seul**, sauf si `delegation.workflow.auto_resume` vaut `true` (`false` par défaut). Le serveur reprend alors, à son démarrage, les exécutions qu'il peut reprendre sans personne :

- aucune tâche au travail n'avait un appel à effet (autre chose que lire) resté sans résultat ;
- une tâche avec `worktree: true` repart de zéro : elle ne doit avoir fait aucun appel à effet ;
- la conversation existe encore et n'est pas archivée.

Les autres vous attendent. Les accords restent ce qu'ils sont : sans personne, une carte expire et vaut un refus. Une vérification `command` peut s'exécuter une seconde fois.

Dans la WebUI, le dernier graphe inachevé d'une conversation s'affiche au-dessus de la saisie : chaque tâche et ce qu'elle attend, avec **Reprendre** ou **Arrêter**.

![Un graphe coupé en route, dans le chat web](../assets/screenshots/web/chat-workflow.png)

En terminal :

```
neo sessions workflows <ID>
neo sessions resume <ID> --workflow <RUN>
neo sessions trace <ID> --timeline <RUN>
```

La dernière montre chaque passage de l'exécution et [les redémarrages entre eux](tracing.md#un-travail-plus-long-que-sa-trace).

## Droits

Les agents d'un workflow sont des sous-agents ordinaires : les outils de la conversation ou moins, les mêmes cartes d'approbation, la même politique de profil. Aucun ne peut lancer un sous-agent, une dispersion ou un autre workflow.

## Ce qui est réutilisé

| Élément | D'où il vient |
|---|---|
| Agents, leurs outils, approbations, durée limite, historique et consommation | les sous-agents (`delegate_task`) |
| Agents personnalisés, `output_schema`, copies Git | les mêmes |
| Exécution en arrière-plan, un seul rapport, annulation avec la conversation | comme le mode Matrix (`fan_out`) |
| Le graphe, les vérifications, les essais, les limites et l'état enregistré | nouveau, propre aux workflows |

Le tableau Kanban garde ses tâches, ses dépendances et ses workers ; un workflow n'y crée pas de cartes.

## API

JSON-RPC, sur une session ouverte : `workflow.list {session_id}`, `workflow.cancel {session_id, run_id}`, `workflow.resume {session_id, run_id, limits?}`. La WebUI montre les cartes des sous-agents et le graphe.
