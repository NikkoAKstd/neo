# Sous-agents, mémoire et skills

Ce que les agents se partagent, retiennent et apprennent. [Toutes les sections](../config.md).

## `delegation` — Sous-agents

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
| `workflow.enabled` | `bool` | `false` | Propose l'outil `workflow` : des [graphes de tâches dépendantes](../workflows.md), chacune vérifiée avant la suivante. Plancher de config (coûts) |
| `workflow.max_tasks`, `max_depth`, `max_fan_out` | `u8` | `20`, `8`, `8` | Taille d'un graphe : tâches, plus longue chaîne, tâches qui en attendent une même (1..50, 1..20, 1..20) |
| `workflow.concurrency`, `max_retries` | `u8` | `3`, `2` | Tâches au travail à la fois (1..8), nouveaux essais qu'une tâche peut demander (0..5) |
| `workflow.max_tokens`, `max_cost_usd`, `max_seconds` | `u64` | `2000000`, `0`, `3600` | Ce qu'une exécution peut dépenser : jetons, dollars entiers (0 : aucune limite propre), secondes de travail |
| `workflow.auto_resume` | `bool` | `false` | Au démarrage du serveur, reprendre les exécutions coupées quand rien ne l'interdit ([workflows](../workflows.md#reprise)) |

**Mode Matrix** (dispersion en sous-agents, outil `fan_out`). L'agent décompose un travail en phases : un sous-agent par élément (« relis chacun de ces fichiers »), puis au besoin un par trouvaille pour la vérifier, puis un seul pour la synthèse.

Seule la synthèse revient dans la conversation ; le détail reste chez les sous-agents. L'outil n'est offert à l'agent que si **vous** l'avez voulu : interrupteur de la session (WebUI : pastille du modèle, sous l'effort ; CLI : `/matrix` ou `/effort`), ou les mots « mode Matrix » dans votre message, pour ce message seulement.

Chaque agent est un appel de modèle de plus : le modèle bon marché de `routing.delegation` et le budget quotidien s'y appliquent. Une seule dispersion à la fois par session ; `max_children` ne la limite pas. Ces quatre clés sont au plancher de config (l'agent ne peut pas les changer) et demandent un redémarrage.

**Résultats.** Les sous-agents lancés par `delegate_task` travaillent en arrière-plan, et ce qu'ils ont trouvé revient dans la conversation sous la forme d'une nouvelle réponse de l'agent, une fois qu'ils ont tous fini. Celui qui a fini attend les plus lents une minute au plus : passé ce délai, son résultat arrive d'abord.

Un serveur qui s'arrête ne perd aucun résultat : le suivant remet ceux qui étaient prêts et dit à l'agent quels sous-agents ont été coupés. Le bouton *Arrêter* arrête aussi les sous-agents de la conversation, et rien ne revient alors.

Un sous-agent **interrompu** (redémarrage du serveur compris), **en échec** ou **hors délai** garde son historique : `delegate_task` action `continue` le fait repartir là où il s'est arrêté, avec ses outils ; un appel resté sans réponse lui est signalé comme tel. Rien n'est relancé tout seul, sauf une dispersion du mode Matrix, qui [continue après un redémarrage](../web.md). Seules les 50 tâches les plus récentes gardent un historique, qui est aussi ce que vous voyez en [suivant un sous-agent](../web.md) ; il disparaît avec la session. Une tâche réussie n'est pas relancée.

**Explorer.** Pour répondre à « où est-ce fait ? » ou « comment ça marche ? », l'agent peut confier la question à un sous-agent en lecture seule (outil `explore`) qui fouille les fichiers et ne rend que sa réponse, avec des références `fichier:ligne`. Ce qu'il a ouvert ne remplit pas la conversation. Il tourne sur le modèle de `routing.delegation` et compte dans `max_children` ; ses tokens comptent dans l'usage de la conversation. Un fichier `<dossier de données>/agents/explore.md` le remplace : voir les [agents personnalisés](../cli/customize.md#agents-personnalisés).

## `memory` — Mémoire persistante

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `memory_enabled` | `bool` | `true` | Activer `MEMORY.md` (notes agent) |
| `user_profile_enabled` | `bool` | `true` | Activer `USER.md` (profil utilisateur ; un par personne en [mode entreprise](../enterprise.md#mémoire--celle-de-léquipe-et-celle-de-chacun)) |
| `memory_char_limit` | `u32` | `8000` | Budget caractères mémoire agent (200..32000) ; ≈ 40 entrées de 200 caractères |
| `user_char_limit` | `u32` | `4000` | Budget caractères profil user (100..16000) |
| `write_approval` | `bool` | `false` | `true` = demander carte pour `memory.add/patch/remove` |
| `review_interval` | `u32` | `6` | **Mémorisation automatique** : tous les N tours d'une conversation, un second appel du modèle (créneau `skills_hub`, outil `memory` seul) relit l'échange et la mémoire actuelle et écrit ce qui vaut d'être retenu (préférences, corrections, faits stables) sans que vous ayez à le demander ; une note « Remembered — … » apparaît dans la conversation. 0 = jamais (0..200). Au plancher de l'outil `config`. Les écritures repassent par les garde-fous de l'outil (plafond, motifs de menace, `write_approval`) |
| `consolidation.enabled` | `bool` | `false` | Revue périodique : un modèle relit `MEMORY.md` / `USER.md` et **propose** une version dédoublonnée et fusionnée. Réservé à l'humain (l'outil `config` ne le change pas) |
| `consolidation.interval_days` | `u32` | `7` | Jours entre deux revues (1..90) |
| `consolidation.min_entries` | `u32` | `8` | Un fichier de moins d'entrées n'est pas revu (3..200) |

**Consolidation de la mémoire.** La revue (toutes les `interval_days`, ou à la demande par le bouton « Proposer une consolidation » de la page Mémoire) envoie le texte de la mémoire au modèle du créneau `skills` du routage, sans outil, et n'accepte qu'une réponse **strictement plus courte** et sans motif de menace.

Rien n'est écrit : la proposition est un fichier `<données>/memory-proposals/<profil>/<memory|user>.json` que la page Mémoire montre (entrées gardées, retirées, ajoutées). *Appliquer* sauvegarde d'abord l'ancien texte dans `<données>/memory-backups/<profil>/` puis remplace le fichier ; une proposition périmée (le fichier a changé depuis) est refusée (409) et supprimée.

REST : `GET /api/memory/consolidation`, `POST /api/memory/consolidation/run`, `POST /api/memory/consolidation/{profil}/{memory|user}/approve|reject`. Une seule mémoire sans `memory.per_profile`, une par profil avec.

## `semantic` — Recherche par le sens

Éteinte par défaut. [Ce qu'elle fait, avec un exemple entièrement local](../documents.md#recherche-par-le-sens). Plancher de configuration ; redémarrage requis.

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Recherche par le sens dans les documents. `false` : ni index, ni appel |
| `provider` | `String` | `""` | Un nom de `providers`, du genre `openai-compatible` ; `<base_url>/embeddings` est appelé |
| `model` | `String` | `""` | Le modèle d'embeddings, tel que le nomme le fournisseur. Un autre refait l'index |
| `send_to` | `String` | `""` | La machine qui peut recevoir **tout le texte** des documents : l'hôte du `base_url` du fournisseur, recopié. Inutile pour `localhost`. Rien ne part tant que c'en est une autre |
| `local_only` | `bool` | `false` | Refuse tout modèle qui n'est pas sur `localhost`, même celui que nomme `send_to` |
| `exclude` | `[String]` | `[]` | Fichiers et dossiers jamais indexés ni envoyés, à toute profondeur, sans tenir compte des majuscules ni des accents : `"*.csv"`, `"rh/"`, `"@juridique/contrats"`. [Ce que fait chaque règle](../documents.md#ce-qui-ne-doit-pas-partir) |
| `exclude_workspaces` | `[String]` | `[]` | Noms d'agents et d'espaces partagés : rien de ce qui y est cherché n'est indexé ni envoyé |
| `exclude_marked` | `[String]` | `[]` | Un document dont le texte porte l'une de ces mentions (3 caractères au moins) n'est ni indexé ni envoyé |
| `query_prefix`, `document_prefix` | `String` | `""` | Ce que certains modèles veulent devant une question et devant un passage (`"query: "` et `"passage: "` pour e5) |
| `max_tokens_per_day` | `u64` | `5000000` | L'index s'arrête à ce total, tous appels comptés, et reprend le lendemain (UTC). `0` : sans limite |
| `usd_per_million` | `f64` | `0` | Prix du modèle en dollars par million de jetons, pour les dépenses et les budgets |
| `timeout_ms` | `u64` | `3000` | Ce qu'une recherche attend le modèle (200..20000) ; au-delà, les mots répondent |

## `skills` — Skills

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `true` | Activer le système de skills |
| `disabled` | `Vec<String>` | `[]` | Noms de skills désactivés par défaut (l'app prime via SQLite) |
| `index_max_bytes` | `u32` | `8192` | Budget index skills dans le prompt (1024..32768) |
| `locked` | `[String]` | `[]` | Skills que l'interface ne peut pas supprimer |
| `require_evaluation` | `bool` | `false` | Un skill écrit ou modifié par l'agent n'est servi qu'après la réussite de ses [cas d'essai](../skills.md#les-cas-dessai) |
| `model_review` | `bool` | `false` | Un modèle sans outil relit chaque version où les contrôles ne trouvent rien, et peut la retenir pour vous ([skills](../skills.md#la-vie-dun-skill-de-lagent)) |

Les skills sont dans `skills/` du dossier de données (non réglable). Création par l'agent, hub et tri automatique : voir l'[exemple complet](../../examples/config.example.yaml).

## `plugins` — Plugins

| Clé | Type | Défaut | Description |
|-----|------|--------|-------------|
| `enabled` | `[String]` | `[]` | Plugins toujours actifs, que l'interface ne peut pas désactiver |
| `disabled` | `[String]` | `[]` | Plugins jamais actifs ; cette liste gagne toujours |
| `app_activation` | `bool` | `true` | L'interface peut activer et désactiver un plugin installé |
| `install.enabled` | `bool` | `false` | L'interface peut installer depuis les sources de `install.sources` ; un plugin installé arrive désactivé |
| `clone_timeout_seconds` | `u64` | `300` | Délai de chaque étape Git d'une installation (1..3600) |
