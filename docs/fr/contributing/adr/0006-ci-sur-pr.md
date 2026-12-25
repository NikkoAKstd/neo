# 0006 — CI sur les pull requests
- Date: 2026-12-25
- Statut: Accepté
- Décideurs: les mainteneurs
- Portée: Infra, Global

## Contexte

Tant que le dépôt était privé, chaque minute de GitHub Actions était facturée. La CI ne tournait donc qu'à la main, et tout reposait sur `scripts/ci-local.sh`, que rien ne vérifiait avant un merge.

Sur un dépôt public, les machines standard de GitHub sont gratuites.

## Décision

**Lancer toute la CI (`ci.yml`) sur chaque pull request et à chaque merge sur `main`.**

- Un nouveau push sur une branche annule l'exécution précédente.
- `scripts/ci-local.sh` reste la même liste de contrôles, à lancer chez soi avant de pousser.
- `nightly.yml` et `docker.yml` restent lancés à la main : ils sont longs ou publient quelque chose.
- Aucun secret n'est donné aux exécutions venant d'un fork.

## Conséquences

### Positives
- Une régression se voit avant le merge, pas à la release.
- Un contributeur extérieur a les mêmes vérifications que les mainteneurs.

### Coûts / Risques
- Environ une heure de machine par exécution complète, et l'attente qui va avec.
- Sur un dépôt privé, ces minutes sont facturées : les jobs s'y sautent d'eux-mêmes, sauf lancement manuel.

### Réversibilité
- **Facile** : remettre `workflow_dispatch` seul dans `ci.yml`.

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| Seulement `fmt` et `clippy` | laisse passer les régressions de comportement |
| CI locale seule | rien ne prouve qu'elle a été lancée |
| Machines auto-hébergées | une infrastructure à tenir, et du code venu de forks sur nos serveurs |

## Validation

- Les contrôles de `ci.yml` apparaissent sur chaque pull request.
- Toute exception à `fmt` ou `clippy` (`#[allow(...)]`) est justifiée en commentaire et relue.
