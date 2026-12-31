# Isolation between accounts

In [enterprise mode](../enterprise.md), what a person owns is out of reach of the others. This page says who owns each kind of data and where the rule is enforced. In `personal` mode everyone admitted shares everything: nothing here applies, except the closing of a disabled account.

## Rules

1. **An identifier is not a right.** Knowing the identifier of a conversation, of a card or of an artifact opens nothing.
2. **Access is judged at each request**, not when the connection opens: each REST request, each WebSocket message, each answer to a card.
3. **When access changes, what is open closes.** Account disabled or withdrawn by the identity provider, other role, conversations transferred or erased: the sockets of that login close (code 1008) and the client has to come back, or is refused.
4. **The work of a closed account stops**: the turn at work, its sub-agents and its workflows are interrupted, its cards withdrawn, its queue emptied, its fan-outs paused. No tool is called and no model either. A tool call that had already reached the tools daemon is cancelled; what it had already written stays.
5. **When the database does not answer, access is refused.**
6. **A task works in someone's name** ([Tasks](../enterprise.md#tasks-whose-name-they-work-in)): a scheduled or Kanban task, and work handed out by Oracle, belongs to who asked for it, and stops when their account is closed. What the server creates for nobody (a team task, Oracle's brief and night pass) belongs to the team: everyone reads its conversations, readers change nothing.

## Data and enforcement

| Data | Belongs to | Enforced by |
|---|---|---|
| Conversations, messages, exports, reading links, interviews | the login that opened them (`sessions.owner`) | `Governance::can_access_session`, called by `roles_layer` (REST, decoded identifier) and `SessionGuard` (WebSocket) |
| Lists, search, usage, offline copy | filtered by owner | `Governance::hidden_owner_filter`, in the SQL query |
| Questions and approvals | the conversation that asks | `turn_with_card`, `approvals::answer` |
| Runs, sub-agents, fan-outs, workflows, traces, comparisons | their conversation: a run is looked up **in** a conversation | `SessionGuard`, then the parent in each query |
| Attached files, workspace of a conversation | the owner of the conversation | `rest/fs.rs` (`target`) |
| Images sent to the chat | whoever knows their name (128 random bits); not listed anywhere | `uploads.rs` |
| Artifacts | the owner of the conversation that made them | `rest/artifacts.rs`; the agent's tool stays in its own |
| `USER.md`, approval rules, voices | the login who asks | `rest/memory.rs`, `rest/approval_rules.rs`, `voices.rs` |
| Keys of the [API](../api.md) | the login who made them; a key opens `/v1` only, for the agents it names | `rest/api_keys.rs`, `openai_api.rs` |
| [Slack and Teams](../chat.md) accounts, and the codes that link them | the login who linked them; a thread belongs to the login who opened it | `rest/chat.rs`, `chat/mod.rs` |
| Vectors of the [search by meaning](../documents.md#search-by-meaning) | whoever may read the document now: a search lists its folder first, then compares only what is listed | `semantic.rs` (`closest`) |
| Phones and browsers notified | the login that subscribed them | `push_audience` |
| Notification journal | an entry about a conversation follows it; the others are the team's | `rest/feed.rs` |
| Search by the agent (`session_search`) | the owner of its conversation | `owner_scope` |
| `MEMORY.md`, agents, skills, projects, shared workspaces, rooms, Oracle's conversation, team tasks, folders of the server | the team | role (`roles.rs`) |
| Scheduled and Kanban tasks: what starts or rewrites one, and private results | its owner (`cron_jobs.owner`, `kanban_tasks.owner`), or an administrator | `task_owner.rs`, asked by `rest/cron.rs`, `rest/kanban.rs` and the agent's tools |
| Configuration, secrets, providers, copies, audit log | administrators | `roles.rs` |
| Agent tools that administer | the owner of the conversation must be an administrator **when the tool is called** | `role_gate.rs` |

Two consequences to know: a **room**, a **project folder** or a **shared workspace** is a place for the team, what is put there is read by everyone; and an administrator sees every conversation, which is audited when they change something.

## What keeps this page true

`crates/server/tests/tenant_isolation.rs` runs on every pull request, with two people and an administrator:

- every WebSocket method is called on someone else's conversation, and must refuse;
- every REST route that takes no identifier is read by both, and must show nothing of the other;
- a **new** method or route fails the build until somebody writes who may reach it.

The other tests, by threat: [Security regression tests](security-tests.md).
