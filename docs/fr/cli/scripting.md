# Dans les scripts et les éditeurs

Lire la réponse depuis un programme, rejouer une panne, plafonner un tour. [La CLI](../cli.md).

## Sortie JSON et schéma

Avec `-q`, `--output-format json` écrit sur stdout **un seul objet** à la fin du tour (les notes restent sur stderr) ; `stream-json` écrit d'abord une ligne `{"type":"init","session_id":…}`, puis **une ligne par événement** (`message_delta`, `tool_start`, `tool_complete`, `message_complete`, `compacted`, `error`…), puis le même objet final :

```json
{"type":"result","subtype":"success","is_error":false,"session_id":"…","result":"…",
 "usage":{"prompt_tokens":812,"completion_tokens":96,"cached_tokens":640},"tool_calls":2,"tool_errors":0,"duration_ms":4180}
```

`subtype` : `success`, `error`, `interrupted`, `schema_mismatch`, `budget_exceeded` (avec `limit` : `rounds`, `tokens` ou `cost`). `cost_usd` s'ajoute quand le modèle déclare `price_input` et `price_output`. `finish_reason: "length"` s'ajoute quand la réponse est incomplète : le modèle a atteint sa [limite de sortie](../config/models.md#modelsaliasmax_output_tokens--la-plus-longue-réponse).

`--json-schema` (JSON en ligne, ou `@schema.json`) ajoute la consigne au message, puis extrait la réponse, la **valide** et la rend dans `structured_output`. Même sous-ensemble de JSON Schema que `delegate_task` (`type`, `properties`, `required`, `items`, `enum`, bornes ; pas de `$ref` ni de motifs). Une réponse non conforme donne `subtype: "schema_mismatch"` et le code de sortie 1.

## Reprise après une panne

Quand un tour échoue sur une panne **passagère** (réseau coupé, délai dépassé, limite de débit, erreur 5xx du fournisseur), `neo -q` sort avec le code **4** (la sortie JSON porte `"retryable": true`) au lieu de 1, et affiche la commande à rejouer : `neo --resume <session> --retry`. Une clé refusée, un contexte trop grand ou un modèle interdit restent en code 1 : les rejouer ne servirait à rien.

`--retry` ne prend pas de message : il relit la fin de la session. Si le tour a échoué avant tout outil, le message de la personne est rejoué tel quel (la réponse partielle est retirée, rien n'est envoyé deux fois). Si des outils ont déjà agi, l'historique est gardé et le modèle reçoit « Continue where you stopped. » (les outils ne sont pas rejoués). Si le dernier tour s'est terminé, il n'y a rien à rejouer (erreur).

## Plafonds d'un tour

`--max-turns N` (au plus `tools.max_rounds`), `--max-tokens N` (invite + réponse, tous les appels du tour) et `--max-budget-usd X` (d'après `price_input` / `price_output` du modèle, en dollars par million de tokens ; refusé sans prix) arrêtent les **outils** d'un tour qui a trop dépensé : l'appel en cours est refusé, le modèle répond en clair avec ce qui est fait, et la requête sort avec le code **3**.

Le plafond se vérifie à la fin de chaque appel au modèle : le dernier peut le dépasser. Les tokens des sous-agents ne comptent pas dans ces plafonds par tour (ils comptent dans le budget du jour).

Des plafonds permanents (par tour, par jour, par profil) se posent dans la section `budget:` de `config.yaml` : voir [config.md](../config/spending.md#budget--plafonds-de-consommation).

## Entrée `stream-json`

`--input-format stream-json` (avec `-q`) lit **une ligne JSON par message** sur stdin et exécute un tour par message `user`, dans la même session : un script pilote ainsi une longue session sans relancer `neo`. Les sorties suivent `--output-format` (un objet résultat par tour).

```json
{"type":"user","text":"Lis README.md et résume-le"}
{"type":"interrupt"}
{"type":"approval_response","id":"…","decision":"once"}
{"type":"clarify_response","id":"…","answers":["blue"]}
```

Quand le tour a besoin d'un accord ou d'une réponse, la CLI écrit sur stdout une ligne `approval_request` / `clarify_request` portant un `id` ; répondez avec le message correspondant (sans réponse, la demande reste en attente ; au plus 64 demandes ouvertes). La fin de stdin termine la session.

## Éditeurs : `neo acp`

`neo acp` fait de neo l'agent d'un éditeur (Zed, JetBrains, Neovim…) par l'Agent Client Protocol ; `neo acp install zed` ou `neo acp install jetbrains` écrit le réglage de l'éditeur. Diffs, terminal, reprise des conversations, modes, et ce que ce mode n'isole pas : [`docs/fr/editors.md`](../editors.md).
