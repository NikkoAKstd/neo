# Deployment modes: `personal` and `enterprise`

neo is deployed in one of two modes (`deployment.mode` in `config.yaml`):

- **`personal`** (default): one operator, possibly a few trusted people. Nothing gets in the way of individual use: everyone sees every session, there is no quota per person and no request limit.
- **`enterprise`** (alias `corp`): an organization. Each login only sees its own conversations, roles come from the identity provider's groups, the audit log is mandatory, `/metrics` is on and the limits per login apply.

The mode only changes **default values** and makes a few safeguards **mandatory**. Everything that is also useful to a single person (interface language, audit log, database copies, conversation retention, metrics) exists in both modes.

| | `personal` | `enterprise` |
|---|---|---|
| Interface in English / French | yes | yes |
| Periodic database copies (`db_backup`) | opt-in | opt-in (recommended) |
| Conversation retention (`retention`) | opt-in | opt-in |
| Audit log (`audit`) | on, can be turned off | **always on**, retention 0 or ≥ 30 days |
| Prometheus metrics (`/metrics`) | opt-in | on by default |
| Each login's sessions | all visible | **each person sees their own** (administrators: all) |
| Roles | `auth.readers` / `auth.operators` | the same, **plus** the identity provider's groups and `enterprise.admins` |
| Request limit per login | no | `enterprise.rate_limit_per_min` |
| Token / dollar limits per login | no | `enterprise.user_daily_*`, `enterprise.user_limits` |
| SCIM 2.0 provisioning | no | `enterprise.scim` |
| Settings › Organization page | yes (administrators) | yes (administrators) |

All these sections are on the **configuration floor**: the agent's `config` tool cannot change them. A restart applies a change.

## Switching to enterprise mode

Requirement: an **SSO authentication proxy** in front of the server (oauth2-proxy with Okta, Entra ID, Keycloak…, the Ingress mode of [Kubernetes + SSO](installation/kubernetes-sso.md)), which sets the identity (`auth.identity_header`) and, if possible, the groups.

```yaml
auth:
  allowed_logins: ["*@example.com"]
  identity_header: x-forwarded-email

deployment:
  mode: enterprise

enterprise:
  groups_header: x-forwarded-groups      # oauth2-proxy: add "groups" to OAUTH2_PROXY_SCOPE
  group_roles:
    admins: ["neo-admins"]
    operators: ["neo-users"]
    readers: ["auditors"]
  admins: ["it@example.com"]             # to get started, or without an identity provider that sends groups
  default_role: operator                 # a login without a recognized group
  rate_limit_per_min: 600
  user_daily_usd: 10.0
  user_limits:
    "lead@example.com": { daily_usd: 50.0 }

audit:
  retention_days: 400
  file: /var/log/neo/audit.jsonl # for a SIEM (optional)

metrics:
  token_env: NEO_METRICS_TOKEN        # the Prometheus scraper's token, in .env

db_backup:
  enabled: true
  keep: 14

retention:
  sessions_days: 365
```

### Roles

The three roles are those of `auth`: **administrator** (everything), **operator** (talks and starts tasks, without configuration, secrets, providers, MCP, plugins or profiles) and **reader** (read-only). In enterprise mode:

1. a login listed in `auth.readers` / `auth.operators` can never rise above that role;
2. a login in `enterprise.admins` is an administrator;
3. otherwise, its groups decide: the **strictest** role among its recognized groups (`readers` wins over `operators`, which wins over `admins`);
4. without a recognized group: `default_role` (`operator` by default; an administrator is declared, not guessed).

Groups are read at sign-in (web interface or CLI), **only on a loopback connection** (the proxy), and kept in the database: a request that only carries a token keeps the role of the latest sign-in.

### Separate conversations

Each session created remembers its **owner** (the login that opened it), in both modes. In enterprise mode with `session_isolation: true` (default):

- the list of sessions, full-text search and the agent's `session_search` tool only show the login's own conversations;
- resuming, reading, changing, exporting or deleting someone else's session is refused (403 in REST, an error over WebSocket), and the refusal is **audited**;
- the copy of a conversation (*Branch*) belongs to the same person as the original;
- a phone is only notified of its owner's conversations. A device subscribed before this rule receives nothing until its owner opens Settings › Appearance once on it;
- administrators see everything, but are not notified of other people's conversations;
- a session without an owner (created before the update, or by a task of the team) stays visible to everyone; see [Tasks](#tasks-whose-name-they-work-in) for the others.

To hand over the work of a colleague who leaves: Settings › Organization, the menu of the person, **Hand over their work to…**, or `POST /api/users/{login}/transfer?to={other login}`. Their conversations, artifacts and artifact folders move; the history of an artifact keeps who wrote each version. What the agents remember about the person does not follow. A handed-over artifact says who it came from, next to its date. A handed-over conversation says at its top who it came from. The person who takes over gets a notification, on the devices where they allowed them, saying whose work it is and how much. To share the work between colleagues, **Hand over their conversations to…** and **Hand over their artifacts to…** (or `&only=conversations`, `&only=artifacts`) move one part at a time.

### Tasks: whose name they work in

A scheduled task and a Kanban task have an **owner**: the person who created it, or who was talking to the agent that did (Oracle included). The owner comes from the sign-in, never from the request or from the agent.

- The task works **in their name**: their role, their daily budget, their memory when its results are private; approval cards go to them, and its conversations are theirs.
- **Who reads the results** is chosen on the task: the owner only (default for scheduled tasks) or the team (default on the board). The conversations of a task shared with the team can be read by everyone and written in by its owner only.
- **Someone else who changes what a task does** (its instruction, model, provider or destination) takes it: it never runs with the accounts of the person whose words were rewritten. Only its owner or an administrator starts or resumes it.
- **Team tasks** have no owner and work with the server's identity. Only an administrator creates one (`"owner": "team"`) or gives a task to the team. Tasks that existed before this rule are team tasks and run as before; the Recurring page suggests giving them an owner.
- **Handing over**: the owner or an administrator offers a task to someone, who has to accept (buttons on the task, or `POST …/owner` and `…/owner/accept` under `/api/cron/jobs/{id}` and `/api/plugins/kanban/tasks/{id}`).
- **When the owner's account is closed**, or becomes read-only, their tasks are paused at once and the administrators are told: audit `task.paused`, and the webhooks that ask for the event `task.paused` (`webhooks.targets`). A task that did not run, budget included, says why.

In `personal` mode nothing changes.

### Memory: the team's, and each person's

In enterprise mode the agents keep two kinds of memory:

- **`MEMORY.md` is the team's**: projects, tools, conventions. Everyone's conversations use it.
- **`USER.md` is one per person**: what an agent learns about someone is only used in that person's own conversations, whichever agent they talk to. The Memory page and the search only show you your own; administrators have theirs too, not a view of the others'.

A conversation without an owner (task of the team) only uses the team's memory. So does the `neo` command run on the server itself, which has no login.

The files are in `<data>/people/<fingerprint of the login>/USER.md`, readable by the server's account only. They are in the archives of `neo backup`, not in the copy sent to a Git repository. The periodic review (`memory.consolidation`) only rereads the team's memory.

**When you switch to enterprise mode**, or update a server already in it, the old `memories/USER.md`, which everyone shared, is no longer given to the agents. Nothing deletes it: check what it holds, move what concerns the team to `MEMORY.md`, then delete it. A conversation opened before keeps the memory it started with; new ones follow the rule above.

An external memory service (`memory.provider: http`) receives the conversation's identifier, not the person's: neo cannot separate what it returns. With `sync_turns`, only connect one that keeps conversations apart.

### Agent tools reserved for administrators

What the REST API refuses to an operator, their agent cannot do either: the `config`, `profile_create`, `profile_update`, `project_share` and `plugin_install` tools only succeed if the **owner of the session** is an administrator (the agent is told of the refusal, and it is counted in `neo_access_denied_total`).

The same goes for models served by an external harness (`engine-*`), which runs under the server's uid: only `engines.sandbox: true` (the `neo-toolrunner --engine` daemon, dedicated uid `neo-engine`) allows them, with `engines.allow_operators: true`, to be opened to **operators** (never to readers); see the [harnesses' threat model](fr/contributing/security/threat-model-engine.md) (in French). A session without an owner (created by the server) is not concerned.

### Limits per login

- `rate_limit_per_min`: REST requests and WebSocket messages per minute and per login; beyond that, **429**.
- `user_daily_tokens` / `user_daily_usd`: consumption per UTC day and per login (the owner of the session), sub-agents included. Once the limit is reached, a new turn is refused with a message. `user_limits` gives a login or a domain (`*@example.com`) its own limit; the exact entry wins.
- `user_monthly_tokens` / `user_monthly_usd`: the same per calendar month (UTC).
- `group_limits`: limits for a group of the identity provider (`{"Developers": {monthly_usd: 100}}`). Someone in several groups gets the highest; it replaces the default, and a limit set for their login still applies, the strictest winning. The message and *Settings › Usage › My usage* name the group. A banner warns from 80 %.
- The month report (*Settings › Usage*) also shows administrators what each person and each group spent; someone in several groups counts in each. It is not split by agent.
- The global limits of `budget` still apply on top.

A login can be **disabled** (Settings › Organization, or `POST /api/users/{login}/disable`): it is refused (403) even if the identity provider still admits it. **It takes effect at once**: its open tabs and terminals are disconnected, and the agents at work in its conversations stop before their next tool call. A change of role, or a transfer of conversations, disconnects the login in the same way: it comes back with what it has now. An administrator cannot disable themselves. Disabling also **closes what would outlive the account**: the links it shared, and the links to its conversations, stop working and their copies are erased; its GitHub and GitLab sign-ins are removed from the vault (revoke the access at GitHub or GitLab too: neo does not ask them). An account enabled again makes its links and signs in anew.

*Settings › Organization › Users*, **Prepare their departure** in the menu of a person shows what they have: conversations, artifacts, scheduled tasks, unfinished Kanban tasks, shared links, API keys, linked Slack and Teams accounts and sign-ins to services (numbers and names only, no content; `GET /api/users/{login}/departure`). **Erase their data** first says what will be deleted and suggests handing over; after disabling or erasing, neo names the GitHub or GitLab sign-ins it removed, to revoke there too.

Who owns each kind of data, and where it is enforced: [Isolation between accounts](contributing/tenant-isolation.md).

### Who can use an agent

Every agent is open to everyone, unless `enterprise.agent_access` gives it a list:

```yaml
enterprise:
  agent_access:
    hr: ["group:HR", "ann@example.com"]   # logins, *@domain, groups of the identity provider
    finance: []                           # administrators only
```

For someone who is not on the list, the agent does not exist: it is not listed, a conversation with it cannot be started from the interface, the API, Slack or Teams, a REST request naming it (`?profile=`, `/api/profiles/<name>`, `profile` in the body) answers "not found", its projects and the files of their folders are not there, memory search leaves it out, and their scheduled and Kanban tasks for it do not run. A room is only for those who may use **all** its agents. Access is checked again at every turn: someone who leaves a group keeps their past conversations to read, and can no longer write in them. Administrators keep access to everything. `neo doctor` warns about a list naming an unknown agent or group, or that nobody who signed in is on. It does the same for the lists of features below (an empty list is not reported: it means administrators only).

**Not protected yet**: another agent with the same folder attached or a shell can read the files of a closed project; the artifact, task and board lists show a closed agent only in what is your own; the shared-workspace list leaves closed agents out. Oracle refuses to hand work to, or show, a work agent closed to the person asking, and its web page leaves the work of that agent out; its notes and its brief are not checked. Do not rely on this list alone for data an outsider must never see.

### Who can use Code mode

`enterprise.code_access: ["group:Devs", "ann@example.com"]` keeps Code mode for a list (not set: everyone; `[]`: administrators only). For the others the Code menu is not there, no code session can be started, and a turn in a code session opened before is refused.

### Who can use the server's token

`enterprise.shared_token_access: ["group:Devs"]` keeps the GitHub or GitLab token of the server (the secret named in `code`) for a list, in Code mode (not set: everyone; `[]`: administrators only). The others [sign in with their own account](web/code.md): without it, no repository is listed, read or followed for them. This does not cover a token given to an agent's tools through `tools.credentials` or an MCP server.

### Who can have API keys

`enterprise.api_key_access: ["group:Devs"]` keeps [API keys](api.md) for a list (not set: everyone; `[]`: administrators only). The others cannot create one, and their existing keys are refused; they work again if the person comes back on the list.

### Who can have a computer controlled

`enterprise.computer_access: ["group:Support"]` keeps [computer control](computer-use.md), on the isolated desktop or on a person's own computer, for a list (not set: everyone; `[]`: administrators only). For the others the agent's tool refuses and does nothing. The rule looks at the owner of the conversation.

### Who can use Slack and Teams

`enterprise.chat_access: ["group:Devs"]` keeps neo in [Slack and Teams](chat.md) for a list (not set: everyone; `[]`: administrators only). The others are told so, and nothing runs, including an approval button they press.

### Who can run Matrix mode and workflows

`enterprise.workflow_access: ["group:Devs"]` keeps Matrix mode and workflows for a list (not set: everyone; `[]`: administrators only). For the others, the agent is refused when it tries to start or resume one, and nothing runs. A run already at work is not stopped.

### Who can use rooms

`enterprise.room_access: ["group:Devs"]` keeps Group Chat rooms for a list (not set: everyone; `[]`: administrators only). For the others the Rooms page says why it is closed, no room is listed or opened, and their scheduled tasks post nothing in a room. Messages posted by webhooks and boards, set up by an administrator, are not concerned.

### Who can use scheduled tasks

`enterprise.cron_access: ["group:Devs"]` keeps [scheduled tasks](config/automation.md) for a list (not set: everyone; `[]`: administrators only). For the others the page says why it is closed, the agent cannot read or set up a task, and the tasks they own are skipped until they are back on the list. Tasks of the team, without an owner, still run.

### Who can use Oracle

The menu leaves out Code, Oracle, Rooms, Tasks and Recurring for someone who may not use them.

`enterprise.kanban_access: ["group:Devs"]` keeps the Kanban board for a list (not set: everyone; `[]`: administrators only). The others get a refusal from its page and from the agent's board tools, and their tasks no longer run: they wait for a person.

`enterprise.oracle_access: ["group:Devs"]` keeps [Oracle](oracle.md) for a list (not set: everyone; `[]`: administrators only). For the others the page says why it is closed, and Oracle's conversation cannot be read nor written to. What Oracle runs on its own (briefs, night pass, work handed out) is not concerned.

### Who can make sharing links

`enterprise.share_access: ["group:Support"]` keeps [sharing links](web/chat.md) for a list (not set: everyone; `[]`: administrators only). For the others no link is made, and the links they made before stop opening; they open again if the person comes back on the list.

Settings › Organization shows administrators which features are kept for a list, and for whom.

To see what a given person may use: Settings › Organization, the person's menu, **See their agents** (`GET /api/users/{login}/access`, administrators only).

## SCIM 2.0 provisioning

The identity provider (Okta, Entra ID, Keycloak, OneLogin…) can create and disable logins and put them in groups through SCIM 2.0, instead of waiting for their first sign-in. A colleague who leaves is cut off **as soon as** the identity provider disables them, even if their SSO session is still running.

```yaml
enterprise:
  scim:
    enabled: true
    token_env: NEO_SCIM_TOKEN         # in .env: a random token of at least 16 characters
    require_provisioned: true            # only provisioned, active logins get in
```

- **Endpoint**: `https://<host>/scim/v2`; authentication `Authorization: Bearer <token>` ("HTTP Header" / "OAuth Bearer Token" in the identity provider). These routes do not go through the SSO: with oauth2-proxy, let them through (`OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/scim/`); the token protects them.
- **Users** (`/Users`): `userName` is the login (the address the SSO proxy sends) and must be admitted by `auth.allowed_logins`. `active: false` disables; `DELETE` disables and removes from groups, **without erasing** conversations (GDPR erasure remains `DELETE /api/users/{login}`). A login that has already signed in is adopted with its sessions. `userName` does not change: a rename is refused (`mutability`); deprovision, then provision again.
- **Groups** (`/Groups`): their names (`displayName`) count like the groups in the proxy's header for `enterprise.group_roles`. A change of group applies to the login's next request.
- **Supported**: create, read, replace (`PUT`), `PATCH` (including Entra ID's form, `"False"` as text and `members[value eq "…"]`), delete, pagination, `eq` filters on `userName`, `externalId`, `id` and `displayName`. No `bulk`, sorting or ETag (stated in `/ServiceProviderConfig`).
- `require_provisioned: true`: a login the identity provider has not provisioned is refused (403), except those in `enterprise.admins` (so that you never lock yourself out).
- Each operation is **audited** under the actor `scim` (`scim.user.create`, `scim.group.patch`…); a wrong token, as a refused `scim.auth`.

When the directory disables or deletes someone who still has work running, scheduled tasks or unfinished Kanban tasks, the administrators are told: audit entry `account.work_left`, activity feed, webhooks, and a notification on the devices of those named in `enterprise.admins`. Nothing is handed over by itself: see *Prepare their departure* above.

## Audit log

The server records who did what: sign-ins (`auth.login`), each REST write (`rest.POST /api/…` with its status), each WebSocket method that changes something (`ws.turn.start`, `ws.approval.respond` with the choice…), each refusal (`denied`), and administration actions (`user.disable`, `user.purge`, `audit.export`, `db_backup.manual`…). **No content** of any conversation goes into it.

- Stored in the database (table `audit_log`), each line **chained** to the previous one by a SHA-256 hash: a line changed or deleted in the middle is detected (`GET /api/audit/verify`, button "Verify the chain").
- `audit.file`: a JSON Lines copy, one line per event, for your log agent to forward.
- `GET /api/audit?actor=&action=&before_id=&limit=` to read, `GET /api/audit/export` to export everything (JSONL).
- `audit.retention_days`: older lines are deleted every hour (the chain can still be checked from the oldest one kept).

In personal mode, the log is on by default (useful to know what an agent did while you were away); `audit.enabled: false` turns it off.

## Prometheus metrics

`GET /metrics` (Prometheus text format), on in enterprise mode, opt-in in personal mode (`metrics.enabled: true`). Reading is reserved for an administrator or, for a scraper, for `Authorization: Bearer <token>` with the token named by `metrics.token_env`. No label carries a login or any content.

| Metric | Type | Description |
|---|---|---|
| `neo_info{version,mode}` | gauge | Version and mode |
| `neo_http_requests_total{status}` | counter | HTTP requests by status class (`2xx`…) |
| `neo_ws_connections` | gauge | Open WebSocket connections |
| `neo_running_turns` | gauge | Turns in progress |
| `neo_turns_total{outcome}` | counter | Finished turns (`ok`, `error`, `interrupted`) |
| `neo_turn_duration_seconds` | histogram | Duration of turns |
| `neo_waiting_turns` | gauge | Messages that wait for an answer slot now |
| `neo_turn_wait_seconds` | histogram | Time a turn waited for its slot (0 when one was free) |
| `neo_turns_refused_total{reason}` | counter | Messages refused: waiting room full (`queue_full`) or memory (`memory`) |
| `neo_tokens_total{direction}` | counter | Input and output tokens |
| `neo_tool_calls_total`, `neo_tool_errors_total` | counter | Tool calls |
| `neo_access_denied_total`, `neo_rate_limited_total` | counter | Refusals by role / separation, 429 |
| `neo_audit_events_total` | counter | Audit entries written |
| `neo_db_backups_total`, `neo_db_backup_failures_total` | counter | Database copies |
| `neo_db_errors_total` | counter | Database operations that failed (disk full, damaged file, lost connection); the log says which |
| `neo_sessions_purged_total` | counter | Sessions deleted by retention |

For traces, see [`telemetry`](config/operations.md#telemetry--traces-and-opentelemetry-export) (OpenTelemetry).

## Database copies and retention

- `db_backup`: a **consistent** copy of the SQLite database (`VACUUM INTO`, without stopping the server) every `interval_h` hours, in `dir` (default `<data>/backups/db`), files `neo-<date>.db` in mode 0600, the latest `keep` ones kept. "Copy the database now" in Settings › Organization, or `POST /api/db-backup`.

  To restore: stop the server, replace `neo.db` with a copy, restart.

  On Kubernetes, put `dir` on a volume that is backed up (snapshot): the copy is local. On PostgreSQL ([high availability](high-availability.md)), these copies are disabled: back up the database with `pg_dump` or the managed offer's backups.
- `retention.sessions_days`: conversations **without activity** for that number of days are deleted (every hour, in batches); sessions in progress never are, and **pinned** ones only after `retention.pinned_days`, which is at least as long (0, the default: a pin keeps for ever).
- `retention.agents: { hr: 180 }` gives the conversations of an agent their own duration, shorter or longer, even when `sessions_days` is 0. A pinned one still waits at least for `pinned_days`.
- `retention.scheduled_days: 30` gives the conversations opened by scheduled tasks their own duration, in place of the others, pinned ones included.
- `retention.hold: ["ann@example.com"]` puts people under a hold, for instance while a dispute lasts: their conversations are not deleted by the durations, neither they nor anyone can delete one (nor an agent that holds some), and `DELETE /api/users/{login}` is refused. An entry `conversation:<id>` holds one conversation only, whoever owns it (the id is in its address, after `?id=`); its owner cannot be erased meanwhile. Write the reason and a review date as a comment in `config.yaml`. With `retention.hold_told: true`, the person reads in *My usage* that they are under a hold. A hold does not freeze the content: rewinding or retrying a message still changes a conversation.
- *Settings › Organization* shows administrators the general durations, those of each agent, the number of holds, and how many conversations the durations deleted in the last 30 days (from the audit log).
- Saving, in *Settings › Configuration*, a duration that deletes more conversations than the one written now, or taking someone off the hold, asks for a confirmation that says how many (`confirm: true` through the API). A change made by hand in `config.yaml` is not asked.
- Before changing a duration, an administrator can see in Settings › Organization how many conversations the rule now in force deletes within 7 days. Each person sees the number of their own in Settings › Usage, under **My usage**.

Do not confuse this with `backup` (private Git repository), which backs up the configuration, profiles and skills, never the conversations.

### How long the copies keep what was deleted

Deleting a conversation, applying a duration or erasing a person does not rewrite the copies already made. What was deleted stays in each of them until it expires:

| Copy | Keeps what was deleted |
|---|---|
| `db_backup` | until `keep` newer copies have been made: about 7 days with the defaults (7 copies, one a day) |
| [Copies away from the server](recovery.md#copies-made-by-neo-away-from-the-server) | up to `keep_months` months (6 by default); with `delete: false`, as long as the storage keeps them |
| Copy made before a database conversion (`backups/upgrades/`) | until three newer conversions have happened |
| `backup` to a Git repository | for ever, in its history, for what it copies (never the conversations) |
| PostgreSQL, disk snapshots, your own archives | as long as your provider or you keep them |

Restoring one of these copies brings back what was deleted since: erase again the people erased in between.

## Personal data (GDPR)

- **Access / portability**: `GET /api/users/{login}/export` (the login itself, or an administrator) returns a JSON document with the login's profile, its sessions and their messages, its consumption, and what the agents remember about the person (`memory`). It also holds its artifacts, scheduled and Kanban tasks, shared links, API keys (names only), linked Slack and Teams accounts, approval rules, questions sent to people and watched repositories. No secret is in it.
- **Erasure**: `DELETE /api/users/{login}` (administrator) deletes its sessions, their messages, its artifacts, scheduled tasks, API keys, approval rules, sign-in tokens, watched repositories, its consumption, its record, its `USER.md`, its shared links, its GitHub and GitLab sign-ins and its phones' subscriptions. The team's `MEMORY.md` is not searched: check there that nothing names the person. What stays for others (a Kanban card, a comment, a message in a room, a version of someone else's artifact) no longer names the person. Audit entries stay (traceability); their lifetime is `audit.retention_days`.
- **Minimization**: the retention of conversations (`retention.sessions_days`) and of the audit log can be set.

Settings › Organization offers the same actions (exporting, erasing).

![Settings: organization](assets/screenshots/web/settings-organization-en.png)

## High availability

By default, the server keeps **a single instance** per data folder (SQLite, one writer; `replicas: 1` on Kubernetes): availability relies on a fast restart and on the database copies. With `database.url_env`, the database moves to **PostgreSQL** and several servers share it, only one active at a time: if the active one goes down, a standby takes over within seconds. Setup, moving an existing database (`neo db copy-to-postgres`) and the Kubernetes component: [`high-availability.md`](high-availability.md).
