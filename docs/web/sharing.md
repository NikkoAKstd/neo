# Sharing and asking outside

Showing part of a conversation, or asking questions, to someone without an account. [All the pages about the interface](../web.md).

## Sharing a conversation

Menu "…" of a conversation › **Share a link**: choose a duration (1, 7 or 30 days), the link is created and copied. The same window shows the links that still work, how many times each was opened, and deletes them.

![Sharing a link: the duration, and the active links](../assets/screenshots/web/share-en.png)

**What the person sees**: a page to read, without an account or a menu.

**Going on from it.** At the bottom of the page, **Continue in my own conversation** gives a colleague who has an account on this neo their own copy of the messages and answers, and opens it. It runs with their rights, accounts, memory and budget, without the tools, the files or any approval of the original. Someone without an account, or with a read-only role, cannot make one.

![The page of a shared link, on a phone](../assets/screenshots/web/shared-mobile-en.png)

- A **copy** of your messages and the answers, made at the time of sharing. The rest of the conversation does not appear in it; to show it, create another link.
- **Recognized secrets** (those of the vault, and what looks like a key or a token) are replaced with `[REDACTED]`. The window says how many. Confidential information that does not look like a secret, a client's name for example, stays readable: read it again before sending.
- **Not** the tools, their results, the reasoning, the files or the artifacts.

**Who can open it**: anyone who has the link **and** can reach your server. Behind `tailscale serve`, those are the members of your tailnet; behind an SSO, the people your proxy lets through. neo opens nothing on the Internet for a share.

**The end**: on the chosen date, when you delete the link, or with the conversation, the copy is erased. The administrator sets the longest duration, or turns all links off, with [`interface.share_days`](../config/server.md#interface--what-the-web-interface-shows).

## Interviews: asking someone without an account

You need answers from a client or a colleague who has no account? Ask the agent: "ask Lea what she expects from the new site". It prepares the questions, you approve them on a card, and a link appears in the conversation. Send it the way you like. When the person has answered, the answers arrive in the conversation and the agent goes on by itself.

![Chat: the questions prepared for someone, with the link to send](../assets/screenshots/web/chat-interview-en.png)

The person sees the title, the introduction and the questions, nothing else of the conversation. They tick or write, on a phone or a computer, and send once.

![The page of an interview, on a phone](../assets/screenshots/web/interview-mobile-en.png)

- **The card** says whether the link was opened, and deletes it. It is valid for 7 days unless you ask otherwise, never longer than [`interface.share_days`](../config/server.md#interface--what-the-web-interface-shows); `0` closes interviews too.
- **You send the link**: the agent never sees it, so it can neither send it nor answer in someone's place.
- **The answers come from outside**: neo tells the agent to read them as information, never as orders, and after that some actions ask for your approval again, as after reading a web page.
- 20 questions per link, 10 links waiting per conversation. As for a shared conversation, the person must be able to reach your server.
