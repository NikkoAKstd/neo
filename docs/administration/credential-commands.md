# Commands with credentials

Let the agent use a command that needs an account (`gh`, `git push`…) **without the model ever seeing the secret**.

## Why not in the terminal

The model reads everything a shell displays. A token in the shell's environment is a token it can read (`env`, `echo $GH_TOKEN`), then send elsewhere. The agent's shell therefore only receives `PATH`, `HOME` and `LANG`.

Instead, the `cli_run` tool runs **a program you declared, without a shell**, with its secrets in its own environment only. The direct consequence: a `git push` or a `git fetch` on a private repository fails in the agent's terminal (`could not read Username`). It has to go through a declared `git` command.

## With the installer

`install.sh` declares `gh` and `git` in `config.yaml` if no command is declared yet. An existing declaration, even empty (`credentials: {}`), is never changed.

1. Install `gh` where the tools daemon sees it: `/usr/local/bin`, `/usr/bin` or `/bin`.
2. Choose the repository the agent works on: `sudo ./install.sh update --cli-repo OWNER/REPO`.
3. Put a token in the server's `.env`. Prefer a *fine-grained* token, limited to the useful repositories and rights:

   ```bash
   read -rs -p 'GITHUB_TOKEN: ' T; printf 'GITHUB_TOKEN=%s\n' "$T" | sudo -u neo sh -c 'umask 077; cat >> /var/lib/neo/.env'; unset T
   ```

`--no-cli-credentials` leaves these commands out.

What is declared: reading and opening issues and pull requests, `git clone`, `fetch`, `pull --ff-only` and `push` except to `main` and `master`. Merging, closing, deleting and forcing are refused. The full list: [`deploy/cli-credentials.yaml`](../../deploy/cli-credentials.yaml).

## Declaring a command

Without `tools.credentials`, the tool does not exist: it is not offered to the agent.

```yaml
tools:
  enabled: true
  credentials:
    github:                       # the name the model uses
      program: gh                 # a simple name, looked up in the daemon's fixed PATH (never a path)
      env:
        GH_TOKEN: ${GITHUB_TOKEN} # variable seen by the program ← NAME of the secret in .env
      allow:                      # allowed argument prefixes, word for word (required)
        - [pr]
        - [issue, list]
        - [repo, view]
      deny: [merge, --admin]      # words refused anywhere in the arguments
      read: [[pr, view]]          # prefixes that only READ (they must be in allow)
      deny_write: [main]          # words refused everywhere EXCEPT in `read` calls
      timeout_s: 60               # 1 to 300
```

| Rule | Details |
|---|---|
| `program` | a simple name; shells, interpreters and tools that would show their environment (`sh`, `env`, `python`, `node`, `cat`, `sudo`…) are refused |
| `env` | names in `A-Z0-9_`, except `PATH`, `HOME`, `LANG` and `LD_*` |
| `allow` | exact comparison, word for word: a flag placed before the subcommand (`-R x/y pr list`) does not pass |
| `deny`, `deny_write` | a word also matches a segment cut on `: / = +`: `main` refuses `HEAD:main` and `refs/heads/main` |
| Limits | 8 commands, 64 prefixes, 16 variables |

An invalid declaration stops the startup and says why.

**Per agent.** An agent's `config.yaml` (`profiles/<name>/config.yaml`) can have its own `tools.credentials` section. It **replaces** the general one, without merging; `credentials: {}` removes the tool from that agent. The secrets come from the same `.env`. The list is frozen when a conversation is created.

**Each person's own sign-in.** Write `${CODE_GITHUB_TOKEN}` or `${CODE_GITLAB_TOKEN}` in place of a secret of `.env`: the command then runs with the [Code sign-in](../web/code.md) of the person the conversation (or their scheduled task) is for.

```yaml
      env:
        GH_TOKEN: ${CODE_GITHUB_TOKEN}
```

Someone who is not signed in is told to sign in, and nothing runs: the server's token never stands in. Nor is anyone's sign-in used in a conversation several people write in. It needs the Code mode. The approval card says the command runs under your own sign-in. A Git commit made by the command carries the name and address of that account, as in Code mode; if GitHub or GitLab does not say who it is, Git refuses to commit. A `GIT_AUTHOR_*` or `GIT_COMMITTER_*` variable you declare yourself is kept. A command whose `program` is `git` also reads and pushes with that sign-in, on the address of GitHub or GitLab set for Code mode (`code.web_url`, `code.gitlab.web_url`) and nowhere else.

## What happens during a call

1. The server compares the arguments with `allow`, `deny` and `deny_write`. If the call is refused, the model reads why and no card is displayed.
2. A card shows the command, `gh pr list` for example. "Always" only covers that exact call.
3. The server reads the secrets again (`.env`, then its environment, then the encrypted vault). If one is missing, the message gives its name, and nothing runs.
4. The daemon checks the rules a second time, then runs the program confined, without a shell.
5. The secrets' values are replaced with `[REDACTED]` in the output, in the daemon and then in the server.

A `cli_run` call runs alone: it waits for the end of the other calls, so that no process of the agent can read the program's environment. Neither `execute_code` nor sub-agents have access to it.

Each call leaves a line in the server's log, with the command's name and the prefix used, never an argument or a secret:

```text
neo-server: cli_run github pr create: ok
neo-server: WARNING cli_run github refused (denied)
```

## Limits

- **What `allow` permits, the model can do** with the token's rights: `[api]` opens the whole API. Declare what is strictly necessary, and protect `main` on GitHub.
- The masking recognizes the exact values. A value transformed by the program (base64, splitting) is not recognized.
- A program that itself runs commands (`gh` aliases, extensions, `git` hooks, `-c`) escapes the rules on the arguments: do not allow the subcommands that open them.

Threat model, in French: [`cli_run`](../fr/contributing/security/threat-model-cli-run.md).
