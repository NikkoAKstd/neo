# How many people one server can carry

One neo server answers everyone: conversations, rooms, scheduled jobs and sub-agents share it. This page says what was measured, how messages wait, which settings to change, and how to measure again. It gives no number of people per server: that depends above all on **how fast your model answers**.

## What decides the wait

A turn (a message and its answer) holds a **slot** until its answer ends, tools and approvals included. `tools.max_concurrent_turns` sets the number of slots: 2 by default, up to 64.

While the slots are taken, messages wait. The wait follows from a division: with 8 slots and answers of 20 seconds, the server finishes 24 answers a minute, whatever its processor. **neo itself is rarely the limit**: in the measures below, it stays well under one core and 150 MiB.

For a server that several people share, raise the slots first:

```yaml
tools:
  max_concurrent_turns: 16   # turns at once (1..64)
  max_waiting_turns: 100     # messages that may wait for a slot (1..1000)
```

Check that your provider accepts that many calls at once, and follow the memory: long conversations and large files weigh more than the short ones of these tests. Beyond 300 MiB, the server refuses new turns until its memory goes down.

## Who goes first

1. **What someone waits for**: a message, and the results of the sub-agents that go back to a conversation. In order of arrival.
2. **The rest**: scheduled jobs, Kanban, rooms and calls of the [API](api.md). In order of arrival, and only when nobody of the first group waits.

A turn that runs is never stopped to let another pass. A server that people use without a pause makes its scheduled jobs wait: give it more slots.

## When there are too many messages

Nothing grows without a limit:

| What waits | Limit | Beyond |
|---|---|---|
| Messages waiting for a slot | `tools.max_waiting_turns` (100) | refused at once, with an explanation; nothing is written |
| Scheduled jobs and other background turns | as many, counted apart | the run is marked as failed, and says that the server is busy |
| Text sent to a conversation that is already answering | 1 MiB per conversation | refused, with an explanation |
| Messages waiting in a room | `rooms.max_pending_per_room` | refused |

A message that was accepted is not dropped: if the server is full or short of memory when its turn comes, it waits.

## Measures

Every person sends at the same moment, then again as soon as the answer is there: far more than people do in reality. The model is simulated: about a quarter of a second per answer, so that what is measured is neo. **With a real model, answers take longer, and so does the wait.**

<!-- measures -->
<!-- /measures -->

## Known limits

- **In a conversation, an approval holds its slot** until it is answered (5 minutes at most by default, `approval_timeout_s`). With 2 slots, two forgotten cards stop everyone: another reason to raise the slots. Scheduled jobs and Kanban tasks give theirs back while they wait.
- **Sub-agents** of the whole server make 2 model calls at once by default (`delegation.llm_concurrency`, up to 16). That is what makes the sub-agents of many people slow, not the slots.
- **Rooms** also have a limit of their own: `rooms.max_concurrent_turns` (3 by default, up to 8).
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
