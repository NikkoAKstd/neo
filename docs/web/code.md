# Code mode: working on a GitHub or GitLab repository

[All the pages about the interface](../web.md).

The **Code** entry opens sessions linked to a GitHub or GitLab repository. A session works in a fresh copy of the repository; the folder is **destroyed** when it ends. What is pushed stays on GitHub or GitLab, the environment stays in neo, and nothing else.

On GitLab, a pull request is a *merge request*: the screen then writes **MR** instead of **PR**. Everything below applies to both.

![Code: the sessions in progress, and the choice of environment, repository and branch](../assets/screenshots/web/code-en.png)

**Three fields** above the input: the environment, the repository, the branch. The last choice is kept. Look for the repository by name; a public repository that is not in the list is written in full: `owner/name` for GitHub, `gitlab:group/subgroup/name` for GitLab. If the branch chosen is the default one or a protected one, neo works on a **new branch** (`neo/…`); otherwise it works directly on the one you chose.

## A session

The server makes the clone before the first message, without going through the agent. The bar above the input says where you are and what has changed (a click shows the files and their diff), and holds *Push* and *Create the PR*. The agent can also push and open the PR itself, with the `code_remote` tool (a card asks for your approval). It never has the token.

![Code: a session and its changes](../assets/screenshots/web/code-session-en.png)

![Code on a phone](../assets/screenshots/web/code-mobile-en.png)

**Ending.** *End the session* (or archiving it) destroys the folder. If work has not been pushed, neo says so and offers to push first. A session without activity for `code.keep_days` days only loses its folder if everything is pushed; it is cloned again at the next message.

## Following the PR

Once the PR is open, *Follow* asks neo to watch it until it is merged, even with the page closed. It goes back to work when a check fails, a conflict appears or someone comments: it reads the log, fixes, pushes and answers in the thread.

![Code: a PR being followed](../assets/screenshots/web/code-watch-en.png)

![Code: a GitLab MR being followed](../assets/screenshots/web/code-gitlab-en.png)

- **Who is listened to**: the people who can write to the repository, and the accounts added in `code.watch.authors` (a review bot, for example). Other people's comments are counted, never read by the agent. On GitLab, "can write" starts at the *Developer* role; internal notes are left aside.
- **Your approval**: by default, a card waits before each push and each answer. *Push and answer without asking me* lifts both cards, for this session only. Answers are published with the token's account.
- **The limit**: after `code.watch.max_rounds` rounds without you (5 by default), it pauses and says so. *Resume*, or a message from you, starts the count again.
- neo never merges the PR, and never reopens anything: that is up to you.

## Reviewing someone else's PR

*Review a PR*, on the Code mode home: paste the address of the PR (or MR), or choose it in a repository. neo reads it and prepares comments, each on its line. **Nothing is published at that point**: open the draft, correct, remove, then send.

![Code: the draft of a review](../assets/screenshots/web/code-review-en.png)

- **What is sent**: exactly what you see, under your account. neo comments; it does not approve or block the PR.
- **During the review**: tell it what matters ("look at security above all"), it completes the draft.
- **If the author pushes**: the folder and the draft follow. A comment whose line has disappeared moves to the general message.
- **As a precaution**: the code comes from someone else. The session cannot push anything, does not have the environment's secrets, and does not run the setup script.

## Handing issues to neo

An administrator chooses a repository and a label (`neo` by default) on the Code mode home. From then on, putting this label on an open issue is enough: neo opens a session, reads the issue, does the work on a new branch (`neo/issue-12-…`), offers a PR that closes the issue, then follows that PR.

![Code: the issues handed to neo, with the session and the PR of each](../assets/screenshots/web/code-issues-en.png)

- **Who can ask**: the label only counts if the person who put it can write to the repository. neo checks this with GitHub or GitLab; a label put by an issue form, or by someone with the *triage* role (*Reporter* or *Planner* on GitLab), is reported and opens nothing.
- **Your approval**: by default, a card waits before each push and before the PR. *Push, open the PR and answer without asking me* lifts these cards for these sessions. Other commands follow your approval policy.
- **Starting again**: remove the label and put it back. The same labelling never opens two sessions.
- **The limit**: `code.issues.max_per_day` sessions per 24 hours (10 by default), all repositories together. The following issues wait, and the screen says so.
- **The delay**: neo looks at the repository every `code.issues.interval_s` seconds. To be told right away, open an address on the same screen and paste it with its secret in the repository's *Settings › Webhooks*:
  - GitHub: type `application/json`, events *Issues*, *Check runs*, *Issue comments*, *Pull request reviews*.
  - GitLab: the secret goes in *Secret token*, events *Issues events*, *Pipeline events*, *Comments*, *Merge request events*.

  The call only wakes neo up: its content is not read. GitHub or GitLab must be able to reach the server: see [webhooks](../webhooks.md).
- The sessions belong to the person who chose the repository, and use their access. GitLab's confidential issues are not taken.

## The environment and its secrets

The environment is kept from one session to the next: the commands' network, the variables, a setup script (run in each clone) and what is installed (packages, `~`).

![Code: an environment, light theme](../assets/screenshots/web/code-environment-light-en.png)

*Add a variable* adds a name / value line; pasting a `.env` file in the name fills in several lines. The **Secret** box puts the value in the encrypted vault (it needs a key: `NEO_VAULT_KEY`, for example the output of `openssl rand -base64 32`, in the service's environment):

- the value never comes back to the screen; to change it, type a new one;
- commands receive it as an environment variable;
- it is masked (`[REDACTED]`) in everything the agent reads, including in base64, in hexadecimal or URL-encoded. The agent knows its name, not its value;
- a commit that contains it is not pushed;
- if `security.redact_tool_output` is off, commands no longer receive it.

**The limit**: a command that receives a secret can use it, and therefore also transform it in a way the masking does not recognize (cut it up, encrypt it), or send it to a host it can reach. Give test keys or keys with a narrow scope, and limit the environment's network to a list of hosts.

## Access

It comes from the person's sign-in, if the OAuth application is set up, otherwise from a secret shared by the server. Both can be used at the same time: their repositories are in the same list. How to set it up: [config.md](../config/code.md).

| | Each person's sign-in | Shared secret |
|---|---|---|
| **GitHub** | with `code.client_id` | `GITHUB_TOKEN` or `GH_TOKEN` |
| **GitLab** | with `code.gitlab.client_id` | `GITLAB_TOKEN` |

**What about projects?** A repository cloned in a neo project works as before: the folder is kept, and the agent goes through its usual tools.
