-- Graphs of dependent tasks run by sub-agents (the `workflow` tool): the graph as asked and the state of
-- each task, so that a run cut short can be resumed. It goes with its conversation.
CREATE TABLE workflow_runs (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    status     TEXT NOT NULL,
    -- JSON: the tasks, what they need and how each is checked.
    spec       TEXT NOT NULL,
    -- JSON: the status, attempts, deliverable and usage of each task.
    state      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_workflow_runs_session ON workflow_runs (session_id, created_at);
