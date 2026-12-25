# The commands' network, and installing packages

This page sets what the agent's **commands** (`shell_exec`, `execute_code`) can reach on the Internet, and whether they can install packages.

By default, the public Internet is open (never your private network) and installing packages is refused. As soon as the agent reads content you do not control (web pages, e-mail, unknown repositories), limit the network: this reduces what a booby-trapped instruction can send out.

## 1. Choosing the mode

| Mode | Commands can reach | What for |
|---|---|---|
| `open` (default) | the whole public Internet | most comfortable, data can leak |
| `allowlist` | only the hosts you choose | **recommended**: installing packages, calling a specific API |
| `deny` | nothing | the agent only needs your files |

`web_fetch` and `web_search` keep working in every mode: the daemon runs them itself, with its own filter.

`allowlist` and `deny` need the kernel's *user namespaces*, which isolate each command's network:

```bash
sysctl user.max_user_namespaces     # must be greater than 0
```

On Debian, `kernel.unprivileged_userns_clone` must be 1. If the kernel refuses them, the command is **refused**, never run without isolation. The installer already allows them to the daemon, in every mode, because Code mode and the Git panel run their own git without a network. Using them slightly widens the part of the kernel exposed to commands; if you do not want that, stay in `open` with `--tools-namespaces deny` (without Code mode), or `deploy/neo-tools.service.d/network-offline.conf.example` cuts the network of the whole daemon, `web_fetch` included.

## 2. Setting the daemon

From the archive's folder (`~/neo`):

```bash
# only the package registries (PyPI, npm, crates.io), and GitHub
sudo ./install.sh update --tools-network allowlist --tools-network-allow @registries --tools-network-allow github.com

# no network
sudo ./install.sh update --tools-network deny
```

`@pypi`, `@npm`, `@crates` and `@registries` are ready-made lists. Otherwise, give an exact host name, with a port if it is not 443. `github.com` is not in `@registries`: any code can be fetched from there.

The script writes `/etc/neo/tools-network`. This file must belong to root and be writable by nobody else; otherwise the daemon ignores it and switches to `deny`.

Do not remove `IPAddressAllow=127.0.0.53/32` from the service: the allowed connections go through that address.

## 3. Setting the server

Add to `/var/lib/neo/config.yaml` the lines printed by the script:

```yaml
tools:
  network:
    mode: allowlist
    allow: ["@registries", "github.com"]
  packages: approve     # optional: a card for each installation; default: deny
```

`packages: approve` needs a reachable registry (`open` mode, or `allowlist` with a registry); otherwise the server refuses the configuration at startup.

```bash
sudo systemctl daemon-reload && sudo systemctl restart neo-tools neo
```

## 4. Checking

```bash
sudo scripts/verify-isolation.sh 26 27 28 29 30 2 14
```

A « échec fermé » message (fail closed) means that the service or the kernel refuses the isolation: commands are then blocked. Do step 2 again or change the mode.

Then, in a conversation:

- ask for `pip install requests`: refused without a card with `deny`, an "once / refuse" card with `approve`;
- `apt install` is always refused;
- `python3 -m venv .venv && .venv/bin/pip install requests` installs in the workspace. Without a virtual environment, the installation fails: the system is read-only.

Refusals can be read in `journalctl -u neo-tools` (`proxy refused host:port`).

## 5. Changing, or going back to the default

The effective limit is the stricter of the two declarations. To widen it, change **both**, then restart both services.

```bash
sudo ./install.sh update --clear-tools-network    # back to open mode
```

Also remove `tools.network` from `config.yaml`. If you replaced the service's `ExecStart=` line yourself, keep `--network-file` in it.

Security analysis: [threat model of the network and packages](../fr/contributing/security/threat-model-network-packages.md) (in French).
