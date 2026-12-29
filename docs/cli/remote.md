# Remote server: `neo --server`

[The CLI](../cli.md).

![CLI: neo --server](../assets/screenshots/cli/remote-en.png)

```bash
neo --server https://neo.<tailnet>.ts.net          # talk
neo --server neo.<tailnet>.ts.net -c               # resume the last conversation, started on the phone or on the web
git diff | neo --server neo.<tailnet>.ts.net -q -  # one question, one answer
```

The conversation, the model, the tools and the memory stay **on the server**; here, you only type and read. No configuration, key or database on this machine. The prompt carries the server's name, so that you do not mistake the place: that is where the agent acts.

- **Signing in through Tailscale**: nothing to do, as for the app and the web; your account must be in `auth.allowed_logins`. No password, and nothing is kept on disk. `https` is required (`http` only to this machine).
- **Signing in through the company's SSO** (Okta, Entra ID, Keycloak…): the first command opens your browser on the sign-in page, then continues in the terminal. The next ones ask for nothing for 12 hours, even in a script: an access token, with no way to renew it, is kept in `sign-ins/` of the data folder, readable only by you. `neo logout <address>` erases it. The administrator must have [opened the terminal](../installation/kubernetes-sso.md#opening-the-terminal-neo---server); otherwise the CLI says so.
- **SSO without a browser here** (a machine reached over SSH): the CLI shows the address to open elsewhere. The final page does not load, which is expected: copy its address into the terminal.
- **From here**: `@file`, images and `!command` read **this** machine and send the result to the server. That is how you show it a local file.
- **Approvals, questions, plans**: asked in this terminal; if you answer on the phone first, the card goes away. Without a terminal (`-q` in a script), another connected screen can answer; otherwise the call is refused.
- **Connection lost**: a turn continues without you. The CLI reconnects (about two minutes of tries) and shows what is missing; otherwise it gives the command to resume.
- **Options**: `-q`, `-m`, `-p`, `-r`, `-c`, `--cwd`, `--plan`, `--yolo`, `-Q`, `--show-reasoning`, `--output-format`. Refused: `--max-*`, `--json-schema`, `--input-format`, `--retry`.
- **Commands**: `/new`, `/sessions`, `/resume`, `/fork`, `/title`, `/history`, `/undo`, `/plan`, `/yolo`, `/model`, `/effort <level|auto>`, `/compact`, `/usage`, `/status`, `/skills`, your custom commands on the server and those of the skills. The others (`/diff`, `/code`, `/doctor`…) are on the server's web page or in the CLI of the machine that hosts it.
