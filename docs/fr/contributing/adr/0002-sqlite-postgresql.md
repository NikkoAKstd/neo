# 0002 — SQLite par défaut, PostgreSQL pour HA
- Date: 2026-12-13
- Statut: Proposé
- Décideurs: les mainteneurs
- Portée: Global, Crate:store, Crate:server

## Contexte

Le serveur doit persister : profils, projets, sessions, messages, skills, mémoire, config, métriques, audit log.
Deux modes de déploiement :
- **Personal** : VPS unique, Tailscale, 1–5 utilisateurs, pas de DBA, simplicité max
- **Enterprise** : Kubernetes, PostgreSQL managé, SSO, HA, multi-locataire, RGPD, audit chaîné

SQLite : zero-conf, fichier unique, ACID, WAL mode, backup trivial (copie), assez perf pour < 10k req/s.
PostgreSQL : HA native, réplication, connection pooling, requêtes complexes, multi-utilisateur réel, mais ops lourdes.

## Décision

**SQLite (mode WAL) comme store par défaut et unique pour le mode `personal`. PostgreSQL (via `database.url_env`) uniquement pour le mode `enterprise` avec HA activé.**

Détails :
- `crates/store` implémente `Store` trait avec deux backends : `SqliteStore` + `PostgresStore`
- `config.yaml` : `mode: personal | enterprise` + `database.url_env` (optionnel, requis si enterprise)
- Migrations : `sqlx` pour les deux, fichiers `migrations/` communs (compatibles)
- Tests CI : job `postgres` (service postgres:16) valide le backend Postgres
- HA : `docs/fr/high-availability.md` documente le basculement, réplication, PITR

## Conséquences

### Positives
- Personal = 0 config DB, backup = `cp data/neo.db`, migration trivial
- Enterprise = PostgreSQL standard, pas de fork, outillage existant (Patroni, pgBouncer)
- Un seul trait `Store` → swap backend sans casser l'API serveur

### Coûts / Risques
- Divergence schémas possible (types JSON, indexes, verrous) → tests croisés obligatoires
- SQLite WAL : verrou écrivain unique → pas d'écriture parallèle vraie (OK pour personal)
- Migration personal → enterprise = export/import (pas de réplication live)

### Réversibilité
- **Facile** pour personal (SQLite seulement)
- **Coûteuse** pour enterprise (infra PostgreSQL, migrations, HA)

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| PostgreSQL seulement | Trop lourd pour personal (VPS 1 Go RAM, pas de DBA) |
| SQLite seulement | Pas de HA, pas de multi-writer, pas d'audit chaîné enterprise |
| Embedded SQL (sled, redb) | Moins standard, pas d'outillage backup/replication, maturité moindre |
| Fichiers JSON/TOML | Pas ACID, pas de requêtes, corruption silencieuse |

## Validation

- **Test automatisé** : `cargo test -p neo-store -p neo-server` (SQLite) + job CI `postgres` (PostgreSQL)
- **Métrique** : `neo_store_latency_seconds` p99 < 50 ms (SQLite), < 100 ms (PostgreSQL)
- **Revue** : toute migration `migrations/` → revue dédiée + test des deux backends
- **Doc** : `docs/fr/high-availability.md` + `config.md` à jour