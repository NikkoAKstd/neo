# Matrix mode and sub-agents

When the agent shares the work out, and how to follow what it hands over. [All the pages about the interface](../web.md).

## Matrix mode

Just under the effort, the *Matrix mode* switch lets the agent **break the work down**: it first looks for the list of items (files, pages, questions), starts one sub-agent per item, has the findings checked by others, and only brings the synthesis back into the conversation. Useful when the same step applies to many items (audit, migrate, compare, review); for a small task, the agent works alone as usual.

For a single message, write "Matrix mode" in it ("review all the tests in Matrix mode"); `/matrix [on|off]` does the same as the switch. It needs the tools (`tools.enabled`), or the folder open in [an editor](../editors.md#where-the-agent-works), or [`neo --tools local`](../cli.md#tools-on-your-machine---tools-local) in the terminal. Each agent is billed like a conversation: `routing.delegation` gives them a cheaper model, and a card asks for your approval beyond 25 agents. An agent that works longer than 10 minutes is stopped: raise **Longest a sub-agent may run** (Settings › Configuration › Tools and execution, `delegation.child_timeout_s`, 4 hours at most, then restart) ([settings](../config/agents.md#delegation--sub-agents)).

![Chat: Matrix mode, under the effort](../assets/screenshots/web/chat-matrix-en.png)

During the work, a panel shows one line per phase and **one sign per agent**: it changes while the agent works, freezes once it is done, becomes a cross if it failed. You can continue the conversation meanwhile; the report arrives by itself.

- *Pause* lets the agents at work finish without starting others.
- *Stop* stops there and reports what is done.
- *Show the agents* gives the details: under an agent that did not complete, the reason (the model provider's error, for instance), and for each one a *Log* button with its tool calls and errors. Logs are kept in memory, for the latest agents only.

**If the server restarts** (an update, a crash), the dispatch goes on by itself: the results already there are kept and the agents that were cut go on from their own history. An agent that was waiting for your approval asks again. It comes back **paused**, and says why, in three cases; *Resume* lets it go on:

- the server stayed off for more than a day;
- it restarted several times without any agent finishing;
- the account it belongs to was closed.

![Chat: a dispatch in progress](../assets/screenshots/web/chat-matrix-run-en.png)

## Following a sub-agent

Outside Matrix mode too, the agent can hand a part of the work to sub-agents, which go on in the background. While they work, a line above the message says how many there are, and **Follow** opens a panel on the right. The *Sub-agents* button, at the top of the conversation, opens the same panel later, and lists the sub-agents of the conversation, at work or done.

Open one to see what it does: each tool it called, with its **arguments** and its **output**, what it wrote on the way, then its report. The panel fills in while it works. *Stop* ends that sub-agent only; the agent is told so.

![Chat: following a sub-agent, its tools, their arguments and their output](../assets/screenshots/web/chat-subagents-en.png)

The details are kept for the 50 most recent sub-agents of the server, and leave with the conversation. Past that, the panel still shows the report. A very long output is cut in the panel. The sub-agents of Matrix mode have their own panel, and those of a [workflow](../workflows.md) their card.
