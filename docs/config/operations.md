# Operating the server

Deployment mode, database, backups, updates and traces: the `config.yaml` sections for the person who runs the server. [All the sections](../config.md).

## `data_levels` — Which data may go to which model

| Key | Type | Default | Description |
|---|---|---|---|
| `data_levels.providers` | map | `{}` | The most sensitive data each provider may receive: `public`, `internal` or `confidential`. Names as under `providers:` (the `llm:` model is `default`). Not listed: `public` |
| `data_levels.agents` | map | `{}` | What an agent works on (its folders, its files), by agent name. Not listed: `public` |
| `data_levels.connectors` | map | `{}` | What an MCP server gives access to. Not listed: `public` |
| `data_levels.folders` | map | `{}` | What a host folder holds, by its name in `tools.roots`. An agent takes the level of every folder it can reach: all of them, unless its `config.yaml` lists its own. Not listed: `public` |

A conversation takes the highest level of what its agent **can** reach (what is declared for it, and every connector it can use). It is only offered the models whose provider reaches that level, fallbacks and automatic routing included; `models.allowed` still applies, the stricter wins. When none may be used, the turn is refused: nothing goes to another provider. With nothing declared, nothing changes. The agent cannot change these keys. The web chat shows **Internal data** or **Confidential data** under the composer of a conversation whose level is above public.

Speech, images and videos made by the agent's tools, cloned voices and the review of skills follow the same rule. So do dictation and reading aloud in the web interface, for the agent of the open conversation (a client that names no agent is held to the `default` one). An answer left without any model, and a refused recording or reading, are in the audit log (`data_levels.refused`).

**Not covered yet**: search by meaning; levels of projects and shared folders on their own; the level kept by work handed to another agent; what a confidential conversation leaves in memory or in the search of past conversations; the audit entry of a refused cloned voice, image or video.

## `deployment`, `database`, `audit`, `metrics`, `db_backup`, `retention`, `enterprise` — Deployment modes

`deployment.mode` is `personal` (default) or `enterprise` (alias `corp`). The mode only changes default values and makes a few safeguards mandatory; the details, roles by group, separate sessions and the GDPR are in [enterprise.md](../enterprise.md). All these sections are on the **configuration floor**.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `deployment.private_hosts` | `[String]` | `[]` | Hosts (`name` or `*.domain`) that must resolve to a private address ([network](../network.md)) |
| `deployment.mode` | `personal` \| `enterprise` | `personal` | Deployment mode |
| `database.url_env` | `String?` | `null` | Name of the variable (`.env`) that holds the URL `postgres://…`: the database moves to PostgreSQL, with high availability ([high-availability.md](../high-availability.md)); `null`: SQLite |
| `metrics.enabled` | `bool?` | `null` | `GET /metrics` (Prometheus); `null`: on in `enterprise` only |
| `metrics.token_env` | `String?` | `null` | Name of the variable (`.env`) of an `Authorization: Bearer` token for the scraper |
| `audit.enabled` | `bool` | `true` | Chained audit log; `false` only has an effect in `personal` |
| `audit.retention_days` | `u32` | `365` | 0: forever; in `enterprise`, 0 or ≥ 30 (max 36500) |
| `audit.file` | `Path?` | `null` | JSON Lines copy (absolute path), for a SIEM |
| `db_backup.enabled` | `bool` | `false` | Consistent copy of the SQLite database every `interval_h` hours (no effect under PostgreSQL: `pg_dump`) |
| `db_backup.interval_h` | `u32` | `24` | 1..=720 |
| `db_backup.keep` | `u32` | `7` | Copies kept (1..=365) |
| `db_backup.dir` | `Path?` | `null` | Absolute path; default `<data>/backups/db` |
| `retention.sessions_days` | `u32` | `0` | Deletes conversations inactive for N days (0: never; otherwise 7..=36500); pinned ones follow `retention.pinned_days` |
| `retention.pinned_days` | `u32` | `0` | Deletes pinned conversations inactive for N days (0: a pin keeps for ever; otherwise from `sessions_days`, which must be set, to 36500) |
| `retention.scheduled_days` | `u32` | `0` | Idle days for the conversations opened by scheduled tasks, in place of the other durations, pinned ones included (0: as the others; otherwise 7..=36500) |
| `retention.agents` | `Map` | `{}` | Idle days for the conversations of an agent, in place of `sessions_days` ([details](../enterprise.md#database-copies-and-retention)) |
| `retention.hold` | `List` | `[]` | Logins under a hold: none of their conversations is deleted, and their erasure is refused; `conversation:<id>` holds one conversation ([details](../enterprise.md#database-copies-and-retention)) |
| `retention.hold_told` | `bool` | `false` | Whether a person under a hold reads it in *My usage* |
| `retention.images_warn_mb` | `u32?` | `null` (5120) | Size of the images sent to the server, in MB, above which the administrators are told. No count limit: an image a kept conversation shows is never removed; one that nothing has shown for 30 days is |
| `enterprise.groups_header` | `String?` | `null` | Groups header set by the SSO proxy (`x-forwarded-groups`) |
| `enterprise.group_roles` | `{admins, operators, readers}` | `[]` | The identity provider's groups by role; the strictest wins |
| `enterprise.admins` | `[String]` | `[]` | Administrator logins (`*@domain` accepted) |
| `enterprise.default_role` | `String` | `operator` | Role of a login without a recognized group |
| `enterprise.session_isolation` | `bool` | `true` | Each login only sees its own sessions (administrators: all) |
| `enterprise.rate_limit_per_min` | `u32` | `0` | Requests per minute and per login (0: no limit) |
| `enterprise.user_daily_tokens` | `u64` | `0` | Tokens per UTC day and per login (0: no limit) |
| `enterprise.user_daily_usd` | `f64` | `0` | Dollars per UTC day and per login (0: no limit) |
| `enterprise.user_monthly_tokens` | `u64` | `0` | Tokens per calendar month (UTC) and per login (0: no limit) |
| `enterprise.user_monthly_usd` | `f64` | `0` | Dollars per calendar month and per login (0: no limit) |
| `enterprise.group_limits` | `Map` | `{}` | Limits per group of the identity provider: `{"Developers": {monthly_usd: 100}}` |
| `enterprise.company_message` | `String?` | `null` | A word from the company, in plain text with web addresses, shown to everyone in *Help*, with `auth.contact` |
| `enterprise.group_turns` | `Map` | `{}` | Answers a person may have running at once, per group of the identity provider (0: no limit). In several groups, the highest; in none, `tools.max_turns_per_person` |
| `enterprise.group_agents` | `Map` | `{}` | The agent a new conversation starts with, per group, when the person picks none: `{"Support": "helpdesk"}`. In several groups, the first by group name whose agent they may use. |
| `enterprise.code_access` | `List` | not set | Who may use Code mode: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-use-code-mode)) |
| `enterprise.shared_token_access` | `List` | not set | Who may use the server's GitHub or GitLab token in Code mode ([details](../enterprise.md#who-can-use-the-servers-token)) |
| `enterprise.workflow_access` | `List` | not set | Who may run Matrix mode and workflows: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-run-matrix-mode-and-workflows)) |
| `enterprise.room_access` | `List` | not set | Who may use Group Chat rooms: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-use-rooms)) |
| `enterprise.computer_access` | `List` | not set | Who may have the agent control a computer: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-have-a-computer-controlled)) |
| `enterprise.chat_access` | `List` | not set | Who may use neo from Slack and Teams: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-use-slack-and-teams)) |
| `enterprise.api_key_access` | `List` | not set | Who may create and use API keys: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-have-api-keys)) |
| `enterprise.share_access` | `List` | not set | Who may make sharing links: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-make-sharing-links)) |
| `enterprise.agent_access` | `Map` | `{}` | Who may use an agent, by name: logins, `*@domain`, `group:<name>` ([details](../enterprise.md#who-can-use-an-agent)) |
| `enterprise.user_limits` | `Map` | `{}` | Limits specific to a login: `{"lead@example.com": {daily_usd: 50}}` |
| `enterprise.scim.enabled` | `bool` | `false` | SCIM 2.0 provisioning on `/scim/v2` ([enterprise.md](../enterprise.md)) |
| `enterprise.scim.token_env` | `String?` | `null` | Name of the variable (`.env`) of the identity provider's Bearer token (≥ 16 characters) |
| `enterprise.scim.require_provisioned` | `bool` | `false` | Only provisioned, active logins get in (`enterprise.admins` always) |

## `backup.full` — Full copies away from the server

The archive of `neo backup`, made on a schedule, encrypted and sent to S3, Azure Blob Storage, Google Cloud Storage or a mounted folder. How it works and how to restore: [Disaster recovery](../recovery.md#copies-made-by-neo-away-from-the-server).

| Key | Type | Default | Description |
|-----|------|---------|-------------|
| `enabled` | `bool` | `false` | Scheduled copies (`neo backup --send` only needs `to`) |
| `to` | `String?` | `null` | `s3://`, `azure://account/container`, `gs://`, or the absolute path of a folder |
| `endpoint` | `String?` | `null` | Address of an S3-compatible storage (`https://`) |
| `region` | `String` | `us-east-1` | S3 region |
| `key_env` | `String?` | `null` | Variable holding the encryption key (32 characters at least) |
| `key_kept_apart` | `bool` | `false` | Required with `key_env`: you keep the keys away from the copies |
| `interval_h` | `u32` | `24` | 1..=720 |
| `keep_days`, `keep_weeks`, `keep_months` | `u32` | `7`, `4`, `6` | Copies kept |
| `delete` | `bool` | `true` | `false`: neo never deletes |
| `verify_every` | `u32` | `7` | One copy in this many is taken back and checked (0: never) |

## `backup` — Backup to a private Git repository

A copy of **the configuration, the profiles and the skills** in a private Git repository (GitHub, GitLab, Gitea…), on demand (Settings › System › Backup) or every `interval_h` hours. Neither `.env`, nor the vault, nor the MCP tokens, nor the conversation database (for that one: `neo backup`).

A file whose text looks like a secret (API key, token, private key) is **not** sent: its path is reported, never its content. The token (`token_env`, the name of a variable in `.env`, with write access to the repository) goes through a Git HTTP header, never in the URL or in the repository; no `--force`.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Periodic backup (the manual one only requires `repo`) |
| `repo` | `String?` | `null` | Repository in `https://`, without credentials |
| `branch` | `String` | `main` | Branch |
| `token_env` | `String?` | `null` | Name of the variable (`.env`) of the access token |
| `interval_h` | `u32` | `24` | Period, in hours (1..=720) |

**Restoring** replaces `config.yaml`, `profiles/`, `skills/` and `commands/` with the content of the repository (read and scanned again; refused if it contains something that looks like a secret). The old version is kept in `<data>/avant-restauration-<date>/`; a restart applies the restored configuration. To move to a new server: install neo, declare the same `backup` (with the token), then "Restore". The section is on the **configuration floor** and reserved for administrators.

## `update` — Updates

A periodic check of the latest GitHub release: a new version is noted in the **activity feed** (event `update.available`, once per version, usable by `automations` and `webhooks`).

With `auto_install`, the version is installed when the server is **idle** (no turn, no client connected for `idle_min` minutes): it is the script of `neo update` (the one embedded in this binary; the release's checksums are verified), followed by a clean restart.

On Linux, the service's user must be able to install (root, or `sudo` without a password), or the [update service](../installation/vps-linux.md#from-the-web-interface) must be on: the shipped service has neither right by itself.

Where the server cannot install (that case, a Docker image, a Docker sandbox), nothing is attempted: with `auto_install` each new version is noted as `update.failed` with what to do instead, and Settings shows it in place of the install button. `neo update` also refuses in a Docker image or sandbox.

Without `check`, no request goes out. Settings › System › Updates: check now, install.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `check` | `bool` | `false` | Queries `api.github.com` periodically |
| `auto_install` | `bool` | `false` | Installs by itself when the server is idle (requires `check`) |
| `repo` | `String` | `NikkoAKstd/neo` | `owner/repository` of the releases |
| `check_interval_h` | `u32` | `168` | Hours between two checks (1..=720) |
| `idle_min` | `u32` | `10` | Minutes of inactivity before installing (5..=1440) |
| `window` | `String?` | `null` | Maintenance window (UTC): `03:00` or `sun 03:00`, [restarts](../administration/restarts.md) |

## `telemetry` — Traces and OpenTelemetry export

Each turn is traced: model calls, tools, approvals, retries, sub-agents. The traces stay in the local database; without `otlp_endpoint`, nothing goes out. What is recorded, how to read it and the limits: [tracing.md](../tracing.md). Configuration floor: the agent cannot change these settings.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `traces` | `bool` | `true` | Keep the traces in the local database |
| `sample_percent` | `u32` | `100` | Share of the turns traced (0..=100); `0` turns tracing off |
| `retention_days` | `u32` | `7` | Local spans, and the segments that link them, older than this are removed (1..=365) |
| `max_spans_per_trace` | `u32` | `1000` | Spans of one turn at most (10..=10000) |
| `otlp_endpoint` | `String?` | `null` | Base of a collector (`https://collector:4318`), to export the spans; `http://` only to loopback |
| `headers` | `Map` | `{}` | Headers sent to the collector (token, tenant); `${NAME}` is replaced with a secret |
| `service_name` | `String` | `neo` | Attribute `service.name` |
| `timeout_s` | `u32` | `5` | Time limit for a send (1..=60) |
