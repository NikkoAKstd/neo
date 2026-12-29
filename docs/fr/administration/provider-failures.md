# Quand un fournisseur échoue

Un fournisseur qui limite, cale ou casse ne doit ni vous coûter le tour, ni être payé deux fois pour rien. Cette page dit ce que neo fait de chaque échec, dans quel ordre, et où le voir. Réglages : [`fallback`](../config/providers.md#fallback--modèles-de-secours-et-limites-de-débit), [`providers`](../config/providers.md#providers--providers-de-modèles).

## Chaque échec

| Échec | Nature | Autre clé | Modèle de secours | Nouvel essai sur le même modèle |
|---|---|---|---|---|
| `rate_limit` : HTTP 429 | passager | oui | oui | `rate_limit_retries` fois : quand le fournisseur le dit, sinon après 5 s puis 15 s |
| `server_error` : HTTP 5xx, ou erreur « surchargé » envoyée dans le flux | passager | non | oui | `transient_retries` fois |
| `network` : injoignable, coupé | ambigu | non | oui, et tout le fournisseur est évité | `transient_retries` fois |
| `timeout` : rien dans le délai `timeout_s`, HTTP 408 | ambigu | non | oui | une fois : chaque essai coûte à nouveau tout le délai |
| Flux coupé **avant** son premier mot | ambigu | non | à l'essai suivant | `transient_retries` fois |
| Flux coupé **après** son premier mot | ambigu | non | non : l'appel suivant évite le modèle | jamais : ce qui est arrivé est gardé, « continue » reprend |
| `auth` : HTTP 401, 403 | définitif | oui | seulement si `on` contient `auth` : un secours ne doit pas masquer une clé périmée | jamais |
| `context_exceeded` | définitif | non | seulement si `on` le contient, vers une plus grande fenêtre | jamais : le contexte est [compressé](../config.md) |
| Autre 4xx, réponse illisible, modèle refusé par le profil | définitif | non | non | jamais |
| Limite de sortie atteinte | pas un échec | non | non | le modèle est prié de continuer |

**Ambigu** veut dire que le fournisseur a pu travailler, et facturer, sans que la réponse arrive. neo ne compte que ce qu'un fournisseur déclare : un appel perdu ainsi se voit sur sa facture, pas dans neo.

**Aucun outil n'est exécuté deux fois par un nouvel essai.** Un outil démarre une fois la réponse entière reçue ; ce qui est retenté est un appel dont rien n'a été reçu.

## Dans quel ordre

1. **La clé suivante** du fournisseur (`api_key_envs`), aussitôt.
2. **Les modèles de secours** du modèle demandé, aussitôt, `max_switches` au plus. Ceux qui ne peuvent pas répondre sont sautés : au repos après un échec, fenêtre déclarée plus petite que la requête, sans image ou sans outil quand la requête en porte. Ce que neo ignore d'un modèle ne l'écarte jamais. `order: cheapest` va du moins cher au plus cher au lieu de suivre la liste.
3. **La même requête à nouveau**, plus tard : 1 s, 2 s, 4 s…, dont une part tirée au hasard pour que les conversations qui ont échoué ensemble ne reviennent pas ensemble. Quand le fournisseur donne une heure (`Retry-After` en secondes ou en date, `retry-after-ms`, `x-ratelimit-reset-*`), elle l'emporte. Au-delà de `rate_limit_max_wait_secs`, le tour s'arrête avec l'erreur.

Quand tous les modèles de la liste ont échoué, le tour s'arrête : ils ne sont pas tous redemandés.

Au plus, un appel est envoyé `(1 + max_switches) × (1 + essais)` fois, quoi qu'il arrive.

## Au repos

Un modèle qui échoue, à l'ouverture ou au milieu d'une réponse, est évité pendant `cooldown_secs`, ou aussi longtemps que son fournisseur l'a demandé, dix minutes au plus. Il est ensuite essayé comme un autre ; une réussite efface tout. Si toute la liste est au repos, tout est essayé quand même : neo ne refuse jamais une requête de lui-même. Cette mémoire ne survit pas au redémarrage du serveur, et un modèle sans secours n'est jamais évité.

## Arrêter

*Arrêter* agit aussitôt, pendant une attente comme pendant un appel : la connexion au fournisseur est fermée, plus rien n'est envoyé. Les sous-agents s'arrêtent avec leur conversation. Ils ont les mêmes essais, dans leur propre limite de temps.

## Voir ce qui s'est passé

- **Dans la conversation** : l'attente et sa cause, puis le modèle qui a pris le relais.
- **Dans les traces** (`telemetry.traces`) : sur l'appel au modèle, `neo.retries`, `neo.fallback.from`, `neo.fallback.reason`, `neo.fallback.skipped` (« modèle : pourquoi »), `error.type` ; un span `retry` par attente.
- **Dans le journal du serveur** : une ligne par bascule, par modèle sauté et par liste épuisée.
- **Dans les dépenses** : un appel auquel un secours a répondu est compté sous **son** nom et à son prix.

On y trouve des noms de modèles et les mots du tableau ci-dessus : jamais un prompt, une adresse, une clé ou le texte du fournisseur.
