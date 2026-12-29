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

Les clients de l'API WebSocket utilisent `trace.list {session_id}` et `trace.get {session_id, trace_id}`.

## Identifiants

| Identifiant | Signification |
|---|---|
| trace id | un par tour ; le même que le `run_id` [du run](runs.md) |
| span id, parent id | l'arbre : un sous-agent pend sous l'appel `delegate_task` ou `fan_out` qui l'a lancé, une approbation sous son outil |
| `gen_ai.tool.call.id` | l'appel, comme dans la conversation et le run |
| `neo.session` | la conversation |

| Span | Porte |
|---|---|
| `neo.turn` | modèle, jetons, nombre d'appels d'outils, issue |
| `chat <modèle>` | jetons (dont ceux lus du cache), coût, nouvelles tentatives, modèle de repli |
| `tool <nom>` | lecture seule ou non ; `via` pour un appel fait par un script |
| `approval <nom>` | la décision ; sa durée est l'attente de votre réponse |
| `wait before a retry` | la tentative |
| `subagent <n>` | modèle, jetons, coût, issue, relance ou non sur le modèle du parent |
| `output schema` | si une réponse structurée respectait son schéma |
| `compaction` | un résumé du contexte |
| `route model` | le choix du modèle par `routing.auto`, et sa durée |
| `memory review`, `skill review` | ce que neo fait d'une conversation après un tour, ses appels au-dessous |

Les appels faits à côté d'un tour (le titre, un outil qui interroge un modèle) figurent dans la même trace, et une revue faite après le tour rejoint la trace du dernier. Un tour lancé par `neo` dans un terminal est tracé comme ceux du serveur, quand les réglages demandent des traces.

Statut : `ok`, `error` ou `cancelled` (arrêté, ni succès ni échec ; exporté en OTLP comme `UNSET`). Le coût est en milliardièmes de dollar (`neo.cost_nusd`), quand le modèle a un prix.

## Confidentialité

Un span contient des noms, des nombres, des durées et des issues. **Jamais un message, un argument, un résultat, un texte d'erreur ou un secret** ; aucune option ne permet de les ajouter. Les noms d'outils et de modèles sont enregistrés tels quels.

- Les traces restent dans votre base. Elles ne quittent la machine que si vous réglez [`telemetry.otlp_endpoint`](config/operations.md#telemetry--traces-et-export-opentelemetry), et ne vont alors qu'à ce collecteur.
- Elles sont supprimées avec leur conversation, et après `telemetry.retention_days` (7 par défaut).
- `telemetry.traces: false` arrête l'enregistrement local ; `telemetry.sample_percent: 0` arrête le traçage.
- Sur un serveur partagé, chacun lit les traces de ses propres conversations, comme les conversations elles-mêmes.

## Pas un journal d'audit

Le traçage sert à comprendre et à mesurer. Il est échantillonné, borné (`max_spans_per_trace`), écrit en arrière-plan et peut perdre des spans sous forte charge (le journal le signale). Ce qui doit pouvoir être prouvé est dans le [journal d'audit](enterprise.md).

## Limites

- Un modèle servi par un harnais externe (`engine-*`) donne le span `neo.turn` et un span par outil que le harnais signale, pas ses appels au modèle.
- Une revue demandée plus tard, après un redémarrage du serveur, n'a pas de tour à rejoindre : elle n'est pas tracée.
- Un sous-agent repris après un redémarrage n'est pas relié à la trace précédente.
