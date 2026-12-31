# Tracer un tour

Quand un tour est lent, coûteux ou tourne mal, sa trace montre ce qui s'est passé, dans l'ordre et en arbre : chaque appel modèle, outil, approbation, nouvelle tentative et sous-agent, avec sa durée et son issue.

```console
$ neo sessions trace 20260101_120000_a1b2
4f0c…  2026-01-01 12:00  9 spans  14.2s  ok

$ neo sessions trace 20260101_120000_a1b2 4f0c
neo.turn  14.20s
  chat openai/gpt-5  2.10s
  tool shell_exec  6.40s
    approval shell_exec  5.90s
  tool delegate_task  0.02s
    subagent 1  4.80s
      chat openai/gpt-5-mini  4.70s
  chat openai/gpt-5  1.30s
```

Les clients de l'API WebSocket utilisent `trace.list {session_id}`, `trace.get {session_id, trace_id}` et `trace.timeline {session_id, id}`.

## Un travail plus long que sa trace

Un workflow, un run Matrix ou un sous-agent peut continuer dans un autre tour, ou après un redémarrage de neo. Sa trace, non : les spans ouverts étaient dans la mémoire du processus arrêté. neo note donc chaque **segment** de travail avant qu'il commence, et ce qui le continue reçoit une nouvelle trace **reliée** à la précédente. La chronologie les met bout à bout, sous l'identifiant du travail, qui ne change jamais :

```console
$ neo sessions trace 20260101_120000_a1b2 --timeline wf_1c9e02d4
2026-01-01 12:00  turn 4f0c5b7a9d21  message  ok  3.1s  trace 4f0c5b7a
  2026-01-01 12:00  workflow wf_1c9e02d4  delegate  interrupted  end unknown  some spans are lost  trace 4f0c5b7a
  2026-01-01 12:00  subagent sa-0-7be1c3f0  delegate  interrupted  end unknown  some spans are lost  trace 4f0c5b7a
-- neo restarted --
2026-01-01 12:09  workflow wf_1c9e02d4  resume  ok  41.8s  trace 91d3a6e2
  2026-01-01 12:09  subagent sa-0-52aa90b7  resume  ok  38.0s  trace 91d3a6e2
2026-01-01 12:10  turn c7718e04b3f5  report  ok  2.4s  trace c7718e04
```

Donnez-lui l'identifiant que vous avez : une trace, un [run](runs.md), un [workflow](workflows.md), un run Matrix, un sous-agent. Avec `--otlp`, toutes les traces de la chronologie viennent dans un seul document. Dans la WebUI, un workflow passé par plusieurs reprises les montre sur sa carte.

| Un segment dit | |
|---|---|
| pourquoi il a commencé | `message`, `queued` (un message qui attendait la fin du tour précédent), `resume`, `report` (le tour qui lit des résultats), `delegate`, `schedule`, `task` (Kanban), `follow_up`, `chat`, `api`, `room`… |
| comment il a fini | `ok`, `error`, `cancelled` (quelqu'un l'a arrêté), `interrupted` (neo s'est arrêté ; la fin est inconnue, sauf s'il a eu le temps de l'écrire) |
| ce qu'il continue | `linked` : relié ; `missing` : il y a eu un travail avant, mais rien n'en a été enregistré (traces coupées, tour non échantillonné, conversation supprimée, neo plus ancien) ; `expired` : plus ancien que ce qui est gardé |
| ce qui reste de ses spans | `complete`, `partial`, `none`, ou `open` pendant qu'il travaille |

**Ce qui est perdu est signalé, jamais inventé** : un segment interrompu n'a pas de fin, et aucun span n'est fabriqué pour lui.

Une tâche planifiée ou une tâche Kanban créée par un agent est reliée à l'appel qui l'a créée, et une tâche reprise à l'essai précédent. Elles tournent dans leurs propres conversations : le lien nomme l'autre conversation, dont la chronologie se lit là-bas. Les messages mis en file derrière un tour ne sont qu'en mémoire : un redémarrage les perd, contrairement aux [runs](runs.md).

## Identifiants

| Identifiant | Signification |
|---|---|
| trace id | un par tour ; le même que le `run_id` [du run](runs.md) |
| span id, parent id | l'arbre : un sous-agent pend sous l'appel `delegate_task` ou `fan_out` qui l'a lancé, une approbation sous son outil |
| `gen_ai.tool.call.id` | l'appel, comme dans la conversation et le run |
| `neo.session` | la conversation |
| `neo.work_id` | l'identifiant durable d'un workflow, d'un run Matrix, d'un sous-agent ou d'une tâche Kanban (`kanban:<tâche>`) : le même après un redémarrage |
| `neo.flow` | le premier travail de la chaîne, quand ce n'est pas celui-ci |
| `neo.cause`, `neo.origin` | pourquoi ce segment a commencé, et si ce qu'il continue est `linked`, `missing` ou `expired` |
| `neo.link.trace_id`, `neo.link.span_id` | le span qu'il continue, dans une autre trace ; aussi un **lien** OpenTelemetry à l'export |
| `neo.after_restart` | ce qu'il continue était le travail d'un autre processus |

| Span | Porte |
|---|---|
| `neo.turn` | modèle, jetons, nombre d'appels d'outils, issue |
| `chat <modèle>` | jetons (dont ceux lus du cache), coût, nouvelles tentatives, modèle de repli |
| `tool <nom>` | lecture seule ou non ; `via` pour un appel fait par un script |
| `approval <nom>` | la décision ; sa durée est l'attente de votre réponse |
| `wait before a retry` | la tentative |
| `subagent <n>` | modèle, jetons, coût, issue, relance ou non sur le modèle du parent |
| `workflow`, `Matrix` | une exécution : issue, ses agents au-dessous |
| `output schema` | si une réponse structurée respectait son schéma |
| `compaction` | un résumé du contexte |
| `route model` | le choix du modèle par `routing.auto`, et sa durée |
| `memory review`, `skill review` | ce que neo fait d'une conversation après un tour, ses appels au-dessous |

Les appels faits à côté d'un tour (le titre, un outil qui interroge un modèle) figurent dans la même trace, et une revue faite après le tour rejoint la trace du dernier. Un tour lancé par `neo` dans un terminal est tracé comme ceux du serveur, quand les réglages demandent des traces.

Statut : `ok`, `error` ou `cancelled` (arrêté, ni succès ni échec ; exporté en OTLP comme `UNSET`). Le coût est en milliardièmes de dollar (`neo.cost_nusd`), quand le modèle a un prix.

## Confidentialité

Un span contient des noms, des nombres, des durées et des issues. **Jamais un message, un argument, un résultat, un texte d'erreur ou un secret** ; aucune option ne permet de les ajouter. Les noms d'outils et de modèles sont enregistrés tels quels.

- Les traces restent dans votre base. Elles ne quittent la machine que si vous réglez [`telemetry.otlp_endpoint`](config/operations.md#telemetry--traces-et-export-opentelemetry), et ne vont alors qu'à ce collecteur.
- Elles sont supprimées avec leur conversation, et après `telemetry.retention_days` (7 par défaut). Les segments aussi : ils contiennent des identifiants, des heures, des causes et des issues, ni but ni titre.
- `telemetry.traces: false` arrête l'enregistrement local des spans. Avec un collecteur réglé, les segments restent gardés, pour relier ce que neo envoie après un redémarrage. Sans collecteur, rien n'est enregistré ; `telemetry.sample_percent: 0` arrête le traçage.
- Sur un serveur partagé, chacun lit les traces de ses propres conversations, comme les conversations elles-mêmes.

## Pas un journal d'audit

Le traçage sert à comprendre et à mesurer. Il est échantillonné, borné (`max_spans_per_trace`), écrit en arrière-plan et peut perdre des spans sous forte charge (le journal le signale). Ce qui doit pouvoir être prouvé est dans le [journal d'audit](enterprise.md).

## Limites

- Un modèle servi par un harnais externe (`engine-*`) donne le span `neo.turn` et un span par outil que le harnais signale, pas ses appels au modèle.
- Une revue demandée plus tard, après un redémarrage du serveur, n'a pas de tour à rejoindre : elle n'est pas tracée.
- Un collecteur ne reçoit jamais les spans ouverts au moment où neo est tué (le tour lui-même, par exemple) : ce qu'il a reçu de cette trace n'a pas de racine. Le premier span envoyé après le redémarrage est relié à elle.
- Une partie seulement des traces est enregistrée (`sample_percent`) ; ce qui continue une trace enregistrée l'est toujours.
