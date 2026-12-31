# Automation and other programs

Scheduled tasks, rules on an event, the API and the chat apps. [All the sections](../config.md).

## `cron` — Scheduled tasks

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Turns the scheduler on |
| `approval_timeout_s` | `u32` | `1800` | Time waiting for a card before it is refused (60..21600) |
| `retention_days` | `u32` | `30` | Finished runs are deleted after this (1..3650) |
| `hooks.enabled` | `bool` | `true` | A task can have a [signed address](../webhooks.md) that triggers it. `false`: all of them answer 404. Configuration floor |
| `hooks.max_per_minute` | `u32` | `30` | Calls accepted per address and per minute (1..600) |
| `hooks.public_url` | `String` | `""` | Address through which senders reach neo, for display. Empty: the page's |

## `automations` — On an event, do (without a model)

Rules that react to a server event (those of the notification feed) by starting a **scheduled task**, without a model deciding anything. To call a URL (signed, with retries), use `webhooks.targets`.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `name` | `String` | **required** | Unique name (a-z, 0-9, `-`, `_`) |
| `on` | `String` | **required** | `update.available`, `update.failed`, `cron.run_finished`, `kanban.task_done`, `kanban.task_blocked`, `subagent.finished`, `turn.failed` or `skill.created` |
| `status` | `String?` | `null` | Exact status of the event (`failed`…); absent: all |
| `when` | `Map` | `{}` | Fields of the event that must equal these texts (`job_id`…), 4 at most |
| `run_job` | `String` | **required** | Identifier of the scheduled task to start |
| `cooldown_s` | `u64` | `60` | Minimum delay between two triggers of the rule (10..=86400) |

32 rules at most, 30 triggers per hour in total (`automations_per_hour` changes it; a run set aside is written in the notification feed). A rule never starts again the task whose event just came out (no loop). Rules are read at startup and are on the **configuration floor** (the agent does not give itself any).

```yaml
automations:
  - name: diagnose-on-failure
    on: cron.run_finished
    status: failed
    when: { job_id: "abc123" }
    run_job: "def456"
```

## `api` — API for other programs

Off by default. [What it does and how to use it](../api.md). Configuration floor; restart required.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `enabled` | `bool` | `false` | Opens `/v1`. `false`: every address answers 404, and no key can be made |
| `max_per_minute` | `u32` | `60` | Calls accepted per key and per minute (1..6000) |
| `max_concurrent` | `u32` | `4` | Calls of one key at the same time (1..64) |
| `approval_timeout_s` | `u64` | `300` | Time waiting for a card before it is refused, for the keys that wait (10..3600) |

## `chat` — Slack and Teams

Off by default. [What it does and how to connect it](../chat.md). Configuration floor; restart required.

| Key | Type | Default | Description |
|-----|------|--------|-------------|
| `public_url` | `String` | `""` | Address neo is opened at, put in the messages; empty: no link |
| `language` | `en` \| `fr` | `en` | Language of what neo writes itself (the agent follows the question) |
| `max_per_minute` | `u32` | `20` | Messages accepted per login and per minute (1..600) |
| `approval_timeout_s` | `u64` | `900` | Time a card or a question waits in a thread (30..86400) |
| `slack.enabled` | `bool` | `false` | Connects to Slack |
| `slack.app_token_env`, `slack.bot_token_env` | `String` | `SLACK_APP_TOKEN`, `SLACK_BOT_TOKEN` | Names of the variables (vault or `.env`) with the `xapp-…` and `xoxb-…` tokens |
| `slack.agent` | `String` | `default` | Agent of the direct messages |
| `slack.channels` | list | `[]` | Open channels: `{id, agent}`. Any other stays closed |
| `teams.enabled` | `bool` | `false` | Opens `POST /api/chat/teams`; `false`: 404 |
| `teams.app_id`, `teams.tenant_id` | `String` | `""` | Application (client) id of the bot, and its directory |
| `teams.secret_env` | `String` | `TEAMS_APP_SECRET` | Name of the variable (vault or `.env`) with the client secret |
| `teams.agent` | `String` | `default` | Agent of the personal chats |
| `teams.channels` | list | `[]` | Open channels: `{id, agent}`. Any other stays closed |
