# 0007 — Ne pas retester un contenu déjà testé
- Date: 2026-12-31
- Statut: Proposé
- Décideurs: les mainteneurs
- Portée: Infra, Global

## Contexte

La CI tourne sur chaque pull request, puis à chaque merge ([0006](0006-ci-sur-pr.md)). Sur 37 merges, 34 contenaient exactement les fichiers que leur pull request venait de tester. La version 1.23.0 a passé quatre fois la même CI, et une publication attendait la dernière.

## Décision

**Réutiliser le résultat d'une CI réussie quand elle a testé exactement les mêmes fichiers.**

- Le job `green` de `ci.yml` dépose un artefact `ci-green-ARBRE` quand tous les contrôles ont tourné et réussi. `ARBRE` est l'empreinte git de tous les fichiers, workflows compris.
- Le job `plan` (`scripts/ci-green.sh`) le cherche. Il vérifie auprès de GitHub que l'exécution vient de ce dépôt, que c'est bien `ci.yml`, qu'elle a réussi, et que son commit a lui-même ce contenu. Un nom d'artefact ne suffit donc pas.
- Ce qui dépend du monde extérieur (`deny`, `audit`, `supply-chain`) est toujours revérifié.
- Au moindre doute, tout tourne.

## Conséquences

### Positives
- Un merge et sa publication n'attendent plus un résultat déjà connu.
- Environ 80 minutes de machine en moins par merge.

### Coûts / Risques
- **Un job sauté compte comme réussi** pour les règles du dépôt. Une erreur dans `plan` pourrait donc laisser passer du code non testé. D'où la condition `reuse != 'true'`, qui lance tout si `plan` échoue, et `always()` sur `test` et `postgres`, qui bloque la fusion si la CI est annulée pendant `plan`.
- Un test instable qui a réussi une fois n'est pas rejoué au merge. La série hebdomadaire de sécurité et `nightly.yml` restent.
- Une image de machine GitHub qui change n'est vue qu'à la pull request suivante. Un résultat ne sert que 7 jours.

### Réversibilité
- **Facile** : faire répondre `reuse=false` à `scripts/ci-green.sh`.

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| Ne plus lancer la CI au merge | rien ne dirait qu'un merge contient autre chose que la pull request |
| Filtres par dossier | 38 des 45 derniers merges touchent au code Rust : presque aucun gain |
| Se fier au seul nom de l'artefact | une branche peut en déposer un sous n'importe quel nom |
| File de fusion (*merge queue*) | n'évite pas la CI du merge vers `main`, et ajoute une attente |

## Validation

- `scripts/test-ci-green.sh`, dans le contrôle `shell` : fork, échec, exécution annulée ou en cours, preuve expirée, autre contenu, API en panne.
- Le *Summary* de chaque exécution réutilisée nomme celle dont elle dépend.
