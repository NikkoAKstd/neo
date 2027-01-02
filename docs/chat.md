# Slack and Teams

Talk to your agents where your team already talks: a direct message, or a mention in a channel. A thread is a conversation of neo, which you also find in the browser. When an action needs your approval, the card appears in the thread, with its buttons.

Both are off by default. An administrator connects neo to Slack or Teams once; then each person links their own account.

> **Not tried yet on a real workspace.** The exchanges with Slack and Microsoft are tested against [strict imitations of theirs](contributing/connector-tests.md). The two app files below have not been imported yet; the one of Teams follows the format published by Microsoft.

## Linking your account

A Slack or Teams account is not an account of neo: until it is linked, neo only tells it how to do so.

1. In neo, **Settings → Integrations → Slack and Teams**, choose **Link an account**. A code appears, good for 10 minutes and for one use.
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
| `+1` or `-1` | rate the last answer of the thread as good or bad; after `-1`, you can say what was wrong. 👍 and 👎 work too. With `interface.ratings: false`, these are ordinary messages |
| 👍 / 👎 under an answer | the same rating, with the buttons of Slack and Teams, for that answer. Typed `-1` still takes a comment |
| `new` | in a direct message, start another conversation in the same thread |
| `link CODE` | link your account |

## Files

**You send.** Add a PDF, an image or another file to your message: the agent reads it as if you had added it in neo. Up to 6 files per message, 10 MiB each, 25 MiB for an image (PNG, JPEG, GIF, WebP). What cannot be read is named in the thread, with the reason, and the rest of your message is handled.

**The agent sends.** In a private chat, what the agent presents as an artifact (document, page, diagram, image…) comes as a file in the thread. In Teams, you first accept it: it goes to your own OneDrive. The offer holds for one day, and until neo restarts.

- **In a channel, no file is ever posted**: its members may not have your rights. The files stay in neo.
- In a channel of Teams, neo does not receive files: Microsoft only gives them to an app in a private chat.
- neo only downloads the files of a message sent to it, from a linked account.
- What a file says is outside text, like a web page: the approval cards that follow say that the agent has read some.

## Approving

The card shows the exact action. Two buttons: **Approve once** or **Refuse**. "Always allow" does not exist here: that choice is made in neo.

- A card is answered only by someone who could answer it in neo, at the moment of the click. An old click, or one from elsewhere, does nothing.
- In a channel, the others see that an action is waiting, not which one.
- Answered in neo, the card is updated in the thread.
- Without an answer after 15 minutes (`approval_timeout_s`), the action is refused.

When the agent asks a question, answer in the thread, with your words or the number of a choice.

## Connecting Slack

neo opens the connection (Slack's *Socket Mode*): **nothing has to be reachable from the Internet**. The server must be able to reach `slack.com` and `*.slack.com` over https.

In neo, **Settings → Integrations → Slack and Teams**, choose **Connect** next to Slack (administrators only):

1. **Create in Slack** opens Slack with the app already filled in: choose the workspace and confirm.
2. Paste its two tokens. The first (`xapp-…`) is made in **Basic Information → App-Level Tokens**, with the scope `connections:write`. The second (`xoxb-…`) appears in **Install App**, once the app is installed.
3. Choose the agent of the direct messages and, if you want, some channels.
4. **Check and save**: neo asks Slack whether the tokens are good. If it refuses, the reason is shown and nothing is written. If not, the tokens go to the vault; restart with the button offered.

![Settings: connecting Slack, step by step](assets/screenshots/web/chat-setup-en.png)

The same screen then says whether neo is connected, or why it is not. It takes a [vault](config/mcp.md) to keep the tokens there; without one, put them in `.env`.

<details>
<summary>Without the interface</summary>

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

</details>

The server's log says `slack: connected`, or why not.

**An app connected before files were supported** keeps working. When someone sends a file, neo says which right is missing. To give them: on api.slack.com, *OAuth & Permissions → Bot Token Scopes*, add `files:read` (read the files sent) and `files:write` (send those of the agent), then **Reinstall to Workspace**. Nothing to change in neo if the token stays the same.

## Connecting Teams

Microsoft calls neo: **one address must be reachable from the Internet**, over https: `https://<your address>/api/chat/teams`.

In neo, **Settings → Integrations → Slack and Teams**, choose **Connect** next to Teams (administrators only):

1. Check the address of neo: it is the one Microsoft will call.
2. In the [Teams Developer Portal](https://dev.teams.microsoft.com), or with an *Azure Bot* resource, register a **single tenant** bot. Give it the address shown as its *messaging endpoint*, turn on the Teams channel, and make a client secret. Copy into neo the application id, the directory id and the **value** of the secret.
3. **Download the app** gives a zip already filled in: add it in the Teams admin center (*Teams apps → Manage apps → Upload*).
4. Choose who answers, then **Check and save**: neo asks Microsoft whether the ids and the secret are good. Restart with the button offered.

neo cannot check by itself that Microsoft reaches its address: the screen says when it last received a message from Teams.

<details>
<summary>Without the interface</summary>

1. In the [Teams Developer Portal](https://dev.teams.microsoft.com), or with an *Azure Bot* resource, register a **single-tenant** bot. Write down the application id and the directory (tenant) id, and make a client secret.
2. Give it the address above as the *messaging endpoint*, and turn on the Teams channel.
3. Copy the folder [`examples/teams`](examples/teams/manifest.json): in `manifest.json`, replace the two `00000000-…` with the application id, and `neo.example.com` with your address. Zip the three files, without a folder, and add the app in the Teams admin center (*Teams apps → Manage apps → Upload*).
4. Give the secret to neo, in the vault or in `.env`: `TEAMS_APP_SECRET=…` (on Kubernetes, [the pod's identity](installation/kubernetes-identity.md) can replace it)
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

</details>

Each call must carry a token signed by Microsoft for your application, and come from your directory. Everything else is refused.

**An app added before files were supported**: download it again from neo and update it in Teams. Or, by hand, in its `manifest.json`, set `supportsFiles` to `true`, raise `version`, and upload it again. Until then, Teams does not offer to join a file.

**Making the address reachable.** The server must reach `login.botframework.com`, `login.microsoftonline.com` the address Teams answers from (`smba.trafficmanager.net`), and `*.sharepoint.com` for the files. Only open this path, as for [webhooks](webhooks.md#making-the-address-reachable). Behind an SSO:

```
OAUTH2_PROXY_SKIP_AUTH_ROUTES=POST=^/api/chat/teams$
```

## Opening a channel

A channel is read by all its members, who may not have the rights of the person asking. So it stays closed until an administrator puts it in the list, with the agent that answers there: in **Settings → Integrations → Slack and Teams → Edit**, paste the link of the channel or its id. In `config.yaml`:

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

## Results of scheduled tasks

In the form of a scheduled task, **Where to send the result** offers:

- **Slack: private message**, to the linked accounts of the owner of the task;
- **Slack: channel …**, one of the [opened channels](#opening-a-channel). All its members read the result. The list shows the name of the channel; an app connected before this needs the scopes `channels:read` and `groups:read` (*OAuth & Permissions → Bot Token Scopes*, then **Reinstall to Workspace**), or its id is shown. Not for a task whose results only its owner reads.

The message holds the result and a link to the conversation of the run (set `chat.public_url`). A failed run is reported; in a channel without saying why. A reply of `[SILENT]` sends nothing. Access, link and channel list are checked again at each sending. A result that cannot be sent is said on the task, with the reason, until its next run. Slack being busy or unreachable is tried a few times first. Only a person chooses this, in the web interface: an agent cannot set it, nor change the prompt of such a task.

Not yet: Teams, answering in the thread to go on with the run's conversation, and limits on how many messages are sent. A channel neo was not invited to is refused when it is chosen, and the screen says so.

## What stays the same

- A message is a prompt of the person who sends it: same rights, same budgets, same audit log. Disabling an account in neo cuts it off here too, even during an answer.
- **neo only answers in the thread that asked.** The agent chooses neither the channel nor the person, and has no tool to write elsewhere.
- From here, an agent makes no scheduled job, starts no sub-agent that goes on after the answer, and changes no setting of neo.
- What you write goes through Slack or Microsoft, and stays there: their retention rules apply to it, not neo's.
- If neo restarts during an answer, the thread is told: send the message again.

All the settings: [`chat`](config/automation.md#chat--slack-and-teams).
