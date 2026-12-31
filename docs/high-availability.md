# High availability with PostgreSQL

By default, neo keeps its conversations in a **SQLite** database (`neo.db` in the data folder): one server, one writer, and recovering from a failure means restarting. With `database.url_env`, the database moves to **PostgreSQL** and several servers can share it: **only one is active**, the others wait on *standby* and take over within seconds if the active one disappears.

This is active/passive, not load balancing: at any moment, a single server runs the turns, the `cron` scheduler, the Kanban dispatcher and the background tasks. The others do not touch the database.

## How it works

```
            ┌──────────────┐  pg_try_advisory_lock    ┌──────────────────┐
 traffic ─▶ │ server A     │ ───────────────────────▶ │                  │
            │ active       │  (lock held)             │   PostgreSQL     │
            └──────────────┘                          │   (neo database) │
            ┌──────────────┐  waits in line           │                  │
            │ server B     │ ───────────────────────▶ │                  │
            │ standby      │  (lock taken)            └──────────────────┘
            └──────────────┘
 /api/health: 200 for both (B answers {"role":"standby"}); everything else: 503 on B
```

- **The election**: each server requests a PostgreSQL advisory lock (`pg_try_advisory_lock`) on a dedicated connection. The one that gets it becomes active; the others wait in line for the lock. PostgreSQL releases it as soon as the session holding it ends (process killed, machine off, connection cut) and gives it to the one that has waited longest.
- **The standby** already listens on its address (`server.listen`): `/api/health` answers 200 with `"role": "standby"` (the liveness probe does not kill it) and everything else 503 (the readiness probe keeps it out of the traffic). It does not open the database.
- **Losing the lock**: the active server watches its lock connection (an ended connection is reported at once, and a control query runs every 5 seconds, abandoned after 5 seconds). If it loses it, it stops immediately with exit code **76**: it can no longer guarantee that it is the only active one. The supervisor (systemd, Kubernetes) starts it again, and it comes back on standby.
- **Losing the other connections** (an idle limit, a proxy, an administrator): the active server opens them again at the next request, after checking that it still holds the lock. A request that was running when its connection closed fails.
- **On the PostgreSQL side**, the lock connection sets TCP keepalives (30 s, then 3 tries 10 s apart): a machine that disappears without closing its connection (network cut, failure) releases the lock in about a minute. The former active server has already stopped by then: it loses its control query after 10 seconds at most. So there are never two active servers.

### Measured times

Two servers on the same machine, local PostgreSQL 16:

| Failure of the active server | Failover |
|---|---|
| process killed (`kill -9`) | the standby gets the lock **at once**, then starts: it answers after about **1 s** |
| lock connection cut on the database side (`pg_terminate_backend`) | the former active stops in **7 ms** (code 76), the other is active in **0.5 s** |
| network cut or machine off | the former active stops in 10 s at most; the database releases the lock after its keepalives (≈ 1 min) |

On Kubernetes, add the period of the readiness probe (5 s) before traffic reaches the new pod. A turn in progress at the time of the failure is lost (as with a restart); the conversation itself is intact.

## Requirements

- **PostgreSQL 13 or later**, with the **`citext`** and **`pg_trgm`** extensions (shipped with PostgreSQL; available on the common managed offers: RDS, Cloud SQL, Azure Database, etc.). The server creates them on the first start if it is allowed to; otherwise, an administrator creates them once: `CREATE EXTENSION citext; CREATE EXTENSION pg_trgm;`.
- A **role** that owns the database (or the `public` schema): the server creates and updates its tables itself. The schema is versioned in the `neo_schema` table; a server older than the database refuses to start.
- The availability of **PostgreSQL** is up to you: replication and failover of the database (Patroni, managed offer) are outside neo's scope. A server that loses the database stops (code 76) and waits for it to come back.
- **The data folder stays shared**: `config.yaml`, `.env`, profiles, skills, the vault and memories still live there. All servers must see the same one (a ReadWriteMany volume on Kubernetes, NFS or equivalent elsewhere). Only conversations, the Kanban board, `cron`, the audit log and accounts move to PostgreSQL.

## Where everything is stored

What must survive a failure is in one of two places: PostgreSQL, or the shared data folder. Each is a single point of failure for the servers that use it: their replication and backups are yours.

| Data | Where | Consistency | Confidential | Recovery |
|---|---|---|---|---|
| Conversations, workflows and their traces, Kanban, `cron`, audit log, accounts, artifacts, index of the search by meaning | PostgreSQL | transactions, written by the active server only | yes | your PostgreSQL backups |
| `config.yaml`, profiles, agents, skills, memories | data folder | each file is replaced as a whole; one writer | yes | `neo backup`, or a snapshot |
| `.env`, vault (`vault.enc`), `mcp-tokens/`, `hooks.key` | data folder, readable by neo only | the same | **secret** (the vault is encrypted) | `neo backup --with-secrets` |
| The key of the vault | **outside** the folder, on each server | does not change | **secret** | a copy by you |
| Sent images (`images/`), attachments of the Kanban (`kanban/attachments/`), voices, Studio | data folder | each file is written once, its reference is in the database | yes | `neo backup`, or a snapshot |
| Plugins, marketplaces, `cron` scripts, push notification keys | data folder | one writer | yes | `neo backup`, or a snapshot |
| `cache/`, temporary folders | data folder | none needed | – | made again |
| Workspaces of the tools | the tool daemon's disk | that of the disk | yes | a copy by you |

The database and the folder are not written in one transaction. Restore both **from the same day**: an image added after the older copy would be missing, the rest works.

neo does not use object storage (S3 and the like). These files are small, written by one server at a time and rely on the atomic rename of a file system, which object storage does not offer.

### Supported storage for the folder

| Storage | Supported |
|---|---|
| NFSv4, EFS, Azure Files over NFS, Filestore, CephFS (ReadWriteMany) | yes. It must provide atomic rename, Unix owners and modes (the vault is refused if others can read it), and reads that see the last closed write. For NFS, keep the `hard` option and the default `sync` export: with `async`, the NFS server can lose what it acknowledged |
| A disk attached to one machine at a time (ReadWriteOnce) | only if both servers run on that machine |
| SMB/CIFS, S3 mounted as a folder (s3fs, gcsfuse…) | no: modes or atomic rename are missing |
| Two copies kept in sync (rsync, Syncthing) | no: a failover would lose or mix changes |

The failures below are tested with local folders that disappear and come back, not with each of these products.

### When the shared folder fails

| What happens | What neo does |
|---|---|
| The folder is empty, not mounted, or that of another database, at startup | it refuses to start, says why and writes nothing in it |
| The folder disappears or is replaced while neo runs | after 3 failed looks one second apart, the active server stops (code 76) and frees the lock: a server that still sees the folder takes over |
| The folder no longer answers (network storage blocked) | the same, each look being abandoned after 5 seconds: about 25 seconds in all |
| It fails for every server | none is active until it is back; the supervisor keeps starting them again |
| The disk is full or read-only | the write is refused with an error and the previous file stays whole; the server keeps running |
| The vault has disappeared | no secret is saved, and those already known are still masked in outputs |

A change neo has confirmed in `config.yaml`, a profile, an agent or the vault is on the storage, folder entry included. What is being written at the time of the failure is not confirmed.

### The folder and the database go together

The first server that uses a PostgreSQL database with a data folder gives both the same id (the `.neo-folder` file and the `data_folder` table). An existing installation gets it at its first start after the update: **check that the volume is mounted that day**, because the folder present then is the one that is kept.

A server refuses to start when they do not match. If they do go together, for example after restoring an archive older than this id, bind them once, servers stopped:

```sh
neo db use-this-folder
```

To go back to an earlier version of neo, restore the copy of PostgreSQL made before the update: like every update of the schema, this one makes older versions refuse the database.

## Configuration

In `config.yaml` (a section of the configuration floor, see [`config.md`](config.md)):

```yaml
database:
  # The NAME of the variable that contains the URL, never the URL: it carries a password.
  url_env: NEO_DATABASE_URL
```

And in the data folder's `.env` (mode 0600) or the service's environment:

```sh
NEO_DATABASE_URL=postgres://neo:PASSWORD@db.example.internal:5432/neo?sslmode=require
```

Without a password, with the identity of the pod or machine (`neo_identity=azure` or `google` in the URL): [Pod identity](installation/kubernetes-identity.md).

- **TLS**: `sslmode=require` encrypts the connection (public authorities are recognized). A private authority is added with `sslrootcert=/path/ca.pem` in the URL. Keep `sslmode=disable` for a local database only.
- Without `url_env`, nothing changes: SQLite, a single server.
- `neo doctor` opens the database named by `url_env` and reports a missing or unreachable URL.

## Moving an existing installation to PostgreSQL

`neo db copy-to-postgres` copies the data folder's SQLite database into an **empty** PostgreSQL database:

```sh
sudo systemctl stop neo            # no more writes during the copy
# config.yaml: database.url_env; .env: NEO_DATABASE_URL (see above)
neo db copy-to-postgres            # creates the schema, copies table by table, shows the rows copied
sudo systemctl start neo           # the server starts on PostgreSQL
```

The command refuses a destination that already contains data (it names it). The copy is not atomic: if it is interrupted, empty the database (`DROP SCHEMA public CASCADE; CREATE SCHEMA public;`) and start again. `neo.db` is never changed: it is your way back (remove `database.url_env` to return to SQLite, without the data written since then in PostgreSQL).

## On Kubernetes

With the [Helm chart](installation/kubernetes-options.md#high-availability-postgresql). The data volume must be **ReadWriteMany**: you need a StorageClass that allows it (NFS, EFS, Azure Files, Filestore…).

**New installation**: create the `neo-postgres` Secret (key `url`), set `postgresHa: {enabled: true}` and `storage: {className: <your ReadWriteMany class>}` in `values.yaml`, then `helm install`.

**Existing installation**: a volume cannot change its access mode once created, so the data moves to a new one. Create the `neo-postgres` Secret, then this file:

```yaml
# migrate.yaml
apiVersion: v1
kind: PersistentVolumeClaim
metadata: { name: neo-data-shared, namespace: neo }
spec:
  accessModes: [ReadWriteMany]
  storageClassName: <your ReadWriteMany class>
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

Stop neo, run the copy (the old volume is only read), then remove the pod:

```bash
kubectl -n neo scale deploy/neo --replicas=0
kubectl -n neo wait --for=delete pod -l app.kubernetes.io/name=neo --timeout=2m
kubectl apply -f migrate.yaml
kubectl -n neo wait --for=jsonpath='{.status.phase}'=Succeeded pod/neo-migrate --timeout=10m
kubectl -n neo logs neo-migrate          # "copied N rows in M tables"
kubectl -n neo delete pod neo-migrate
```

Finally, set the new volume in `values.yaml` and run `helm upgrade`:

```yaml
postgresHa:
  enabled: true
storage:
  existingClaim: neo-data-shared
```

The old `neo-data` volume is kept: it is your way back.

The chart runs **2 replicas**, spread over two nodes if possible. The probes follow the role: startup and liveness on `/api/health` (200 on standby), readiness on `/api/status` (503 on standby, so only the active one receives traffic). **A single pod is therefore ready**, which is normal: wait for the deployment with `kubectl -n neo wait --for=condition=Available deploy/neo` rather than `rollout status`, which would wait for both.

### Upgrading

`helm upgrade` replaces the standby pods, and the active one keeps serving in the old version: you choose the moment of the switch. Hand over by deleting the pod that is still ready; a pod in the new version takes over at once:

```bash
kubectl -n neo get pods                  # the ready one (2/2) is the active one
kubectl -n neo delete pod <the ready one>
```

Draining a node (`kubectl drain`) does the same thing: the active pod is evicted, the other one takes over.

With the **Tailscale** variant, each pod carries its own Tailscale node: prefer the **Ingress** variant, whose Service follows the readiness probe.

## Backups

On PostgreSQL, the scheduled copy `db_backup` and "Copy the database now" are disabled (`POST /api/db-backup` answers 409): back up the database with its own tools (`pg_dump`, the managed offer's continuous backups). The data folder (profiles, skills, vault) is still backed up with `neo backup` or a snapshot of the volume.

## What differs from SQLite

- **Full-text search**: a trigram index (`pg_trgm`) on the messages' content replaces FTS5. The results are the same for word searches; "Rebuild the index" reindexes.
- **Integrity check**: `neo doctor` does not run `PRAGMA integrity_check` (specific to SQLite); the database size shown is that of `pg_database_size`.
- **Writes**: as under SQLite, they are serialized (one advisory lock per write transaction). Throughput remains that of one server; high availability does not multiply capacity.
- `neo import-home` (database of a Python hermes-agent installation) always reads a SQLite file.
