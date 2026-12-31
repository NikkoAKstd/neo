# Slack and Teams

Talk to your agents where your team already talks: a direct message, or a mention in a channel. A thread is a conversation of neo, which you also find in the browser. When an action needs your approval, the card appears in the thread, with its buttons.

Both are off by default. An administrator connects neo to Slack or Teams once; then each person links their own account.

> **Not tried yet on a real workspace.** The exchanges with Slack and Microsoft are tested against [strict imitations of theirs](contributing/connector-tests.md). The two app files below have not been imported yet; the one of Teams follows the format published by Microsoft.

## Linking your account

A Slack or Teams account is not an account of neo: until it is linked, neo only tells it how to do so.

1. In neo, **Settings → Agents → Slack and Teams**, choose **Link an account**. A code appears, good for 10 minutes and for one use.
2. Send it to neo in a **direct message**: `link ABCD-EFGH`.
3. Go back to neo: the account that sent the code is shown. Confirm it if it is yours.

![Settings: an account waits to be confirmed](assets/screenshots/web/chat-accounts-en.png)

You can remove the link at any time on the same screen. It takes effect at the next message or click.

## Talking to an agent

- **Direct message**: write. In Slack, each message opens a thread and neo answers in it; go on in that thread. In Teams, a personal chat is a single conversation.
- **Channel**: mention neo (`@neo`). It answers in the thread. It only reads the messages that mention it.
- Whoever opens a thread owns the conversation. In a channel, someone else starts a thread of their own.
- Several messages in the same thread are done one after the other.

| Send | To |
|---|---|
| `stop` | stop the answer being prepared |
| `new` | in a direct message, start another conversation in the same thread |
| `link CODE` | link your account |

The files you send are not read: add them in neo. The files an agent makes stay in neo too.

## Approving

The card shows the exact action. Two buttons: **Approve once** or **Refuse**. "Always allow" does not exist here: that choice is made in neo.

- A card is answered only by someone who could answer it in neo, at the moment of the click. An old click, or one from elsewhere, does nothing.
- In a channel, the others see that an action is waiting, not which one.
- Answered in neo, the card is updated in the thread.
- Without an answer after 15 minutes (`approval_timeout_s`), the action is refused.

When the agent asks a question, answer in the thread, with your words or the number of a choice.

## Connecting Slack

neo opens the connection (Slack's *Socket Mode*): **nothing has to be reachable from the Internet**. The server must be able to reach `slack.com` and `*.slack.com` over https.

1. On [api.slack.com/apps](https://api.slack.com/apps): **Create New App → From a manifest**, choose the workspace, and paste [`slack-app.yaml`](examples/slack-app.yaml).
2. **Basic Information → App-Level Tokens**: make a token with the scope `connections:write`. It starts with `xapp-`.
3. **Install App**: install it in the workspace. The token of the bot starts with `xoxb-`.
4. Give both to neo, in the vault or in `.env`:

   ```
   SLACK_APP_TOKEN=xapp-…
   SLACK_BOT_TOKEN=xoxb-…
   ```

5. In `config.yaml`, then restart:

   ```yaml
   chat:
     public_url: "https://neo.example.com"   # to put links to neo in the messages
     language: en                            # what neo writes itself: en or fr
     slack:
       enabled: true
       agent: default                        # who answers direct messages
   ```

The server's log says `slack: connected`, or why not.

## Connecting Teams

Microsoft calls neo: **one address must be reachable from the Internet**, over https: `https://<your address>/api/chat/teams`.

1. In the [Teams Developer Portal](https://dev.teams.microsoft.com), or with an *Azure Bot* resource, register a **single-tenant** bot. Write down the application id and the directory (tenant) id, and make a client secret.
2. Give it the address above as the *messaging endpoint*, and turn on the Teams channel.
3. Copy the folder [`examples/teams`](examples/teams/manifest.json): in `manifest.json`, replace the two `00000000-…` with the application id, and `neo.example.com` with your address. Zip the three files, without a folder, and add the app in the Teams admin center (*Teams apps → Manage apps → Upload*).
4. Give the secret to neo, in the vault or in `.env`: `TEAMS_APP_SECRET=…`
5. In `config.yaml`, then restart:

   ```yaml
   chat:
     public_url: "https://neo.example.com"
     teams:
       enabled: true
       app_id: "11111111-2222-3333-4444-555555555555"
       tenant_id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"
       agent: default
   ```

Each call must carry a token signed by Microsoft for your application, and come from your directory. Everything else is refused.

**Making the address reachable.** The server must reach `login.botframework.com`, `login.microsoftonline.com` and the address Teams answers from (`smba.trafficmanager.net`). Only open this path, as for [webhooks](webhooks.md#making-the-address-reachable). Behind an SSO:

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=POST=^/api/chat/teams$
```

## Opening a channel

A channel is read by all its members, who may not have the rights of the person asking. So it stays closed until an administrator puts it in the list, with the agent that answers there:

```yaml
chat:
  slack:
    channels:
      - {id: C0123456789, agent: support}
  teams:
    channels:
      - {id: "19:…@thread.tacv2", agent: support}
```

The id, not the name: in Slack, at the bottom of the channel's details; in Teams, in the channel's link. Then invite neo to the channel (Slack: `/invite @neo`; Teams: add the app to the team).

In a channel, the agent does not write its memory and does not search your other conversations. It still reads its own memory and its documents: choose an agent made for it.

## What stays the same

- A message is a prompt of the person who sends it: same rights, same budgets, same audit log. Disabling an account in neo cuts it off here too, even during an answer.
- **neo only answers in the thread that asked.** The agent chooses neither the channel nor the person, and has no tool to write elsewhere.
- From here, an agent makes no scheduled job, starts no sub-agent that goes on after the answer, and changes no setting of neo.
- What you write goes through Slack or Microsoft, and stays there: their retention rules apply to it, not neo's.
- If neo restarts during an answer, the thread is told: send the message again.

All the settings: [`chat`](config/automation.md#chat--slack-and-teams).
