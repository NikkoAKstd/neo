# Modèles et effort de raisonnement

Comment les listes de modèles sont triées, quel effort est envoyé et quelle longueur peut faire une réponse. [Toutes les sections](../config.md).

## Quel effort est envoyé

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

## `model_ranking` — Classement des modèles par capacité

Les listes de modèles (sélecteur de conversation, usages du routage, onglet Modèles) mettent en haut les plus capables, d'après l'**indice d'intelligence d'[Artificial Analysis](https://artificialanalysis.ai)** (0 à 100).

`api_key_env` nomme le secret (coffre ou `.env`, `ARTIFICIAL_ANALYSIS_API_KEY` par défaut, vide pour ne jamais appeler) qui contient une clé d'API (le palier gratuit suffit : `GET /api/v2/language/models/free`, 100 requêtes par 24 h) ; `refresh_hours` (1 à 168, 24 par défaut) espace les lectures.

Le serveur lit le classement en arrière-plan, le garde dans `<home>/model_ranking.json` (il survit à un redémarrage et à une panne), et ne fait **aucune requête sans clé**. Sans clé, ou si le service ne répond pas, il se rabat sur la table intégrée `crates/core/src/score_table.rs`, générée par `ARTIFICIAL_ANALYSIS_API_KEY=… scripts/model-table/gen_scores.py` (vide tant que le script n'a pas été lancé).

Un modèle absent des deux n'a pas de score et passe en dernier. La correspondance est exacte, sans organisation, date ni ordre des mots (`claude-sonnet-4-5` = `claude-4.5-sonnet`).

La clé se colle dans Réglages › Modèles › Classement par capacité : elle va au coffre du serveur, sert aussitôt (sans redémarrage) et l'écran dit si elle est acceptée (`POST /api/model/ranking/refresh`) ; après un échec, le serveur attend 15 minutes avant de réessayer seul.

Réglage hors de portée de l'agent (plancher de l'outil `config`). Artificial Analysis demande d'être cité comme source : l'écran le fait.

## `models.<alias>.max_output_tokens` — La plus longue réponse

La réflexion compte dans cette limite. Déclarée sur un modèle (Réglages → Modèles), elle est envoyée à tous les fournisseurs ; celui qui la refuse (400 ou 422) reçoit la requête sans elle. Sans elle, rien n'est envoyé et le fournisseur applique la sienne, sauf l'API d'Anthropic, qui en exige une : Neo demande alors ce qu'Anthropic publie pour le modèle, au plus 64 000 jetons, ou 16 384 (64 000 à `xhigh` et `max`) si rien n'est publié.

Quand un modèle atteint la limite :

- **une réponse** est continuée d'elle-même, deux fois au plus, et gardée en un seul message. Si elle n'est toujours pas finie, elle est marquée *incomplète* dans la conversation, dans le rapport d'une tâche planifiée ou d'un sous-agent, et dans la sortie JSON (`finish_reason: "length"`) ;
- **un appel d'outil** coupé avant sa fin n'est jamais lancé : le modèle est invité à travailler par étapes plus petites ;
- **un résumé**, comme toute autre réponse que Neo lit lui-même, est refusé : une conversation n'est jamais remplacée par la moitié d'un résumé.
