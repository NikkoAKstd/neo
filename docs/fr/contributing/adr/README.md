# Architecture Decision Records (ADR)

Ce répertoire documente les décisions d'architecture significatives du projet `neo`.

## Format

Chaque ADR suit ce modèle :

```markdown
# NNNN — Titre
- Date · Statut (Proposé|Accepté|Remplacé par NNNN) · Décideurs · Portée
## Contexte      (problème, contraintes, forces en présence)
## Décision      (une phrase à l'impératif, puis le détail implémentable)
## Conséquences  (positives / coûts / réversibilité : facile-coûteuse-irréversible)
## Alternatives écartées  (tableau option → pourquoi écartée)
## Validation    (test, métrique, revue qui prouve que la décision tient)
```

## Index

| ADR | Titre | Statut | Date |
|-----|-------|--------|------|
| [0001](0001-isolation-outils.md) | Isolation des outils (démon séparé, utilisateur distinct, cgroups v2, réseau borné) | Proposé | 2026-12-13 |
| [0002](0002-sqlite-postgresql.md) | SQLite par défaut, PostgreSQL pour HA | Proposé | 2026-12-13 |
| [0003](0003-canal-approbation.md) | Canal d'approbation unifié (WebSocket + CLI) | Proposé | 2026-12-13 |
| [0004](0004-mode-plan.md) | Mode plan (lecture seule, proposition, validation) | Proposé | 2026-12-13 |
| [0006](0006-ci-sur-pr.md) | CI sur les pull requests | Accepté | 2026-12-25 |
| [0007](0007-reutiliser-ci.md) | Ne pas retester un contenu déjà testé | Proposé | 2026-12-31 |

## Conventions

- **Numérotation** : séquentielle, 4 chiffres, zéro-paddée
- **Statuts** : `Proposé` → `Accepté` → `Remplacé par NNNN` (jamais supprimé)
- **Portée** : `Global` (tout le projet), `Crate:xxx` (crate spécifique), `Infra` (déploiement/CI)
- **Décideurs** : les mainteneurs, ou les personnes qui ont tranché

## Création d'un nouvel ADR

1. Copier `0000-template.md` (ce fichier sans l'index)
2. Incrémenter le numéro
3. Remplir toutes les sections
4. Ajouter la ligne dans l'index ci-dessus
5. Soumettre en PR pour revue