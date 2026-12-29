# Working on code

`/code` in a repository, and commit messages. [The CLI](../cli.md).

## Code mode: `/code`

`/code` opens a session on a GitHub or GitLab repository, in three steps: the **repository**, the **branch**, the **environment** (*New environment* creates one on the spot: network, variables, secrets, setup script). Typing filters the list; a missing name can be searched online; Esc returns to the previous step.

![CLI: /code, choosing the repository](../assets/screenshots/cli/code-en.png)

`/code owner/name [branch] [environment]` skips the steps you give; a GitLab project is written `gitlab:group/name`. The clone is made at once, and the prompt recalls where you are: `boutique neo/3f2a1c ❯`.

| In the session | Effect |
|---|---|
| `/code` | the changes, and what is not pushed yet |
| `/code diff [file]` | the diff since the start of the branch |
| `/code push [message]` | pushes; the message is used to commit what is not committed |
| `/code pr [--draft] [title]` | pushes, then opens the pull request (*merge request* on GitLab) |
| `/code watch [auto\|off]` | follows the PR until it is merged: the agent fixes failing checks and answers reviews. `auto`: without asking before pushing or answering |
| `/code comments [rm <n>]` | in a review: the draft, or remove a comment from it |
| `/code send` | in a review: shows the comments, asks, then sends them |
| `/code fetch` | fetches what others have pushed |
| `/code end` | ends the session and destroys the folder; offers to push if work remains |

Anywhere: `/code new` (another session), `/code list` (switch to another one), `/code env` and `/code env rm <name>` (the environments), `/code login [github\|gitlab]` and `/code logout [github\|gitlab]` (connection).

![CLI: a code session](../assets/screenshots/cli/code-session-en.png)

`/code review <address>` reviews someone else's PR (`owner/name#12` works too; `owner/name` lists the open PRs): the agent prepares comments line by line, and nothing is sent before `/code send`.

![CLI: reviewing a PR](../assets/screenshots/cli/code-review-en.png)

Following a PR (`/code watch`) is done by **neo-server**: it has to run on the same data folder, and its approval cards open in the web interface. What it does and its limits: [web.md](../web/code.md).

The folder is disposable, the environment stays; secrets follow the same rules as in the web interface.

## Commit message: `neo commit`

```bash
git add -p
neo commit                        # suggests a message, then: commit, edit, another one, cancel
neo commit "closes ticket 42"     # what the diff does not say (reason, ticket, language)
neo commit -a -y                  # all tracked files, without asking
neo commit --print                # only the message, on stdout; nothing is committed
```

The model reads the staged changes and the repository's latest titles, to follow its style. `git commit` is then run as is, in your terminal: your hooks, your signature and your editor ("edit") apply. Cancelling returns code 1; otherwise it is Git's.

**What goes to the model**: the list of files, the diff (about 11,000 characters, shared between the files when it is larger), the latest titles and your instruction. The content of sensitive files (`.env`, private keys…) is not sent, and secrets recognized elsewhere are masked. With `--server`, that server's model writes; Git stays on your machine.
