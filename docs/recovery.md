# Disaster recovery

How to be sure a backup is good, how to come back from a loss, and how to undo a restore. The commands are those of a Linux server; elsewhere, only the folder and the way to stop neo change. What `neo backup` does day to day: [Backing up and restoring](migration.md#backing-up-and-restoring).

## What to expect

These are the objectives neo is built for, not a guarantee: they depend on how often you copy and where.

| | With what | You lose at most | Back in |
|---|---|---|---|
| Update that goes wrong | the copy made before each conversion of the database | what was written since the update | 5 minutes |
| Broken database, mistake | `db_backup`, every 24 h by default | the interval you set (1 h at the shortest) | 15 minutes |
| Lost server | the last archive kept **elsewhere** | the time since that archive | 1 hour, with the archive, `.env` and the vault key at hand |

A copy on the same disk does not survive the loss of that disk. Send the archives elsewhere, and time a restore once: it is the only figure that is worth something for your server.

## What to keep, and where

| To keep | Made by | Without it |
|---|---|---|
| The archive | `neo backup --with-secrets`, every day | everything is lost |
| **The vault key** (the file of `vault.key_file`, or `NEO_VAULT_KEY`) | a copy by you, **away from the archives** | the vault cannot be read: its keys have to be entered again |
| `.env`, `vault.enc`, `mcp-tokens`, `hooks.key` | in the archive with `--with-secrets`, otherwise a copy by you | keys to enter again, MCP servers to sign in to again, webhook secrets to renew |
| With PostgreSQL, the database | `pg_dump` or the provider's copies | the conversations are lost: **they are not in the archive** |
| Agent's workspaces (`/var/lib/neo-tools`), data of the MCP servers | a copy by you | the files the agents worked on |
| Systemd units, reverse proxy, Tailscale | the installer, your own notes | to set up again |

`neo backup` also names, at the end, whatever it left out: links, special files, names that are too long.

## Checking an archive

```bash
neo restore backup.tar.gz --check
```

The archive is really restored, into a temporary folder thrown away afterwards. The data folder is neither read nor written, and neo can keep running. It checks that:

- the archive is whole: every file announced is there, with the same content;
- `config.yaml` loads;
- the database is sound, can be opened by this version, and holds as many conversations and messages as on the day of the backup;
- if it comes from an earlier version, its upgrade works on the copy.

The command ends with an error if anything is wrong, so a scheduled task can watch it. It needs room for the unpacked archive in the temporary folder (`TMPDIR` to choose another one). `neo backup` already reads its own archive back; what `--check` adds is certainty about **the copy you will use**, after its journey.

| Message | Meaning | What to do |
|---|---|---|
| `the archive is cut short` | the copy or the upload stopped before the end | copy it again, compare the sizes |
| `the archive is damaged (…)` | a file is missing or changed | copy it again, or take the previous one |
| `the database of the archive is damaged` | it was already damaged when saved | take the previous archive |
| `more recent than this neo` | saved by a later version | update neo first |
| `written before backups had a manifest` | archive of neo 1.18 or earlier | can be restored; what may be missing cannot be told |
| `… is in use: stop neo first` | the server is still running | `sudo systemctl stop neo` |

## Restoring

In this order: the machine, the secrets, the data, then the services.

1. **Install neo**, the same version as the archive or a later one ([Linux server](installation/vps-linux.md)). An earlier version refuses the database.
2. **Put the vault key back** at the path of `vault.key_file`, with its owner and its mode (0600), or in `NEO_VAULT_KEY`.
3. **Check the archive**: `neo restore backup.tar.gz --check`.
4. **Stop neo and restore.**

   ```bash
   sudo systemctl stop neo
   sudo env NEO_HOME=/var/lib/neo /usr/local/bin/neo-cli restore /path/backup.tar.gz --force
   ```

   With PostgreSQL, restore the database with `pg_restore` as well, from a dump **of the same day**.
5. **Take the secrets back** if the archive does not have them: the command says which, and where they are when a folder was set aside.
6. **Give the folder back to neo, then start.**

   ```bash
   sudo chown -R neo: /var/lib/neo && sudo chmod 0700 /var/lib/neo
   sudo systemctl start neo
   ```

7. **Check**: `neo doctor`, open a recent conversation, send a message, look at the Tasks page (those that were due while neo was off), then [check the isolation](administration/verify-isolation.md).

**A restore that fails changes nothing.** The archive is unpacked and judged beside the live data, which only makes way when everything is right. If the exchange itself fails, it is undone. If the machine stops at that very moment, nothing is lost: what was there is in the folder set aside, what was coming in `.restore-tmp-…`, in the data folder.

## Undoing a restore

What was there is in `/var/lib/neo.avant-restauration-<date>`, or in `avant-restauration-<date>` inside the data folder when this folder is a volume of its own (Docker, Kubernetes). In the first case:

```bash
sudo systemctl stop neo
sudo mv /var/lib/neo /var/lib/neo.rejected
sudo mv /var/lib/neo.avant-restauration-<date> /var/lib/neo
sudo systemctl start neo
```

In the second, move what is in the data folder aside, then the contents of `avant-restauration-<date>` one level up, files whose names start with a dot included.

**The limit**: conversations written after the restore stay in the folder you put aside. neo does not merge two databases. Delete the old folder once you are sure: it holds your secrets.

To go back to an earlier **version** of neo, see [Rolling back](migration.md#rolling-back).

## What is tested

On every change, the tests of neo make backups and restore them elsewhere: whole, cut, altered, incomplete, from a later version, without a manifest, over data in use. They upgrade a database of **each earlier version**, and one whose upgrade was cut short. The end of this page, restore then undo, is one of these tests (`crates/cli/tests/recovery.rs`, `crates/store/tests/upgrades.rs`).

They do not test your archives, your disk or your key: do a real restore on another machine from time to time.
