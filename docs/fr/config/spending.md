# Limiter la dépense

Les plafonds en jetons et en dollars, et ce qui rend les longues conversations moins chères. [Toutes les sections](../config.md).

## `budget` — Plafonds de consommation

Tous facultatifs (absent = pas de plafond) ; réservés à l'humain (l'outil `config` de l'agent ne peut pas les changer).

| Clé | Rôle |
|---|---|
| `turn_rounds` | tours d'outils au plus par tour (jamais plus que `tools.max_rounds`) |
| `turn_tokens` | tokens (entrée + sortie) au plus par tour |
| `turn_usd` | dollars au plus par tour |
| `daily_tokens` | tokens au plus par jour UTC, agent principal **et sous-agents**, tous les profils |
| `daily_usd` | dollars au plus par jour UTC |
| `profiles.<nom>` | mêmes clés, qui remplacent champ par champ celles du dessus pour ce profil |

Un plafond par tour atteint clôt le tour par une réponse en clair (les outils sont refusés) ; un plafond du jour atteint refuse le tour suivant avec un message.

**Comment les dollars sont comptés.** Avec `price_input` / `price_output` du modèle (par million de tokens).

- **Pas de prix déclaré** : le modèle prend le **prix indicatif de la table intégrée** quand elle le connaît (identifiant exact ; `scripts/model-table/gen_prices.py` la régénère depuis le catalogue public d'OpenRouter, prix de revente), sinon il compte 0 $, et le démarrage le signale si un plafond en dollars existe.
- **Coût réellement facturé** : quand le fournisseur le rapporte (OpenRouter : `usage.cost`, remise de cache comprise), neo le cumule (`usage_ledger.cost_nusd`, en nano-dollars) et il prime sur l'estimation par tarif, qui ne sert plus que pour les fournisseurs sans coût rapporté ; l'historique antérieur garde l'estimation.
- **Cache** : les tokens d'entrée que le fournisseur relit de son cache comptent au `price_cache_read` du modèle ; à défaut, à la remise publiée pour ce modèle, appliquée à `price_input` ; et au plein tarif si aucune remise n'est connue, pour qu'un plafond ne soit jamais dépassé sans qu'on le voie. L'écriture dans le cache, que certains fournisseurs facturent un peu plus cher que l'entrée, compte au prix d'entrée.

Les tâches planifiées suivent les plafonds du profil `default`. Le décompte du jour se lit dans la table `usage_ledger`.

## `compression.prune_tool_results` — Longues conversations allégées

`true` par défaut. Dans une longue conversation, l'essentiel de ce qui est renvoyé au modèle à chaque appel vient de vieux résultats d'outils : fichiers lus, sorties de commandes, pages web. Quand la conversation est grande, neo remplace les anciens par une ligne dans ce que lit le **modèle** ; les derniers restent entiers, et vous voyez toujours tout. L'agent relance l'outil s'il a besoin du contenu.

- **Par gros paquets, jamais un par un** : chaque retrait fait relire une fois la conversation au prix fort par le fournisseur ; neo attend donc qu'un paquet libère au moins 32 000 tokens et 40 % de la conversation.
- **Grands modèles seulement** : il agit quand le seuil du résumé (`compression.threshold` × la fenêtre du modèle) atteint 200 000 tokens, par exemple avec une fenêtre de 1M. En dessous, le résumé suffit.
- Jamais retirés : ce que vous avez écrit, les réponses, les modifications, les skills, les rapports de sous-agents, les résultats MCP.
- Avec `compression.enabled: false`, rien n'est retiré.

## `compression.resume_idle_minutes` — Reprise économe

0 par défaut (désactivé), 0..=1440. Quand une conversation reprend après au moins ce nombre de minutes d'inactivité (le cache de prompt du fournisseur a alors expiré) et que son historique dépasse environ 8 000 tokens, il est résumé AVANT le tour par le même chemin que `session.compress` (modèle `routing.compression`, derniers tours conservés), au lieu d'être renvoyé en entier au prix fort.

Jamais pour une tâche planifiée ni un tour caché, ni pour une conversation servie par un harnais externe ; en cas d'échec du résumé, l'historique reste intact.

Le résumé est destructif (les messages remplacés sont supprimés) : à activer en connaissance de cause. Se règle dans `config.yaml` ou dans Réglages → Configuration (clé `compression.resume_idle_minutes`) ; pris en compte au redémarrage du serveur.
