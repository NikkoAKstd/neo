# Tests with Slack, Teams and API programs

neo talks to services it does not control. Their tests come in three kinds, never mixed in the results:

| Coverage | Against what | When |
|---|---|---|
| **Mocked** | simple imitations, inside the tests of neo | on each pull request |
| **Contract** | strict stand-ins, which refuse what the real service refuses; for the API, the real programs of others | on each pull request |
| **Live** | the real service, with accounts made for tests | every Wednesday and by hand, if the accounts are set |

A green live run says that it worked that day. It does not promise that the service will not fail or change tomorrow.

> **The live part has not run yet**: no test account is set. The stand-ins follow the published formats and the official libraries of Slack and Microsoft.

## Running them

```bash
node scripts/connectors.mjs                      # mocked and contract, for the three providers
node scripts/connectors.mjs slack --contract     # one provider, one coverage
node scripts/connectors.mjs slack --live         # the real Slack
```

The programs that call the API have to be [installed first](../../scripts/openai-clients/README.md). The table at the end has one line per provider and one column per coverage. What did not run is shown as *not run*, never as passed.

On GitHub, *Actions › Connectors › Run workflow* does the three coverages and shows the same table.

## What is tried

| | Slack | Teams | Programs (`/v1`) |
|---|---|---|---|
| Connection | sign-in, Socket Mode, connection cut | sign-in, signing keys of Microsoft, forged key refused | address, key, model |
| Whole path | message, answer, file received and sent, approval, refusal, approval in a channel | message, answer in a thread, approval, refusal; stand-in only: file received and accepted | whole and streamed answer, action approved in neo |
| Events | repeated, late, out of order | repeated | |
| Faults | rate limit, `503`, answer lost, right removed | rate limit, `503`, answer lost, app removed | failed turn, rate limit |
| Credentials | wrong then good token, revoked token | wrong then good secret, expired token | unknown key; live: wrong key of the model provider |

The programs are the official OpenAI libraries for Python and JavaScript, the AI SDK of Vercel, and `llm`.

**What stays simulated, even live.** Neither Slack nor Microsoft lets a program write or press a button as a person. A relay between neo and the service does it, on a message that really is there; it also provokes the faults. The results name these scenarios. Everything neo sends is real. For Teams, this means that the call from Microsoft to a public neo is **not** tried: check it once by hand, with a real message, then a file in a private chat: a program has no OneDrive. For Slack, [you can play the person](#playing-the-person).

## Preparing the accounts

Never use a workspace where people work, nor one of your own. The tests write, approve and delete. They stop before the first message when the name of the workspace or team does not hold the word `test`.

Never paste a token in an issue, a pull request or a conversation. If it happens, revoke it.

### Slack

1. Create a new workspace whose name holds the word `test`, such as `neo test`.
2. On [api.slack.com/apps](https://api.slack.com/apps), create an app **From a manifest** in this workspace, with [`slack-app.yaml`](../examples/slack-app.yaml). It asks for the seven rights neo uses, and no other. Keep this app for the tests: Slack shares the events between all the programs connected to one app.
3. In *Basic Information › App-Level Tokens*, create a token with the single right `connections:write`.
4. In *Install App*, install it and copy the bot token.
5. Create a channel for the tests and invite the app: `/invite @neo`.

| Name | Value | Kind |
|---|---|---|
| `NEO_LIVE_SLACK_TEAM` | id of the workspace, `T…` | variable |
| `NEO_LIVE_SLACK_PERSON` | your member id in this workspace, `U…` (*Profile › Copy member ID*) | variable |
| `NEO_LIVE_SLACK_CHANNEL` | id of the test channel, `C…` | variable |
| `NEO_LIVE_SLACK_APP_TOKEN` | the `xapp-…` token | **secret** |
| `NEO_LIVE_SLACK_BOT_TOKEN` | the `xoxb-…` token | **secret** |

### Teams

A free or personal Teams account is not enough: Microsoft asks for a [work or school account](https://learn.microsoft.com/en-us/microsoftteams/platform/toolkit/accounts) to build an app. Use a Microsoft 365 organization kept for tests. Without one, leave Teams out: its live part is skipped.

1. Create a team whose name holds the word `test`, with a channel for the tests.
2. Register a single-tenant bot and add its app to this team only: steps 1 and 3 of [Connecting Teams](../chat.md#connecting-teams). The tests need no public address.

| Name | Value | Kind |
|---|---|---|
| `NEO_LIVE_TEAMS_APP_ID` | application id of the bot | variable |
| `NEO_LIVE_TEAMS_TENANT` | id of the organization (tenant) | variable |
| `NEO_LIVE_TEAMS_TEAM` | id of the team, `19:…@thread.tacv2` (decoded from *Get link to team*) | variable |
| `NEO_LIVE_TEAMS_CHANNEL` | id of the channel, `19:…@thread.tacv2` (decoded from *Get link to channel*) | variable |
| `NEO_LIVE_TEAMS_PERSON` | object id, in Microsoft Entra, of a member of the team | variable |
| `NEO_LIVE_TEAMS_SECRET` | client secret of the application, with a short life | **secret** |

### A real model, for the API

| Name | Value | Kind |
|---|---|---|
| `NEO_LIVE_MODEL_URL` | address of an OpenAI-compatible provider | variable |
| `NEO_LIVE_MODEL_NAME` | a model that uses tools | variable |
| `NEO_LIVE_MODEL_KEY` | a key for the tests only, with a low spending limit | **secret** |

A run makes about twenty short calls.

### Where to put them

- **On GitHub**: *Settings › Environments*, create `connectors-live`, allow only the branches `develop` and `main`, then add the variables and the secrets above. Pull requests never receive them.
- **On your machine**: in a file outside the repository, readable by you alone, loaded for one run:

  ```bash
  (set -a; . ~/neo-live.env; node scripts/connectors.mjs slack --live)
  ```

A missing value skips the provider, and the table names it.

## Playing the person

With `NEO_LIVE_SLACK_BY_HAND=1`, the terminal tells you what to write and what to press in Slack: a message, an approval, then an approval in the channel. You have three minutes for each. The other scenarios stay simulated.

```bash
(set -a; . ~/neo-live.env; NEO_LIVE_SLACK_BY_HAND=1 node scripts/connectors.mjs slack --live)
```

## Revoking the token

The scenario *token revoked* really revokes the bot token of Slack: it runs live only when you ask for it, with `NEO_LIVE_SLACK_REVOKE=1` or the box of the workflow. Install the app again afterwards, and put the new token in place of the old one.

## Reading a failure

A failure gives the provider, the scenario, the step that was expected, and the last calls: method, status, name of the error, id of the request at Slack or Microsoft. That id is what their support asks for. No token nor text of a message is written, and a run whose output holds a secret fails, with the secret masked.

## What is left behind

The last scenario deletes every message neo sent. What a person wrote by hand stays: neo has no right to delete it. If a run is stopped before its end, delete the messages of neo in the test channel and in its direct messages.
