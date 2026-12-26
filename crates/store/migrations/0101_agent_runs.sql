-- One row per turn of the native agent, and one per tool call of it, so that a turn cut short can be inspected and
-- gone on with without running a call twice. No argument and no result is stored here (they are in `messages`):
-- only the name of the tool and a digest of the arguments.
CREATE TABLE agent_runs (
    id           TEXT PRIMARY KEY,
    session_id   TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    status       TEXT NOT NULL,
    -- Whether a person may resume it (an interactive turn, not a scheduled or Kanban one).
    resumable    INTEGER NOT NULL,
    -- JSON: what the turn ran under (owner, profile, model, plan mode).
    context      TEXT NOT NULL,
    -- The `messages` row of the prompt, and the last row of the session when the run stopped.
    user_row_id  INTEGER NOT NULL,
    tail_row_id  INTEGER,
    resumed_from TEXT,
    -- Milliseconds.
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    finished_at  INTEGER
);
CREATE INDEX idx_agent_runs_session ON agent_runs (session_id, created_at);
CREATE INDEX idx_agent_runs_status ON agent_runs (status);
CREATE TABLE agent_run_steps (
    run_id        TEXT NOT NULL REFERENCES agent_runs (id) ON DELETE CASCADE,
    seq           INTEGER NOT NULL,
    call_id       TEXT NOT NULL,
    tool          TEXT NOT NULL,
    args_digest   TEXT,
    -- Calling it again changes nothing (it only reads).
    replay_safe   INTEGER NOT NULL,
    status        TEXT NOT NULL,
    -- What the person who checked wrote.
    note          TEXT,
    created_at    INTEGER NOT NULL,
    dispatched_at INTEGER,
    finished_at   INTEGER,
    PRIMARY KEY (run_id, seq)
);
