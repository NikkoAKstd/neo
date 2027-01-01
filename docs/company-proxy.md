# Behind a company proxy

Where outbound traffic only goes through an HTTP proxy, declare it on both sides.

**The server** (models, Teams and Slack, web push, webhooks, MCP sign-in, update check, page reading and HTTP tools run by the server), in `config.yaml`:

```yaml
deployment:
  proxy:
    url: "http://proxy.corp.example:3128"
    credentials_env: PROXY_CREDENTIALS      # optional: the variable (.env) holding user:password
    no_proxy: ["*.corp.example"]
```

Without this setting, nothing changes: the variables `HTTPS_PROXY` and `NO_PROXY` count where they counted before.

**The tools** (`web_fetch`, the agent's commands and browser), in the daemon's file, owned by root:

```bash
sudo ./install.sh update --tools-network allowlist --tools-network-allow @registries \
  --tools-proxy http://proxy.corp.example:3128 \
  --tools-no-proxy '*.corp.example'
```

For a proxy that asks for a password, add `--tools-proxy-auth-env PROXY_CREDENTIALS` and give the variable to the daemon (`sudo systemctl edit neo-tools`, `Environment=PROXY_CREDENTIALS=user:password`). The agent cannot read it. With the Helm chart: `tools.network.proxy` and `tools.network.noProxy` (no credentials there).

## What changes, and what does not

- The address filter stays: neo refuses IP addresses and internal names, resolves the name and checks its address, **then** asks the proxy for it. The machine must therefore still resolve outside names.
- [Internal services](administration/network-and-packages.md#internal-services-a-private-registry-git-server-or-api), the loopback, private addresses, internal names (`.internal`, `.local`, `.lan`, single labels) and `no_proxy` hosts never go through the proxy.
- The agent's commands follow the proxy in `allowlist` mode only. In `open` mode they connect directly: where direct traffic is blocked, use `allowlist`.
- Basic authentication only (for NTLM or Kerberos, a local relay such as Cntlm). No SOCKS, no PAC file. PostgreSQL never goes through the proxy.
- Not covered: the `git` clone of Code mode and local MCP servers follow their own environment variables; Slack's live connection (socket mode) connects directly.
- A proxy that decrypts traffic: add its certificate authority to the system trust store.
- A refusal is said as such (`the company proxy asks for credentials…`), and the credentials never appear in messages.

With a company vault: [secrets from the company's vault](company-vault.md).
