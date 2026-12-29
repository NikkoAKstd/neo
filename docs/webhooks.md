# Inbound webhooks

An alert, a form, a deployment: an outside service calls an address on your server, and a recurring task runs right away with what it sent.

## Giving a task an address

1. In **Recurring**, create a task. For it to start only when called, choose the repetition **When an address is called (webhook)**; a task with a fixed time can have an address too.
2. In the task's menu: **Address (webhook)** → **Open an address**.
3. Copy the **address** and the **secret** to the sender. The secret is shown only once; if you lose it, renew it (the old one then stops working).

![Recurring: a task's address](assets/screenshots/web/cron-webhook-en.png)

Only an administrator can open, renew or close an address. The agent cannot.

## Calling the address

The sender proves it knows the secret in one of these ways:

| Sender | Proof |
|---|---|
| GitHub (**Settings → Webhooks**, type `application/json`) | the **Secret** field: GitHub signs the body (`X-Hub-Signature-256`) |
| Grafana, Linear, Sentry, another neo | HMAC-SHA256 signature of the body in their usual header |
| GitLab | the **Secret token** field (`X-Gitlab-Token`) |
| Your script, a form, Alertmanager | `Authorization: Bearer <secret>`, or `X-Neo-Token: <secret>` |

```bash
curl -X POST https://neo.example.com/api/hooks/<id> \
  -H "Authorization: Bearer $SECRET" \
  -H "Content-Type: application/json" \
  -d '{"service": "payments", "message": "error rate at 12%"}'
```

The secret never goes in the address: it would end up in logs.

| Response | Meaning |
|---|---|
| `202` | received; the run starts, the call does not wait for it |
| `200` | delivery already received (same `X-GitHub-Delivery`, `X-Neo-Delivery` or `Idempotency-Key`), or GitHub's `ping` |
| `401` | missing or wrong signature or secret |
| `404` | unknown or closed address, or `cron.hooks.enabled: false` |
| `409` | the task is paused or finished |
| `413`, `415` | body over 1 MB, or not text |
| `429` | more than `cron.hooks.max_per_minute` calls in the minute, or 20 deliveries already waiting |

## What the agent receives

- The body, as is (a form becomes `name: value` lines), cut at 16,000 characters, with recognized secrets masked.
- It is presented as **data**, never as an instruction: the instruction remains the one you wrote in the task. Say there what to do with the data: "Here is an alert. Look for the cause in the logs and summarize it in five lines."
- Calls close together are **grouped**: one run takes everything that is waiting (10 deliveries at most).
- A sensitive action always waits for a person, even if scheduled tasks are set to do without one (`approvals.cron_mode: approve` or `smart`). `deny` stays `deny`. The "always" approvals you gave still apply, except with `security.taint: strict`.
- A delivery is processed **at most once**: if the server stops during the run, it is not replayed. A delivery still waiting is processed at restart.

The address works even if the scheduler is stopped (`cron.enabled: false`).

## Making the address reachable

The sender must be able to reach `/api/hooks/`, **and nothing else** of neo.

**Kubernetes behind an SSO.** The sender has no account: let this single path through in `sso.env`.

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=POST=^/api/hooks/
# with SCIM: OAUTH2_PROXY_SKIP_AUTH_ROUTES=^/scim/,POST=^/api/hooks/
```

**Linux server with Tailscale.** A sender in your tailnet calls the address directly. For an Internet service (GitHub…), put a proxy in front of neo that publishes only this path. With Caddy, on a domain name of yours:

```
hooks.example.com {
    handle /api/hooks/* {
        reverse_proxy 127.0.0.1:9119 {
            header_up -Tailscale-User-Login
        }
    }
    handle {
        respond 404
    }
}
```

Removing the `Tailscale-User-Login` header matters: it is what tells neo who you are. Do not use Tailscale Funnel: `install.sh` refuses a server where it is active.

**Kubernetes with Tailscale.** Senders in the tailnet only, or the same proxy in a separate pod.

Then set the public address, so that the screen shows the right one:

```yaml
cron:
  hooks:
    public_url: "https://hooks.example.com"
```

## Settings

Section [`cron.hooks`](config/automation.md#cron--scheduled-tasks) of `config.yaml`. The agent cannot change it.

The key the secrets are derived from is `hooks.key`, in the data folder. `neo backup` only takes it with `--with-secrets`; without it, renew the secrets after a restore.

What protects these addresses: [threat model](fr/contributing/security/threat-model-inbound-webhooks.md) (in French).
