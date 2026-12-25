# Giving the agent a folder of the server

By default, the agent only sees its workspace. This page explains how to open a folder of the machine to it, for example `/srv/projects`, read-only or with write access.

It has to be declared **twice**: once for the tools daemon (root account), once for the server (`config.yaml`). The agent can change neither. A folder declared this way is called a *root*.

## 1. Choosing the folder

- A short **name**: `projects`. The agent then writes `@projects/…`.
- An absolute **path**.
- A **mode**: `ro` (read-only, recommended) or `rw` (write access).

Refused: `/`, `/home` itself, system folders and neo's own (`/etc`, `/proc`, `/run`, `/var/lib/neo-*`…), and one root inside another. Maximum: 16 roots.

> **Avoid folders that contain secrets.** The file tools refuse to open keys, `.env` files, databases and `.git/config`. **Commands** do not have that filter: see step 3 to hide these files.

## 2. Declaring the folder to the daemon

From the archive's folder (`~/neo`):

```bash
sudo ./install.sh update --tools-root projects:ro:/srv/projects
# several folders: repeat the option
sudo ./install.sh update --tools-root projects:ro:/srv/projects --tools-root scratch:rw:/srv/scratch
```

The script writes `/etc/neo/tools-roots` and the systemd setting that makes the folder visible to the daemon. It then prints the lines to add to `config.yaml` (step 4).

`/etc/neo/tools-roots` must belong to root and be writable by nobody else. Otherwise the daemon ignores all of it, with a warning in its log. Example by hand: `deploy/neo-tools.service.d/roots.conf.example`.

## 3. Permissions

The `neo-tools` account must be able to read the folder. Give that right to it alone:

```bash
sudo setfacl -R -m u:neo-tools:rX /srv/projects            # read
sudo setfacl -R -m u:neo-tools:rwX /srv/scratch            # write
sudo setfacl -R -d -m u:neo-tools:rwX /srv/scratch         # and for future files
```

Never open the folder to everyone. Files created by the agent belong to `neo-tools`.

To hide a secret file from commands too, add with `sudo systemctl edit neo-tools`:

```ini
[Service]
InaccessiblePaths=-/srv/projects/app/.env
```

## 4. Declaring the folder to the server

Add to `/var/lib/neo/config.yaml` the lines printed in step 2:

```yaml
tools:
  roots:
    - { name: projects, path: /srv/projects, mode: ro }
```

Then restart both services, which only read these lists at startup:

```bash
sudo systemctl restart neo-tools neo
```

## 5. Checking

```bash
sudo scripts/verify-isolation.sh 22 23 24 25
journalctl -u neo-tools -n 50
```

- 23 to 25 check the read-only mode, attempts to leave the folder, and sensitive files. Criterion 22 ("no root") is skipped, which is expected.
- A line "root `x` is `ro` but its mount is writable" in the log means that read-only is not enforced for commands: do step 2 again.
- In the interface, a project can now use `/host/projects/…` as its folder; its conversations work there. A conversation without this setting keeps the usual workspace.

## 6. Changing or removing

The name and the path must be identical on both sides. A root missing on one side is not offered; if the modes differ, the stricter one applies. After a change, restart both services.

```bash
sudo ./install.sh update --clear-tools-roots    # removes all the daemon's roots
```

Also remove `tools.roots` from `config.yaml`.

If you replaced the service's `ExecStart=` line yourself, keep `--roots-file` in it.

Security analysis: [threat model of host folders](../fr/contributing/security/threat-model-host-folders.md) (in French).
