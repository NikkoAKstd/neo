# How many people one server can carry

One neo server answers everyone: conversations, rooms, scheduled jobs and sub-agents share it. This page says what was measured, how messages wait, which settings to change, and how to measure again. It gives no number of people per server: that depends above all on **how fast your model answers**.

## What decides the wait

A turn (a message and its answer) holds a **slot** until its answer ends, tools included. While it waits for a person (an approval, a question), it gives its slot back, and takes one again before going on. `tools.max_concurrent_turns` sets the number of slots: 2 by default, up to 64.

*Settings › System › Doctor* warns when at least three answers waited a minute or more for a slot in the last hour.

While the slots are taken, messages wait. People take turns: a freed slot goes to whoever has the fewest answers in progress, then to the one who has waited the longest, so that ten conversations of one person do not make the others wait behind them. Someone alone on the server uses every slot. (What someone just answered still comes first, and scheduled runs last.) A message that waits says how many are served before it, never whose they are; **Stop** withdraws it. The wait follows from a division: with 8 slots and answers of 20 seconds, the server finishes 24 answers a minute, whatever its processor. **neo itself is rarely the limit**: in the measures below, it stays well under one core and 150 MiB.

For a server that several people share, raise the slots first:

```yaml
tools:
  max_concurrent_turns: 16   # turns at once (1..64)
  max_waiting_turns: 100     # messages that may wait for a slot (1..1000)
```

Check that your provider accepts that many calls at once, and follow the memory: long conversations and large files weigh more than the short ones of these tests. Beyond 300 MiB, the server refuses new turns until its memory goes down.

## Who goes first

1. **What someone just answered**: a conversation, a room or a thread of Slack or Teams goes on after an approval or a question. If no slot is free, the conversation says that it waits for one.
2. **What someone waits for**: a message, and the results of the sub-agents that go back to a conversation. In order of arrival.
3. **The rest**: scheduled jobs, Kanban, rooms and calls of the [API](api.md). In order of arrival, and only when nobody of the first two groups waits.

A turn that runs is never stopped to let another pass. A server that people use without a pause makes its scheduled jobs wait: give it more slots.

## When there are too many messages

Nothing grows without a limit:

| What waits | Limit | Beyond |
|---|---|---|
| Messages waiting for a slot | `tools.max_waiting_turns` (100) | refused at once, with an explanation; nothing is written |
| Scheduled jobs and other background turns | as many, counted apart | the run is marked as failed, and says that the server is busy |
| Turns that wait for a person without a slot | 8 per slot (16 by default) | the turn keeps its slot while it waits |
| Text sent to a conversation that is already answering | 1 MiB per conversation | refused, with an explanation |
| Messages waiting in a room | `rooms.max_pending_per_room` | refused |

A message that was accepted is not dropped: if the server is full or short of memory when its turn comes, it waits.

## Measures

Every person sends at the same moment, then again as soon as the answer is there: far more than people do in reality. The model is simulated: about a quarter of a second per answer, so that what is measured is neo. **With a real model, answers take longer, and so does the wait.**

<!-- measures -->
Machine: 4 × AMD EPYC 9V45 96-Core Processor, 16 GiB (a GitHub runner), which also runs the simulated model and PostgreSQL 16.

Conversations, on SQLite:

| People writing at once | Slots | Wait: median / 95 % / 99 % (s) | Turns per second | Processor (% of a core) | Memory (MiB) |
| --- | --- | --- | --- | --- | --- |
| 10 | 2 | 1.0 / 1.0 / 1.0 | 7.7 | 3 | 107 |
| 25 | 2 | 2.8 / 3.1 / 3.1 | 7.8 | 3 | 112 |
| 50 | 2 | 6.2 / 6.2 / 6.2 | 7.8 | 3 | 114 |
| 100 | 2 | 12.6 / 12.6 / 12.6 | 7.8 | 3 | 124 |
| 10 | 8 | 0.0 / 0.3 / 0.3 | 25 | 7 | 110 |
| 25 | 8 | 0.5 / 0.8 / 0.8 | 27.8 | 8 | 112 |
| 50 | 8 | 1.3 / 1.5 / 1.6 | 29.4 | 9 | 115 |
| 100 | 8 | 2.9 / 3.1 / 3.1 | 30.8 | 11 | 123 |
| 10 | 32 | 0.0 / 0.0 / 0.0 | 40 | 11 | 105 |
| 25 | 32 | 0.0 / 0.0 / 0.0 | 83.3 | 21 | 114 |
| 50 | 32 | 0.0 / 0.3 / 0.3 | 90.9 | 22 | 118 |
| 100 | 32 | 0.6 / 0.7 / 0.8 | 100 | 23 | 128 |

The other scenarios. The time of a turn is split between the wait, the model, the tools and the person who approves (0.1 s here):

| Scenario | People | Slots | Wait, 95 % (s) | Model, 95 % (s) | Tools, 95 % (s) | Sub-agents, 95 % (s) | Total, 95 % (s) | Failed |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A model that takes 2 s to begin | 50 | 8 | 13.5 | 2.3 |  |  | 15.8 | 0 |
| A model that takes 2 s to begin | 50 | 32 | 2.3 | 2.3 |  |  | 4.6 | 0 |
| A tool, then a command to approve | 10 | 8 | 0.3 | 0.4 | 0.2 |  | 0.9 | 0 |
| A tool, then a command to approve | 50 | 8 | 2.5 | 0.4 | 0.2 |  | 3.1 | 0 |
| 10 other conversations wait for an approval | 10 | 2 | 1.0 | 0.3 |  |  | 1.3 | 0 |
| Three sub-agents each | 10 | 8 | 0.3 | 0.6 | 0.0 | 3.3 | 4.2 | 0 |
| Three sub-agents each | 25 | 8 | 0.7 | 0.6 | 0.0 | 8.2 | 9.5 | 0 |
| A room of two agents each | 10 | 8 |  |  |  |  | 1.9 | 0 |
| A room of two agents each | 25 | 8 |  |  |  |  | 4.2 | 0 |
| 15 scheduled jobs at the same time | 10 | 2 | 1.0 | 0.3 |  |  | 1.3 | 0 |
| PostgreSQL | 10 | 8 | 0.3 | 0.3 |  |  | 0.6 | 0 |
| PostgreSQL | 100 | 8 | 3.2 | 0.3 |  |  | 3.5 | 0 |
| PostgreSQL that cuts the connections every 0.5 s | 50 | 8 | 1.6 | 0.3 |  |  | 1.9 | 2 |
| Room for 12 messages only | 50 | 2 | 1.3 | 0.3 |  |  | 1.6 | 76 |

- **Stopping**: 100 people who press Stop at once are all answered in less than 0.1 s.
- **Too many messages**: with room for 12 messages, 76 of 100 are refused, all with the explanation; the others are answered.
- **Scheduled jobs**: started just before 10 people write, 13 of 15 wait until everyone is answered; none is lost.
- **Cut connections**: neo opens them again. Only the turns that were using the database at that moment fail.
<!-- /measures -->

## Limits per person and for the server

What one person does is counted for them: one person at their limit never stops another. A wider limit for the whole server protects it; the administrators are told (notification and audit entry `limit.near`) when 80 % of it is in use. In `personal` mode, where everybody is the same person, the limit of one person applies. A refusal says whose limit it is, its value and what to do.

| Limit | Per person | Whole server | Beyond |
|---|---|---|---|
| Devices that receive notifications | 32 | 2,000 | refused: remove one. The devices of a closed account are removed |
| Messages to the phone by the agent (`send_message`), per hour | 30 (10 per conversation) | 600 | refused: the agent says it in its reply |
| Speech (`text_to_speech`), calls per hour | 60 (and per conversation) | 1,200 | refused: try later |
| Side tasks at once (`/btw`, background, comparisons) | 8 | 32 | refused: wait for one to finish |
| Connector authorizations in progress | 4 (one per connector) | 32 | refused: finish or close one |
| Automation runs, per hour | — | `automations_per_hour` (30) | skipped, written in the notification feed and counted in `neo_automations_skipped_total` |

## Known limits

- **A turn that waits for a person** still uses memory, and still counts among the messages accepted (`tools.max_waiting_turns`) until it ends.
- **Sub-agents** of the whole server make 2 model calls at once by default (`delegation.llm_concurrency`, up to 16). That is what makes the sub-agents of many people slow, not the slots.
- **Rooms** also have a limit of their own: `rooms.max_concurrent_turns` (3 by default, up to 8). An approval that waits in a room holds one of these places, so forgotten cards can stop the other rooms, but nothing else.
- **The database writes one transaction at a time**, on SQLite and on PostgreSQL. It was not the limit in these measures.
- **One server is active at a time**, even with [high availability](high-availability.md): a second one takes over, it does not share the load.

Not measured: real models, large files and long conversations, real tools (theirs is the cost of what they run), a database on another machine.

## Measuring again

The test starts the real server, with a simulated model and simulated tools. It calls nothing outside and costs nothing.

```bash
cargo test --release -p neo-server --test load -- --ignored --nocapture
NEO_LOAD_ONLY=chat,tools NEO_LOAD_USERS=50 NEO_LOAD_SLOTS=16 cargo test --release -p neo-server --test load -- --ignored --nocapture
```

`NEO_LOAD_POSTGRES` adds the PostgreSQL scenarios: the URL of a server where the test may create a database, which it deletes at the end. `NEO_LOAD_OUT` writes the results to a file, that `node scripts/load/compare.mjs <file>` compares with `scripts/load/baseline.json`.

GitHub runs it every night (`nightly.yml`), and the run fails when a measure is clearly worse than the baseline. After a change that is meant to move the numbers, download `load-results` from that run and save it as the new baseline: `node scripts/load/compare.mjs results.jsonl --save`.
