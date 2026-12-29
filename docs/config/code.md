# `code`: Code mode

The sessions on a GitHub or GitLab repository: their access, their limits, who may use them. How it is used: [Code mode](../web/code.md). [All the sections](../config.md).

| Key | Type | Default | Role |
|---|---|---|---|
| `enabled` | `bool` | `true` | Offers Code mode (web interface and `/code`). It also needs `tools.enabled`, `git` on the server and a tools daemon that can [isolate its commands](../troubleshooting.md#code-mode-cannot-isolate-its-commands) |
| `token_env` | `string` | `""` | NAME of the secret that holds the shared GitHub token. Empty: `GITHUB_TOKEN`, then `GH_TOKEN` |
| `client_id` | `string` | `""` | Identifier of a GitHub *OAuth App* with the *device flow* enabled: each person then signs in with their own account. It is not a secret |
| `clone_depth` | `u32` | `50` | Commits of history in a clone (`0`: everything) |
| `git_timeout_s` | `u64` | `300` | Maximum duration of a clone or a push (10..1800) |
| `keep_days` | `u32` | `14` | The folder of a session inactive for this number of days is destroyed if everything is pushed (1..365) |
| `branch_prefix` | `string` | `neo/` | Prefix of the branches created for a session |
| `api_url`, `web_url` | `string` | GitHub.com | GitHub's addresses; change both for GitHub Enterprise Server |
| `gitlab.token_env` | `string` | `""` | NAME of the secret that holds the shared GitLab token. Empty: `GITLAB_TOKEN` |
| `gitlab.client_id` | `string` | `""` | Identifier (*Application ID*) of a GitLab OAuth application: each person then signs in with their own account. It is not a secret |
| `gitlab.web_url` | `string` | `https://gitlab.com` | GitLab's address; change it for a self-hosted GitLab. Its API is at `<address>/api/v4` |
| `watch.enabled` | `bool` | `true` | Offers to follow a session's PR |
| `watch.interval_s` | `u64` | `120` | Pause between two rounds on the PRs followed (30..3600) |
| `watch.max_rounds` | `u32` | `5` | Times the agent is started again without the person stepping in before it pauses (1..50) |
| `issues.enabled` | `bool` | `true` | Allows handing a repository's issues to the agent, with a label |
| `issues.interval_s` | `u64` | `120` | Pause between two rounds on those issues (30..3600); a webhook avoids it |
| `issues.max_per_day` | `u32` | `10` | Sessions opened per 24 h for issues, all repositories together (1..500); the next ones wait |
| `watch.authors` | `[string]` | `[]` | Accounts listened to in addition to those that can write to the repository, for example a review bot (`name[bot]` on GitHub, its username on GitLab) |

**Access to GitHub.** The token must be able to read and write the repositories' contents, and open pull requests. To follow a PR it also reads its checks (*Checks*, or failing that *Actions*) and its comments; for the issues handed to neo, the issues and the collaborators' rights (*Issues* and *Metadata*, read).

**Access to GitLab.** Two ways, either or both:

- *A shared token*: in GitLab, create a personal, project or group token with the `api` scope and at least the *Developer* role. Put it in the secret `GITLAB_TOKEN` (Settings › Configuration).
- *Each person's sign-in*: in GitLab, *Applications*, create a **non-confidential** application with the `api` scope (the redirect address is required but not used: enter neo's address). Copy its *Application ID* into `code.gitlab.client_id`. You need GitLab 17.9 or later. GitLab limits this sign-in to two hours: neo renews it by itself.

**Where the tokens are.** A person's sign-in comes before the shared secret; it is kept in the vault (`NEO_VAULT_KEY`). The token stays in the server's process, which makes the clones and pushes itself: neither the agent nor the tools daemon sees it.

**Secrets of an environment.** They are in the same vault, one per variable, and require `security.redact_tool_output: true`. Rules and limits: [web.md](../web/code.md).
