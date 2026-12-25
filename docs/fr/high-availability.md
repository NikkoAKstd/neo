# Haute disponibilité avec PostgreSQL

Par défaut, neo garde ses conversations dans une base **SQLite** (`neo.db` du dossier de données) : un seul
serveur, un seul écrivain, et la reprise après une panne est un redémarrage. Avec `database.url_env`, la base passe sur
**PostgreSQL** et plusieurs serveurs peuvent la partager : **un seul est actif**, les autres attendent en *standby* et
prennent le relais en quelques secondes si l'actif disparaît.

C'est de l'actif/passif, pas de la répartition de charge : à tout instant, un seul serveur exécute les tours, le
planificateur `cron`, le répartiteur Kanban et les tâches de fond. Les autres ne touchent pas à la base.

## Principe

```
            ┌──────────────┐  pg_try_advisory_lock    ┌──────────────────┐
 trafic ──▶ │ serveur A    │ ───────────────────────▶ │                  │
            │ actif        │  (verrou tenu)           │   PostgreSQL     │
            └──────────────┘                          │  (base neo)   │
            ┌──────────────┐  réessaie toutes les 3 s │                  │
            │ serveur B    │ ───────────────────────▶ │                  │
            │ standby      │  (verrou refusé)         └──────────────────┘
            └──────────────┘
 /api/health : 200 pour les deux (B répond {"role":"standby"}) ; tout le reste : 503 chez B
```

- **L'élection** : chaque serveur demande un verrou consultatif PostgreSQL (`pg_try_advisory_lock`) sur une connexion
  dédiée. Celui qui l'obtient devient actif ; les autres réessaient toutes les 3 secondes. PostgreSQL rend le verrou
  dès que la session qui le tient se termine : processus tué, machine éteinte, connexion coupée.
- **Le standby** écoute déjà sur son adresse (`server.listen`) : `/api/health` répond 200 avec `"role": "standby"`
  (la sonde de vie ne le tue pas) et tout le reste 503 (la sonde de disponibilité le tient hors du trafic). Il n'ouvre
  pas la base.
- **La perte du verrou** : l'actif surveille sa connexion de verrou (fin de connexion signalée sur-le-champ, et une
  requête de contrôle toutes les 5 secondes, abandonnée après 5 secondes). S'il la perd, il s'arrête aussitôt avec le
  code de sortie **76** : il ne peut plus garantir d'être le seul actif. Le superviseur (systemd, Kubernetes) le relance,
  et il revient en standby.
- **Côté PostgreSQL**, la connexion de verrou règle des keepalives TCP (30 s, puis 3 essais espacés de 10 s) : une
  machine qui disparaît sans fermer sa connexion (coupure réseau, panne) libère le verrou en une minute environ. L'ancien
  actif, lui, s'est déjà arrêté : il perd sa requête de contrôle au bout de 10 secondes au plus. Il n'y a donc jamais
  deux actifs.

### Délais mesurés

Deux serveurs sur une même machine, PostgreSQL 16 local :

| Panne de l'actif | Bascule |
|---|---|
| processus tué (`kill -9`) | le standby est actif en **2,6 s** (au prochain essai, toutes les 3 s) |
| connexion de verrou coupée côté base (`pg_terminate_backend`) | l'ancien actif s'arrête en **7 ms** (code 76), l'autre est actif en **0,5 s** |
| coupure réseau ou machine éteinte | l'ancien actif s'arrête en 10 s au plus ; la base rend le verrou après ses keepalives (≈ 1 min) |

Sur Kubernetes, ajoutez la période de la sonde de disponibilité (5 s) avant que le trafic n'arrive au nouveau pod.
Un tour en cours au moment de la panne est perdu (comme lors d'un redémarrage) ; la conversation, elle, est intacte.

## Prérequis

- **PostgreSQL 13 ou plus**, avec les extensions **`citext`** et **`pg_trgm`** (fournies avec PostgreSQL ; disponibles
  sur les offres gérées courantes : RDS, Cloud SQL, Azure Database, etc.). Le serveur les crée au premier démarrage s'il
  en a le droit ; sinon, un administrateur les crée une fois : `CREATE EXTENSION citext; CREATE EXTENSION pg_trgm;`.
- Un **rôle** propriétaire de la base (ou du schéma `public`) : le serveur crée et met à jour ses tables lui-même. Le
  schéma est versionné dans la table `neo_schema` ; un serveur plus ancien que la base refuse de démarrer.
- La disponibilité de **PostgreSQL** est la vôtre : réplication et bascule de la base (Patroni, offre gérée) sont hors
  du périmètre de neo. Un serveur qui perd la base s'arrête (code 76) et attend qu'elle revienne.
- **Le dossier de données reste partagé** : `config.yaml`, `.env`, les profils, les skills, le coffre et les mémoires y
  vivent toujours. Tous les serveurs doivent voir le même (volume ReadWriteMany sur Kubernetes, NFS ou équivalent
  ailleurs). Seules les conversations, le Kanban, le `cron`, l'audit et les comptes passent dans PostgreSQL.

## Configuration

Dans `config.yaml` (section du plancher de config, voir [`config.md`](config.md)) :

```yaml
database:
  # Le NOM de la variable qui contient l'URL, jamais l'URL : elle porte un mot de passe.
  url_env: NEO_DATABASE_URL
```

Et dans le `.env` du dossier de données (mode 0600) ou l'environnement du service :

```sh
NEO_DATABASE_URL=postgres://neo:MOT_DE_PASSE@db.example.internal:5432/neo?sslmode=require
```

- **TLS** : `sslmode=require` chiffre la connexion (autorités publiques reconnues). Une autorité privée s'ajoute avec
  `sslrootcert=/chemin/ca.pem` dans l'URL. `sslmode=disable` n'est à garder que pour une base locale.
- Sans `url_env`, rien ne change : SQLite, un seul serveur.
- `neo doctor` ouvre la base désignée par `url_env` et signale une URL absente ou injoignable.

## Passer une installation existante sur PostgreSQL

`neo db copy-to-postgres` copie la base SQLite du dossier de données dans une base PostgreSQL **vide** :

```sh
sudo systemctl stop neo            # plus aucune écriture pendant la copie
# config.yaml : database.url_env ; .env : NEO_DATABASE_URL (voir plus haut)
neo db copy-to-postgres                 # crée le schéma, copie table par table, affiche les lignes copiées
sudo systemctl start neo           # le serveur démarre sur PostgreSQL
```

La commande refuse une destination qui contient déjà des données (elle les nomme). La copie n'est pas atomique : si elle
s'interrompt, videz la base (`DROP SCHEMA public CASCADE; CREATE SCHEMA public;`) et recommencez. `neo.db` n'est
jamais modifié : c'est votre retour arrière (retirez `database.url_env` pour revenir à SQLite, sans les données écrites
depuis dans PostgreSQL).

## Sur Kubernetes

Le composant `deploy/kubernetes/components/postgres-ha` fait le reste :

1. créez le Secret `neo-postgres` (clé `url`, modèle dans `secret.example.yaml`) ;
2. ajoutez `database: {url_env: NEO_DATABASE_URL}` à `config.seed.yaml` (ou au `config.yaml` du volume) ;
3. dans la variante choisie, `components: [../components/postgres-ha]`, puis `kubectl apply -k`.

Le composant passe à **2 réplicas** (mise à jour progressive, `maxUnavailable: 0`), répartis sur deux nœuds si possible,
avec un `PodDisruptionBudget` (`minAvailable: 1`). Les sondes suivent le rôle : démarrage et vie sur `/api/health`
(200 en standby), disponibilité sur `/api/status` (503 en standby, donc seul l'actif reçoit le trafic). Le volume de
données passe en **ReadWriteMany** : il faut une StorageClass qui le permet (NFS, EFS, Azure Files, Filestore...).

Avec la variante **Tailscale**, chaque pod porte son propre nœud Tailscale : préférez la variante **Ingress**, dont le
Service suit la sonde de disponibilité.

## Sauvegardes

Sur PostgreSQL, la copie planifiée `db_backup` et « Copier la base maintenant » sont désactivées (`POST /api/db-backup`
répond 409) : sauvegardez la base avec ses outils (`pg_dump`, sauvegardes continues de l'offre gérée). Le dossier de
données (profils, skills, coffre) se sauvegarde toujours avec `neo backup` ou un instantané du volume.

## Ce qui diffère de SQLite

- **Recherche plein texte** : un index trigramme (`pg_trgm`) sur le contenu des messages remplace FTS5. Les résultats
  sont les mêmes pour les recherches de mots ; « Reconstruire l'index » réindexe.
- **Contrôle d'intégrité** : `neo doctor` ne lance pas `PRAGMA integrity_check` (propre à SQLite) ; la taille de la
  base affichée est celle de `pg_database_size`.
- **Écritures** : comme sous SQLite, elles sont sérialisées (un verrou consultatif par transaction d'écriture). Le
  débit reste celui d'un serveur ; la haute disponibilité ne multiplie pas la capacité.
- `neo import-home` (base d'une installation Neo Python) lit toujours un fichier SQLite.
