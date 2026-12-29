# Choisir le modèle selon l'usage

Un modèle par usage, ou le modèle choisi pour vous selon la difficulté de la demande. [Toutes les sections](../config.md).

## `routing` — Un modèle par usage

`routing.<usage>` nomme un alias de `models` pour un usage (titres, compression, sous-agents `delegation`, `cron`, `kanban`…).

**`routing.plan`** : le modèle d'une conversation en **mode plan** — un modèle fort explore en lecture seule et rédige le plan, tandis que la conversation et ses sous-agents (`routing.delegation`, ou le `model:` d'un [agent personnalisé](../cli/customize.md#agents-personnalisés)) tournent sur un modèle rapide ; approuver le plan rend la main au modèle de la conversation.

L'effort de raisonnement et le mode rapide de la conversation ne s'appliquent pas au modèle du plan. Les plafonds en dollars de `budget:` comptent les tours de plan au prix du modèle de la conversation.

### `routing.auto` — Routage automatique par difficulté

Un modèle « routeur » (**Jev** de TypeSafe, disponible sur OpenRouter) classe chaque tour en `simple`, `intermediate` ou `complex` ; le tour tourne sur le modèle que vous avez déclaré pour ce palier (tous ses tours d'outils compris ; le palier est choisi une fois, d'après le message).

```yaml
models:
  jev:    {provider: openrouter, model: typesafe/jev-1.14}   # le routeur : il ne sert jamais de chat
  rapide: {provider: openrouter, model: …}
  moyen:  {provider: openrouter, model: …}
  fort:   {provider: openrouter, model: …}
routing:
  auto:
    router: jev
    simple: rapide
    intermediate: moyen
    complex: fort
    fallback_tier: intermediate   # si Jev échoue, tarde ou doute
    min_confidence: 0.5           # 0 (défaut) : on suit toujours le gagnant
    timeout_s: 8
```

**Ce n'est pas systématique** : `auto` (nom réglable par `alias:`) est un alias virtuel qu'on choisit comme n'importe quel modèle. Seul ce qui le nomme est routé ; un agent qui nomme un autre modèle garde ce modèle, sans appel au routeur :

| Où | Comment |
|----|---------|
| conversation | `/model auto` (CLI), le sélecteur de modèle de la WebUI, `neo chat --model auto` |
| profil | `default_model: auto` |
| agent personnalisé | `model: auto` dans `agents/<nom>.md` (routé d'après la tâche déléguée) |
| sous-agents | `routing.delegation: auto` |

**Ce que reçoit le routeur.** Jev n'est pas un modèle de chat : neo l'appelle par l'API Decisions d'OpenRouter (`POST <base_url>/decisions`, une question `choice` dont les critères sont les trois paliers) avec la clé du provider du routeur, et ne lui envoie que le message (6 000 caractères au plus).

`instructions`, `simple_hint`, `intermediate_hint` et `complex_hint` remplacent les descriptions intégrées des paliers. `effort_instructions`, `effort_low_hint`, `effort_medium_hint` et `effort_high_hint` font de même pour la question de l'effort (`effort: router`).

Dans la WebUI, le formulaire montre cette grille en clair, modifiable, avec « Rétablir la grille d'origine » ; un texte identique à l'intégré est enregistré vide.

Les travaux d'arrière-plan (titres, résumés, cron…) ne passent jamais par le routeur : `auto` y vaut le modèle du `fallback_tier`. Autoriser `auto` dans `models.allowed` d'un profil autorise ses trois paliers. Le journal du serveur note le palier choisi de chaque tour (jamais le message).

**Coûts** : le registre du jour (`usage_ledger`, widget Dépenses, plafonds `budget:` du jour et du tour) compte chaque appel sous le modèle du palier qui l'a servi, à son prix ; l'appel à Jev lui-même y figure aussi, sous le modèle du routeur, au coût facturé que sa réponse rapporte (`usage.cost`), sinon à son prix déclaré. Pour un sous-agent, il compte dans la session de son parent.

**Par palier** : `GET /api/analytics/cost` renvoie `by_tier` (`simple`, `intermediate`, `complex` et `router` : dollars, jetons et appels des seuls tours routés, qui ne se mélangent donc pas à un modèle de palier utilisé en direct) ; `GET /api/analytics/usage` et `/models` comptent les sessions par modèle qui a servi l'appel (les modèles des paliers et le routeur, jamais `auto`).

Plancher de config (coûts) ; demande un redémarrage.

**Effort de raisonnement.** `effort` choisit qui règle l'effort du tour routé (le raisonnement se facture comme de la sortie, donc il pèse sur le coût plus que Jev ne le fait) :

| `effort` | Effet |
|---|---|
| `off` (défaut) | l'effort de la conversation ne change pas |
| `tier` | un effort par palier : `simple_effort` (défaut `low`), `intermediate_effort` (`medium`), `complex_effort` (`high`) ; sans appel de plus |
| `router` | Jev choisit `low`, `medium` ou `high` par une seconde question de la même requête Decisions ; en cas d'échec ou de doute (`min_confidence`), l'effort du palier |

`max_effort` (défaut `high`) plafonne l'effort routé, quel que soit le mode. Niveaux acceptés : `none` (l'effort par défaut du fournisseur), `minimal`, `low`, `medium`, `high`, `xhigh`, `max` ; `low`, `medium` et `high` y sont des positions dans l'échelle du modèle (voir ci-dessous), et un modèle sans raisonnement l'ignore.

L'effort routé remplace celui de la conversation pour ce tour seulement, et seulement quand le modèle choisi est `auto`. Le journal du serveur le note (`-> complex (fort), effort high`).

**Où on le voit.** Dans la WebUI (Réglages › Configuration › Modèles et routage), la carte « Routage automatique par difficulté » est un formulaire dans l'ordre où on le remplit (routeur, un modèle par palier, effort, avancé), enregistré d'un bloc. Chaque tour routé affiche aussi, très discrètement, le palier évalué et l'effort :

- une petite ligne grise sous la première réponse de la WebUI (« Complexe · effort élevé », non conservée au rechargement) ;
- une note `… complex · effort high → modèle` dans la CLI ;
- un événement `routed` en `--json` (`status.update` de type `routed` côté WebUI/RPC).

Quand le routeur n'a pas pu trancher (erreur, délai, doute sous `min_confidence`), le palier de repli est signalé « (repli) » et le journal du serveur en donne la cause (`[fallback: …]`).

```yaml
routing:
  auto:
    router: jev
    simple: rapide
    intermediate: moyen
    complex: fort
    effort: router        # off | tier | router
    max_effort: high
```

**Quels modèles derrière Jev ?** Relevé du 2026-12-16 sur OpenRouter (modèles qui gèrent les outils, hors `:batch`).

- **Prix** en dollars par million de tokens (entrée / sortie).
- **Coût** d'un tour type de 20 000 tokens en entrée et 1 000 en sortie, sans cache.
- **Score** de l'Artificial Analysis Intelligence Index (AA), rapporté à Claude Sonnet 5.5 (55 = 100 %).

Les scores viennent d'agrégateurs tiers (version de l'index pas toujours indiquée, un même modèle parfois donné à deux scores) et mesurent un raisonnement général, **pas la fiabilité des appels d'outils en boucle** : validez un candidat sur vos cas avec [`neo eval`](../cli/eval.md#cas-de-test--neo-eval) avant de le mettre derrière un palier. Les prix bougent et varient d'un hébergeur à l'autre ; déclarez `price_input` / `price_output` dans `models`.

| Palier | Modèle | Score AA | % Sonnet 5.5 | Prix | Coût / tour |
|---|---|---|---|---|---|
| simple | `deepseek/deepseek-v4.1-flash-1214` | 41 | 75 % | 0,035 $ / 0,22 $ | 0,0009 $ |
| simple | `anthropic/claude-haiku-5.5` | 37 | 67 % | 0,10 $ / 0,50 $ | 0,0025 $ |
| simple | `meta/muse-ember` | 36 | 65 % | 0,10 $ / 0,50 $ | 0,0025 $ |
| simple | `minimax/minimax-m3.1-flash` | 29 | 53 % | 0,075 $ / 0,30 $ | 0,0018 $ |
| simple | `z-ai/glm-5.3-flash` | 28 | 51 % | 0,042 $ / 0,18 $ | 0,0010 $ |
| intermediate | `openai/gpt-6.2-sol` | 57 | 104 % | 2 $ / 10 $ | 0,050 $ |
| intermediate | `google/gemini-3.7-flash` (score déclaré par Google) | 56 | 102 % | 0,75 $ / 3,75 $ | 0,019 $ |
| intermediate | `anthropic/claude-sonnet-5.5` | 55 | 100 % | 2 $ / 10 $ | 0,050 $ |
| intermediate | `minimax/minimax-m4` | 47 | 85 % | 0,80 $ / 3,10 $ | 0,019 $ |
| intermediate | `deepseek/deepseek-v4.1-flash-1214` | 41 | 75 % | 0,035 $ / 0,22 $ | 0,0009 $ |
| complex | `anthropic/claude-opus-5.5` | 59 | 107 % | 4 $ / 20 $ | 0,100 $ |
| complex | `openai/gpt-6-astra` | 57 | 104 % | 10 $ / 50 $ | 0,250 $ |
| complex | `openai/gpt-6.2-sol` | 57 | 104 % | 2 $ / 10 $ | 0,050 $ |
| complex | `google/gemini-3.7-flash` (score déclaré par Google) | 56 | 102 % | 0,75 $ / 3,75 $ | 0,019 $ |
| complex | `anthropic/claude-sonnet-5.5` | 55 | 100 % | 2 $ / 10 $ | 0,050 $ |

Pour rester chez Claude : Haiku 5.5 (simple), Sonnet 5.5 (intermediate), Opus 5.5 (complex), soit environ 0,0025 $, 0,05 $ et 0,10 $ par tour. Attention à l'identifiant exact : `deepseek-v4.1-flash-1017` ne fait que 32 et coûte 0,50 $ en sortie. L'appel à Jev lui-même coûte de l'ordre de 0,00002 $ (483 tokens d'entrée, sortie gratuite).

Contrat vérifié le 2026-12-16 par un appel réel : `POST https://openrouter.ai/api/v1/decisions` avec `model: typesafe/jev-1.14` répond `answers.tier.choice` (`complex`), `probabilities` et `usage.cost` en dollars.

L'identifiant `typesafe/jev-1.14` ne figure pas dans `GET /models` (seul `typesafe/jev-router` y est) : déclarez-le quand même dans `models` (la WebUI le fait pour vous : Réglages › Modèles et routage › « Modèle de décision »).

N'utilisez pas `typesafe/jev-router` : c'est un routeur de chat, `/decisions` répond `400 Model … does not exist` et chaque tour retombe sur le palier de repli. Un modèle de décision annonce la sortie `decisions` dans le catalogue d'OpenRouter.
