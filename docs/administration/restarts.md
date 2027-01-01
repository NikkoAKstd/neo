# Restarting and updating without cutting people off

## A planned restart

**Settings › System › Restart the server** (administrators) does not cut what is being answered:

1. neo waits for the answers in progress, at most `server.restart_wait_s` (300 s). An answer that only waits for a person (an approval, a question) does not hold the restart: it is stopped and can be resumed afterwards, **its card is not kept**.
2. Meanwhile, messages written in neo are **kept and handled after the restart, once**; scheduled and Kanban tasks do not start (those missed run afterwards); in Slack and Teams, neo asks to send the message again.
3. The screen shows how many answers and people it waits for, with **Restart now** for emergencies and **Cancel**.

Everyone sees a banner while neo waits. Under the same button, a **message to everyone** (plain text, up to a week) announces a provider incident or a planned stop; it is written in the audit log. The settings that wait for a restart are all applied by this one restart.

```bash
curl -X POST   …/api/server/restart -d '{"wait_s": 600}'   # or {"now": true}
curl -X DELETE …/api/server/restart                        # cancel
```

## A stop asked by the system

On `SIGTERM` (`systemctl restart`, a Kubernetes rollout), neo waits the same way, at most `server.stop_wait_s` (20 s), then stops; a second signal stops at once. The wait, plus about 60 s to close, must fit in the time the system gives:

- **systemd**: 90 s by default. To wait longer, set `server.stop_wait_s` and, with `systemctl edit neo`, `TimeoutStopSec=` above it plus 60.
- **Kubernetes** (the Helm chart gives 60 s): keep `stop_wait_s` at 20 or below unless you raise `terminationGracePeriodSeconds`.

With two servers on PostgreSQL, the other takes over once the first has finished.

## Updates in a maintenance window

```yaml
update:
  check: true
  auto_install: true
  window: sun 03:00        # UTC; or `03:00` every day
```

With a window, neo installs during the hour that follows it, after the same wait, instead of waiting for nobody to be connected (which may never happen in a team).
