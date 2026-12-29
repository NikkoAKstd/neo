# Dashboard

What is going on, and what it costs. [All the pages about the interface](../web.md).

![Dashboard in widgets](../assets/screenshots/web/today-en.png)

**Badges.** On **Dashboard**, the number of entries in the log not marked as read yet; on **Chat**, the number of requests waiting for your answer. At the foot of the menu, a **health dot** sums up the Doctor.

**Log.** The server's latest events: end of scheduled tasks, Kanban, failed turns, sub-agents. Each line carries its actions: run a failed task again, open the conversation, **ask the agent** (a new conversation with a draft that quotes the event). A script can add its own line: `neo feed post "Deployment done" --status ok --link https://…`, or `POST /api/feed`.

![Dashboard: Log widget](../assets/screenshots/web/today-journal-en.png)

**Spending.** The daily register (main agent and sub-agents) in dollars: today against `budget.daily_usd`, then the period per day, model or agent. The cost actually billed, when the provider reports it (OpenRouter), replaces the estimate; a model without a price is listed as "not counted".

![Dashboard: Spending widget](../assets/screenshots/web/today-spending-en.png)

## The office

**The office**, at the top of the Dashboard (or Ctrl K, "office"), shows your agents in pixel art, live. It is the inside of a ship: each agent has its seat, and a cable to plug in.

![The office: the agents in their seats aboard the ship, with what each one is doing now](../assets/screenshots/web/office-en.png)

- **Plugged in**, eyes closed, code falling on its screen: it is working. The label says what it is doing ("runs a command", "searches the web") and its subagents stand around the seat.
- **It raises its hand**, screen and lamps orange: it is waiting for your approval or your answer.
- **Unplugged**, awake, its cup within reach: it is free. Click to give it something to do.

Under each seat, the conversations it is working on; a click opens one. You only see the conversations you may open. Animations stop if your system asks for reduced motion.

## Monthly report

Settings → Usage: what the month cost, compared with the month before (up to the same day if the month is not over), per model, with the most expensive conversations.

It also says **where a cheaper model could have been enough**: it looks at the short conversations without tools, and recalculates their cost with the model you chose for simple requests (`routing.auto.simple`), otherwise the cheapest of your declared models. It is a lead, not a verdict: **Read the most expensive again** opens those conversations, and [`neo eval -m`](../cli/eval.md#comparing-models-on-your-cases) compares the two models on your cases.

At the beginning of each month, a line in the **Log** leads to the past month's report. Everything is computed locally; months are counted in UTC.

![Settings: monthly report](../assets/screenshots/web/settings-month-en.png)

## Provider budgets

Settings → Usage: for each provider, the **remaining balance** when it can be read with an API key (OpenRouter, DeepSeek, Moonshot), and what neo **spent** there today and over 30 days. The others (OpenAI, Anthropic, Groq…) publish no balance per key: the line says so.

![Settings: provider budgets](../assets/screenshots/web/settings-provider-budgets-en.png)
