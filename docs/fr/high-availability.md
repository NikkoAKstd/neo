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
            └──────────────┘                          │   (base neo)     │
            ┌──────────────┐  attend son tour         │                  │
            │ serveur B    │ ───────────────────────▶ │                  │
            │ standby      │  (verrou pris)           └──────────────────┘
            └──────────────┘
 /api/health : 200 pour les deux (B répond {"role":"standby"}) ; tout le reste : 503 chez B
```

- **L'élection** : chaque serveur demande un verrou consultatif PostgreSQL (`pg_try_advisory_lock`) sur une connexion
  dédiée. Celui qui l'obtient devient actif ; les autres font la queue. PostgreSQL rend le verrou dès que la
  session qui le tient se termine (processus tué, machine éteinte, connexion coupée) et le donne à celui qui attend depuis
  le plus longtemps.
- **Le standby** écoute déjà sur son adresse (`server.listen`) : `/api/health` répond 200 avec `"role": "standby"`
  (la sonde de vie ne le tue pas) et tout le reste 503 (la sonde de disponibilité le tient hors du trafic). Il n'ouvre
  pas la base.
- **La perte du verrou** : l'actif surveille sa connexion de verrou (fin de connexion signalée sur-le-champ, et une
  requête de contrôle toutes les 5 secondes, abandonnée après 5 secondes). S'il la perd, il s'arrête aussitôt avec le
  code de sortie **76** : il ne peut plus garantir d'être le seul actif. Le superviseur (systemd, Kubernetes) le relance,
  et il revient en standby.
- **La perte des autres connexions** (limite d'inactivité, proxy, administrateur) : l'actif les rouvre à la requête
  suivante, après avoir vérifié qu'il tient toujours le verrou. Une requête en cours quand sa connexion se ferme échoue.
- **Côté PostgreSQL**, la connexion de verrou règle des keepalives TCP (30 s, puis 3 essais espacés de 10 s) : une
  machine qui disparaît sans fermer sa connexion (coupure réseau, panne) libère le verrou en une minute environ. L'ancien
  actif, lui, s'est déjà arrêté : il perd sa requête de contrôle au bout de 10 secondes au plus. Il n'y a donc jamais
  deux actifs.

### Délais mesurés

Deux serveurs sur une même machine, PostgreSQL 16 local :

| Panne de l'actif | Bascule |
|---|---|
| processus tué (`kill -9`) | le standby obtient le verrou **aussitôt**, puis démarre : il répond au bout de **1 s** environ |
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

## Où tout est rangé

Ce qui doit survivre à une panne est à l'un de ces deux endroits : PostgreSQL, ou le dossier de données partagé. Chacun est un point de défaillance unique pour les serveurs qui l'utilisent : leur réplication et leurs sauvegardes sont les vôtres.

| Données | Où | Cohérence | Confidentiel | Récupération |
|---|---|---|---|---|
| Conversations, workflows et leurs traces, Kanban, `cron`, audit, comptes, artefacts, index de la recherche par le sens | PostgreSQL | transactions, écrites par le seul serveur actif | oui | vos sauvegardes PostgreSQL |
| `config.yaml`, profils, agents, skills, mémoires | dossier de données | chaque fichier est remplacé en entier ; un seul écrivain | oui | `neo backup`, ou un instantané |
| `.env`, coffre (`vault.enc`), `mcp-tokens/`, `hooks.key` | dossier de données, lisibles par neo seul | la même | **secret** (le coffre est chiffré) | `neo backup --with-secrets` |
| La clé du coffre | **hors** du dossier, sur chaque serveur | ne change pas | **secret** | une copie par vous |
| Images envoyées (`images/`), pièces jointes du Kanban (`kanban/attachments/`), voix, Studio | dossier de données | chaque fichier est écrit une fois, sa référence est dans la base | oui | `neo backup`, ou un instantané |
| Plugins, places de marché, scripts `cron`, clés des notifications push | dossier de données | un seul écrivain | oui | `neo backup`, ou un instantané |
| `cache/`, dossiers temporaires | dossier de données | aucune nécessaire | – | refaits |
| Espaces de travail des outils | le disque du démon d'outils | celle du disque | oui | une copie par vous |

La base et le dossier ne sont pas écrits dans une même transaction. Restaurez les deux **du même jour** : une image ajoutée après la copie la plus ancienne manquerait, le reste fonctionne.

neo n'utilise pas de stockage objet (S3 et équivalents). Ces fichiers sont petits, écrits par un serveur à la fois, et s'appuient sur le renommage atomique d'un système de fichiers, que le stockage objet n'offre pas.

### Stockages pris en charge pour le dossier

| Stockage | Pris en charge |
|---|---|
| NFSv4, EFS, Azure Files en NFS, Filestore, CephFS (ReadWriteMany) | oui. Il doit fournir le renommage atomique, les propriétaires et modes Unix (le coffre est refusé si d'autres peuvent le lire), et des lectures qui voient la dernière écriture refermée. En NFS, gardez l'option `hard` et l'export `sync` par défaut : avec `async`, le serveur NFS peut perdre ce qu'il a confirmé |
| Un disque attaché à une machine à la fois (ReadWriteOnce) | seulement si les deux serveurs tournent sur cette machine |
| SMB/CIFS, S3 monté comme un dossier (s3fs, gcsfuse…) | non : les modes ou le renommage atomique manquent |
| Deux copies synchronisées (rsync, Syncthing) | non : une bascule perdrait ou mélangerait des changements |

Les pannes ci-dessous sont testées avec des dossiers locaux qui disparaissent et reviennent, pas avec chacun de ces produits.

### Quand le dossier partagé tombe en panne

| Ce qui arrive | Ce que fait neo |
|---|---|
| Le dossier est vide, non monté, ou celui d'une autre base, au démarrage | il refuse de démarrer, dit pourquoi et n'y écrit rien |
| Le dossier disparaît ou est remplacé pendant que neo tourne | après 3 contrôles ratés à une seconde d'intervalle, le serveur actif s'arrête (code 76) et rend le verrou : un serveur qui voit encore le dossier prend la main |
| Le dossier ne répond plus (stockage réseau bloqué) | la même chose, chaque contrôle étant abandonné après 5 secondes : environ 25 secondes en tout |
| Il est en panne pour tous les serveurs | aucun n'est actif jusqu'à son retour ; le superviseur continue de les relancer |
| Le disque est plein ou en lecture seule | l'écriture est refusée avec une erreur et l'ancien fichier reste entier ; le serveur continue |
| Le coffre a disparu | aucun secret n'est enregistré, et ceux déjà connus restent masqués dans les sorties |

Un changement que neo a confirmé dans `config.yaml`, un profil, un agent ou le coffre est sur le stockage, entrée du dossier comprise. Ce qui est en cours d'écriture au moment de la panne n'est pas confirmé.

### Le dossier et la base vont ensemble

Le premier serveur qui utilise une base PostgreSQL avec un dossier de données donne aux deux le même identifiant (le fichier `.neo-folder` et la table `data_folder`). Une installation existante le reçoit à son premier démarrage après la mise à jour : **vérifiez que le volume est monté ce jour-là**, car c'est le dossier présent à ce moment qui est retenu.

Un serveur refuse de démarrer quand ils ne correspondent pas. S'ils vont bien ensemble, par exemple après la restauration d'une archive plus ancienne que cet identifiant, liez-les une fois, serveurs arrêtés :

```sh
neo db use-this-folder
```

Pour revenir à une version antérieure de neo, restaurez la copie de PostgreSQL faite avant la mise à jour : comme toute évolution du schéma, celle-ci fait refuser la base aux versions plus anciennes.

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

Sans mot de passe, avec l'identité du pod ou de la machine (`neo_identity=azure` ou `google` dans l'URL) : [Identité du pod](installation/kubernetes-identity.md).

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

Avec le [chart Helm](installation/kubernetes-options.md#haute-disponibilité-postgresql). Le volume de données doit être
**ReadWriteMany** : il faut une StorageClass qui le permet (NFS, EFS, Azure Files, Filestore...).

**Nouvelle installation** : créez le Secret `neo-postgres` (clé `url`), mettez `postgresHa: {enabled: true}` et
`storage: {className: <votre classe ReadWriteMany>}` dans `values.yaml`, puis `helm install`.

**Installation existante** : un volume ne change pas de mode d'accès une fois créé, les données passent donc sur un
nouveau. Créez le Secret `neo-postgres`, puis ce fichier :

```yaml
# migrate.yaml
apiVersion: v1
kind: PersistentVolumeClaim
metadata: { name: neo-data-shared, namespace: neo }
spec:
  accessModes: [ReadWriteMany]
  storageClassName: <votre classe ReadWriteMany>
  resources: { requests: { storage: 5Gi } }
---
apiVersion: v1
kind: Pod
metadata: { name: neo-migrate, namespace: neo }
spec:
  restartPolicy: Never
  securityContext:
    runAsNonRoot: true
    runAsUser: 10001
    runAsGroup: 10001
    fsGroup: 10001
    seccompProfile: { type: RuntimeDefault }
  containers:
    - name: neo
      image: ghcr.io/nikkoakstd/neo:X.Y.Z
      command: [sh, -ec, "cp -a /old/. /data/ && neo config set database.url_env NEO_DATABASE_URL && neo db copy-to-postgres"]
      env:
        - name: NEO_DATABASE_URL
          valueFrom: { secretKeyRef: { name: neo-postgres, key: url } }
      securityContext: { allowPrivilegeEscalation: false, capabilities: { drop: [ALL] } }
      volumeMounts:
        - { name: old, mountPath: /old, readOnly: true }
        - { name: new, mountPath: /data }
  volumes:
    - name: old
      persistentVolumeClaim: { claimName: neo-data }
    - name: new
      persistentVolumeClaim: { claimName: neo-data-shared }
```

Arrêtez neo, lancez la copie (l'ancien volume n'est que lu), puis retirez le pod :

```bash
kubectl -n neo scale deploy/neo --replicas=0
kubectl -n neo wait --for=delete pod -l app.kubernetes.io/name=neo --timeout=2m
kubectl apply -f migrate.yaml
kubectl -n neo wait --for=jsonpath='{.status.phase}'=Succeeded pod/neo-migrate --timeout=10m
kubectl -n neo logs neo-migrate          # "copied N rows in M tables"
kubectl -n neo delete pod neo-migrate
```

Enfin, indiquez le nouveau volume dans `values.yaml` et lancez `helm upgrade` :

```yaml
postgresHa:
  enabled: true
storage:
  existingClaim: neo-data-shared
```

L'ancien volume `neo-data` est gardé : c'est votre retour arrière.

Le chart fait tourner **2 réplicas**, répartis sur deux nœuds si possible. Les sondes suivent le rôle : démarrage et vie
sur `/api/health` (200 en standby), disponibilité sur `/api/status` (503 en standby, donc seul l'actif reçoit le trafic).
**Un seul pod est donc prêt**, et c'est normal : attendez le déploiement avec
`kubectl -n neo wait --for=condition=Available deploy/neo` plutôt qu'avec `rollout status`, qui attendrait les deux.

### Mettre à jour

`helm upgrade` remplace les pods en standby, et l'actif continue de servir dans l'ancienne version : vous choisissez le
moment du passage. Passez la main en supprimant le pod encore prêt ; un pod de la nouvelle version prend aussitôt le
relais :

```bash
kubectl -n neo get pods                  # le pod prêt (2/2) est l'actif
kubectl -n neo delete pod <le pod prêt>
```

Vider un nœud (`kubectl drain`) fait la même chose : le pod actif est évincé, l'autre prend le relais.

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
