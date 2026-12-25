# Checking the isolation

`scripts/verify-isolation.sh` tests the isolation of the tools **on your machine**, through the same path as the agent. Run it after installing, after every update, and after any change to folders, network or MCP servers.

## Running it

The script is in the version's archive. To get it in `~/neo`:

```bash
curl -fsSL https://github.com/NikkoAKstd/neo/releases/latest/download/get.sh | bash -s -- --download-only
cd ~/neo
sudo scripts/verify-isolation.sh            # the 33 criteria
sudo scripts/verify-isolation.sh 2 14       # only these
```

**neo is stopped during the checks**, then restarted, even after a failure or Ctrl-C. Expect a short interruption.

The script never reads your `.env`, your database or your configuration. It creates its own witness files and removes them.

## Reading the result

The script speaks French; each line starts with one of these words:

| Line | Meaning |
|---|---|
| `OK` | the check took place and it passed |
| `ÉCHEC` | failure: the isolation does not hold on this point, and the script stops. Fix it, then run it again |
| `SAUT` | skipped: the check could **not** take place (no Internet, no declared folder…). This is not a success |

A complete run ends with « Les 33 critère(s) demandés sont vérifiés. »

## The criteria

| No. | What is checked | Page |
|---|---|---|
| 1 to 9 | The tools read neither the database, nor the keys, nor the configuration; reach neither the server nor the tailnet; do not change the programs; respect their limits. Only the server can talk to the daemon | [Isolated tools](isolated-tools.md) |
| 10 to 12 | `web_fetch` refuses internal addresses, including after a redirect, and suspicious requests | [Isolated tools](isolated-tools.md) |
| 13 and 15 | `execute_code`: sensitive calls submitted to the server, 50 calls at most, infinite loop stopped, quiet script not killed | [Isolated tools](isolated-tools.md) |
| 14 | Commands and Python reach neither private networks, nor link-local addresses, nor the tailnet | [DNS for the tools](isolated-tools.md#3-dns-for-the-tools) |
| 16 to 21 | The MCP daemon: separate accounts, network, secrets, memory, number of servers | [MCP servers](mcp-servers.md) |
| 22 to 25 | Host folders: none by default, read-only respected, leaving the folder and sensitive files refused | [Host folders](host-folders.md) |
| 26 to 30 | The commands' network: `deny`, `allowlist`, internal addresses, limit, installation outside the workspace | [Network and packages](network-and-packages.md) |
| 31 to 33 | Background processes: visible only to their own conversation, stopped with it and with the server | [Threat model](../fr/contributing/security/threat-model-processes.md) (in French) |

Criteria 23 to 25 are skipped as long as no folder is declared; criterion 22 is skipped as soon as there is one. A run without any `SAUT` is therefore not possible in one go: this is expected.

## Useful settings

Put them before the command: `sudo VERIFY_NAME=example.org scripts/verify-isolation.sh`.

| Variable | Role |
|---|---|
| `VERIFY_NAME`, `VERIFY_URL` | public name and page used as witnesses (`example.com`, `https://example.com`) |
| `VERIFY_PRIVATE_NAME` | a name that resolves to a private address, to test that refusal (e.g. `10.0.0.1.nip.io`) |
| `NEO_VERIFY_OFFLINE=1` | machine without Internet: the public witnesses become `SAUT` |
| `VERIFY_STOP_SERVER=0` | does not stop neo; some criteria fail if the server is using the daemons |

## What the script does not cover

Approval cards, sub-agents and the queue of scheduled tasks belong to the server: automated tests cover them ([contributing](../../CONTRIBUTING.md)). Also try it by hand in the interface: ask for a file to be written, refuse once (nothing must be written), then accept.
