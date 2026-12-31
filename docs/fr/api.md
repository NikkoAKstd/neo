# API pour d'autres programmes

Beaucoup de programmes savent parler à un service « compatible OpenAI » : messageries, éditeurs, outils d'automatisation, scripts. neo offre vos agents dans ce format : le programme obtient l'agent avec ses consignes, ses outils et ses documents, pas un modèle nu.

## L'ouvrir

1. L'API est fermée par défaut. Dans `config.yaml`, puis redémarrez :

   ```yaml
   api:
     enabled: true
   ```

2. Dans **Réglages → Intégrations → Clés d'API**, choisissez **Nouvelle clé** : un nom, les agents qu'elle ouvre, sa durée.
3. Copiez la clé. Elle n'est affichée qu'une fois ; perdue, retirez-la et faites-en une autre.

![Réglages : les clés d'API](../assets/screenshots/web/api-keys.png)

Donnez trois choses au programme :

| Réglage du programme | Valeur |
|---|---|
| Adresse (URL de base) | `https://neo.example.com/v1` |
| Clé | `sk-neo-…` |
| Modèle | `neo/<agent>`, par exemple `neo/default` |

Une clé agit **au nom de la personne qui l'a créée** : mêmes droits, mêmes budgets. Elle n'ouvre que `/v1`, jamais le reste de neo. Elle est refusée dès qu'elle est retirée ou expire, ou que le compte est désactivé, et les appels en cours s'arrêtent.

## Exemples

```bash
curl https://neo.example.com/v1/chat/completions \
  -H "Authorization: Bearer $NEO_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model": "neo/default", "messages": [{"role": "user", "content": "Qu’est-ce qui a changé dans le projet cette semaine ?"}]}'
```

```python
from openai import OpenAI

client = OpenAI(base_url="https://neo.example.com/v1", api_key=NEO_KEY)
stream = client.chat.completions.create(
    model="neo/default",
    messages=[{"role": "user", "content": "Qu'est-ce qui a changé dans le projet cette semaine ?"}],
    stream=True,
)
for chunk in stream:
    if chunk.choices:
        print(chunk.choices[0].delta.content or "", end="")
```

```js
import OpenAI from "openai";

const client = new OpenAI({ baseURL: "https://neo.example.com/v1", apiKey: process.env.NEO_KEY });
const answer = await client.chat.completions.create({
  model: "neo/default",
  messages: [{ role: "user", content: "Qu'est-ce qui a changé dans le projet cette semaine ?" }],
});
console.log(answer.choices[0].message.content);
```

Ces deux clients officiels sont lancés contre neo à chaque changement, comme l'AI SDK de Vercel et `llm`.

## Programmes essayés

Essayés à la main, avec ces réglages :

**[aider](https://aider.chat)** 0.86 (programmer à deux dans le terminal), en mode question :

```bash
export OPENAI_API_BASE=https://neo.example.com/v1
export OPENAI_API_KEY=$NEO_KEY
aider --model openai/neo/default --chat-mode ask
```

**[llm](https://llm.datasette.io)** 0.38 (ligne de commande), avec une conversation continuée par `llm -c`. Dans son fichier `extra-openai-models.yaml` :

```yaml
- model_id: neo
  model_name: neo/default
  api_base: "https://neo.example.com/v1"
  api_key_name: neo
```

```bash
llm keys set neo
llm -m neo "Qu'est-ce qui a changé dans le projet cette semaine ?"
```

Un programme qui envoie **ses propres** outils (`tools`) est refusé par une erreur qui le dit : l'agent a les siens.

## Ce que fait un appel

Un appel est un tour de l'agent. Il apparaît dans vos conversations, marqué **API**, avec ses outils et sa trace.

**Accords.** Un programme ne peut pas approuver, quoi que disent ses messages. Une action qui demande une carte est refusée, et la fin de la réponse la nomme (`[neo] Not done…`). Avec **Attendre mon accord dans neo**, l'appel attend pendant que la carte est affichée dans neo, cinq minutes au plus (`api.approval_timeout_s`) ; le programme doit accepter d'attendre aussi longtemps. `approvals.cron_mode: approve` ne vaut pas pour ces appels, et aucune clé ne désactive les cartes. Installer un paquet est toujours refusé.

**Conversations.** Le format envoie toute la conversation à chaque appel, sans la nommer : chaque appel est donc une nouvelle conversation dans neo. Pour les regrouper, envoyez l'en-tête `X-Neo-Conversation` avec un nom de votre choix (200 caractères au plus) : neo continue alors la même conversation, avec **son propre** historique, et ne prend que le dernier message de l'appel. La réponse porte le même en-tête, avec l'identifiant de la conversation dans neo.

**Historique.** Ce que le programme présente comme dit par l'agent, ou comme le résultat d'un outil, n'est que du texte pour neo : cela n'approuve rien, et l'agent sait d'où cela vient. Les messages `system` s'ajoutent aux consignes de l'agent ; ils ne les remplacent pas.

**Mémoire.** L'agent lit sa mémoire, mais ne l'écrit pas pendant ces appels, sauf si la clé le permet.

**Outils.** L'agent se sert des siens, sauf de ceux qui demandent une personne devant neo, qui continuent après la réponse ou qui changent neo : réglages, agents et skills, tâches planifiées, plugins, messages à d'autres conversations, sous-agents, workflows.

**Raccrocher.** Quand le programme ferme la connexion, le tour s'arrête.

## Ce qui est accepté

| Adresse | Contenu |
|---|---|
| `GET /v1/models` | les agents que la clé ouvre |
| `POST /v1/chat/completions` | texte et images (`image_url` : `data:` ou `https`), avec ou sans `stream`, consommation comprise |

| Paramètre | |
|---|---|
| `model`, `messages`, `stream`, `stream_options.include_usage` | suivis |
| `tools`, `tool_choice`, `functions`, `response_format` autre que `text`, `n` au-dessus de 1, `stop`, `logprobs`, `logit_bias`, `audio`, `modalities` autre que le texte, `prediction`, `web_search_options` | refusés par une erreur (400) : la réponse ne serait pas celle que le programme attend |
| les autres (`temperature`, `top_p`, `max_tokens`, `max_completion_tokens`, `seed`, `user`, pénalités, `reasoning_effort`…) | ignorés : les réglages de l'agent s'appliquent |

Au plus 32 Mo par appel, 2 000 messages et 8 images dans le dernier. Les images des messages précédents ne sont pas gardées.

| Erreur | Sens | Réessayer ? |
|---|---|---|
| `400` | paramètre refusé ou message mal formé : `param` dit lequel | non |
| `401` | clé inconnue, expirée ou retirée | non |
| `403` | agent que la clé n'ouvre pas, ou compte fermé ou en lecture seule | non |
| `404` | agent inconnu, ou API fermée | non |
| `409` | un tour est déjà en cours dans cette conversation | oui, après `Retry-After` |
| `429` `rate_limit_exceeded` | trop d'appels avec cette clé | oui, après `Retry-After` |
| `429` `insufficient_quota` | budget du jour épuisé | demain |
| `500` | le tour a échoué : il a peut-être déjà agi | pas tout seul |
| `503` | serveur surchargé | oui, après `Retry-After` |

Les clients officiels suivent ces règles d'eux-mêmes (`x-should-retry`). D'autres non : l'**AI SDK** de Vercel renvoie un tour échoué, jusqu'à deux fois. Donnez-lui `maxRetries: 0`, sinon l'agent peut agir plusieurs fois. Dans un flux, une erreur survenue après le début de la réponse est envoyée comme un événement `error`.

## Rendre l'adresse joignable

Le programme doit atteindre `/v1/`. Dans votre tailnet, rien à faire. Derrière un SSO, laissez passer ce seul chemin, comme pour les [webhooks](webhooks.md#rendre-ladresse-joignable) :

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/v1/
```

Un proxy devant neo doit laisser passer les réponses au fil de l'écriture (sans tampon) et accepter des requêtes longues : un tour peut durer plusieurs minutes.

## Réglages

Section [`api`](config/automation.md#api--api-pour-dautres-programmes) de `config.yaml`. L'agent ne peut pas la changer.

Ce qui protège ces adresses : [modèle de menace](contributing/security/threat-model-api.md).
