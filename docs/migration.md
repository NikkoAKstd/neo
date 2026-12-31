# Updating, backing up, migrating

| I want to… | Section |
|---|---|
| move to a new version | [Updating](#updating) |
| keep a copy of my data | [Backing up and restoring](#backing-up-and-restoring) |
| undo an update | [Rolling back](#rolling-back) |
| carry over a Hermes-rust installation, neo's former name | [From Hermes-rust to neo](#from-hermes-rust-to-neo-10) |
| come from hermes-agent (the Python version) | [Coming from hermes-agent](#coming-from-hermes-agent) |

## Updating

The command depends on your installation mode: [Linux server](installation/vps-linux.md#updating), [docker compose](installation/docker-compose.md#updating), [Kubernetes + Tailscale](installation/kubernetes-tailscale.md#updating), [Kubernetes + SSO](installation/kubernetes-sso.md#updating), [Docker Sandboxes](installation/docker-sandboxes.md#updating), [local machine](installation/local.md#updating).

On a Linux server:

1. Read the [release notes](https://github.com/NikkoAKstd/neo/releases).
2. [Back up](#backing-up-and-restoring).
3. Have a backup way into the server (the provider's console), in case Tailscale does not come back.
4. Run `neo update`. The services stop for a few moments.
5. Open the interface, then [check the isolation](administration/verify-isolation.md).

`config.yaml`, `.env`, conversations, skills, memory and plugins are kept. The database is converted on the first start if the new version requires it.

You can also update from the interface (*Settings › System › Updates*), if the server is allowed to install itself: see [`update`](config/operations.md#update--updates).

## Backing up and restoring

### What a backup contains

`neo backup` creates an archive of the data folder: configuration, conversations, profiles, skills, memory. neo can stay on meanwhile.

| Content | In the archive? |
|---|---|
| Keys (`.env`, encrypted vault, MCP tokens) | only with `--with-secrets` |
| The key that decrypts the vault | never: keep it separately |
| The agent's workspaces (`/var/lib/neo-tools`), the MCP servers' data | never: copy them separately |

An archive made with `--with-secrets` is worth all your keys. Store it accordingly.

### Backing up

```bash
neo backup -o /tmp/neo-$(date +%F).tar.gz --with-secrets
```

On a Linux server, the command runs under the `neo` account: write to an open folder such as `/tmp`, then store the archive outside the server (`sudo mv`, `scp`) and delete it from `/tmp`. An existing archive is never overwritten. A new one is read back before it is announced.

There are also two automatic backups: [configuration, profiles and skills to a private Git repository](config/operations.md#backup--backup-to-a-private-git-repository), and [regular copies of the database](enterprise.md#database-copies-and-retention). With PostgreSQL, use `pg_dump`: the conversations are not in the archive. Database copies (`backups/`) are not put in the archive: it already contains the database.

### Restoring

First find out whether the archive is good, without touching anything: `neo restore backup.tar.gz --check`.

On your own machine, stop `neo-server` if it is running, then:

```bash
neo restore backup.tar.gz --force
```

Without `--force`, neo refuses to restore over existing data. With it, neo first sets the old folder aside (`<folder>.avant-restauration-<date>`). A damaged archive is refused and changes nothing.

On a Linux server, this needs root, because the folder is replaced:

```bash
sudo systemctl stop neo
sudo env NEO_HOME=/var/lib/neo /usr/local/bin/neo-cli restore /path/backup.tar.gz --force
sudo chown -R neo: /var/lib/neo && sudo chmod 0700 /var/lib/neo
sudo systemctl start neo
```

If the archive does not contain the secrets, take `.env` from the folder set aside: the command to do it is shown.

Loss of the server, order of the steps, undoing a restore: [Disaster recovery](recovery.md).

## Rolling back

During an update on a Linux server, if the services do not restart, the installer puts back the previous programs and `config.yaml` by itself.

To go back to a specific version later:

```bash
neo update --tag vX.Y.Z
```

**An older version refuses a database already converted by a newer one.** Before converting a SQLite database, neo copies it to `backups/upgrades/` in the data folder and keeps the last three copies. To go back with it, on a Linux server (conversations created since then are lost):

```bash
sudo systemctl stop neo
cd /var/lib/neo && sudo ls -t backups/upgrades
sudo mkdir -p set-aside && sudo mv neo.db neo.db-wal neo.db-shm set-aside/ 2>/dev/null
sudo install -o neo -g neo -m 600 backups/upgrades/NAME.db neo.db
neo update --tag vX.Y.Z
```

If the copy cannot be written (no room left), the new version does not start and the database is untouched: the previous version still works. After making a backup of your own, `NEO_SKIP_UPGRADE_COPY=1` in the environment of the server skips the copy.

**PostgreSQL is not copied**: neo only says in its log that it converts the database. Make a `pg_dump` or a snapshot before updating.

If the `neo` command no longer answers, go through the installation script:

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash -s -- --tag vX.Y.Z --force
```

## From Hermes-rust to neo (1.0)

Hermes-rust has been called neo since version 1.0: the command, the services, the Linux accounts, the folders, the variables, the protocol and the Iris mode, now **Oracle**. Your conversations, keys, memory and files are carried over. Nothing is deleted: what is replaced is set aside first.

### On a VPS

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | sudo bash
```

`hermes update`, the former command, no longer finds the new versions. To see the plan first without changing anything, extract the [release archive](https://github.com/NikkoAKstd/neo/releases/latest) and run `sudo ./install.sh update --dry-run` in it.

The move stops the services, renames the accounts while keeping their numbers (no file changes owner), moves the folders and the tools' disk, rewrites the units and their settings, then starts neo.

| Before | Now |
|---|---|
| `hermes`, `hermes-server`, `hermes-toolrunner` | `neo`, `neo-server`, `neo-toolrunner` (`hermes` stays, as a link) |
| services `hermes-rust`, `hermes-tools`, `hermes-mcp` | `neo`, `neo-tools`, `neo-mcp` |
| accounts `hermes`, `hermes-tools`, `hermes-mcp` | `neo`, `neo-tools`, `neo-mcp` (same numbers) |
| `/var/lib/hermes-rust`, `/var/lib/hermes-tools`… | `/var/lib/neo`, `/var/lib/neo-tools`… (the old path stays, as a link) |
| `/etc/hermes-rust` | `/etc/neo` |
| `hermes.db` | `neo.db` |

The previous installation (units, programs, configuration, database) is kept in `/var/lib/neo-migration/before`. To go back to it:

```bash
sudo ./install.sh revert-migration
```

**Conversations written in neo after the move are not in the earlier database**: go back early, or make a `neo backup` first.

The move stops before changing anything in two cases:

- **a Linux account named `neo` already exists** and is not the service's (someone has that name on the machine);
- **both data folders exist**, the old one and the new one, and each contains something.

Another program is also called `neo` (a rain of code for the terminal). If it is installed, `command -v neo` says which one answers; ours is `/usr/local/bin/neo`.

### On a Mac, or without a service

`~/.hermes-rust` becomes `~/.neo` the first time `neo` or `neo-server` runs, and the old path stays as a link. Stop the old server first: a database still open stops the move, without moving anything. `~/.hermes` belongs to hermes-agent and is never touched.

### On Kubernetes, in Docker Sandboxes

A volume does not change its name by itself: see [Coming from Hermes-rust (Docker Sandboxes)](installation/docker-sandboxes.md#coming-from-hermes-rust).

### What still works under the old name

- The `hermes` command, which starts `neo` and reminds you of it.
- The `HERMES_*` and `HERMES_RUST_*` variables, when the matching `NEO_*` variable is not set. Your `.env` and an `api_key_env: HERMES_LLM_KEY` do not need to change.
- Backups made with `hermes backup`, which `neo restore` can read.

### What changes for your own tools

- **iOS apps**: the protocol is called `neo-gateway-v1`. hermes-conduit and hermex no longer connect; the web interface works on a phone.
- **Skills, plugins and scripts** written for hermes-agent: replace `HERMES_SKILL_DIR` with `NEO_SKILL_DIR` and, in `execute_code`, the `hermes_tools` module with `neo_tools`.
- **Monitoring**: Prometheus metrics start with `neo_`, the OpenTelemetry service is called `neo`, and the `X-Hermes-*` headers have become `X-Neo-*`. Dashboards, alerts and webhooks need to be updated.
- **Iris mode**: the page is `/oracle/`, the command `neo oracle`, the tools `oracle_*`. Settings, notes and work in progress are kept; the conversation itself starts from scratch. If you had changed the `iris` agent, it stays in service; otherwise the `oracle` agent takes its place and you can delete `iris`.
- **GitHub repository**: `NikkoAKstd/neo`. GitHub redirects the old address; for an existing clone: `git remote set-url origin https://github.com/NikkoAKstd/neo.git`.

## Coming from hermes-agent

neo is a Rust rewrite of [hermes-agent](https://github.com/nousresearch/hermes-agent). To carry over its skills and memory:

```bash
neo import-home ~/.hermes --dry-run     # shows what would be carried over
neo import-home ~/.hermes
```

Skills are scanned before being copied and overwrite nothing. Memory is only carried over if neo's is empty. Add `--sessions` to carry over conversations too. Scheduled tasks and secrets are not carried over. Options: [`neo import-home`](cli/commands.md).
