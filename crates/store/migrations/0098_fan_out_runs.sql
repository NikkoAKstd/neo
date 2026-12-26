-- Runs of Matrix mode still at work, so that a restart of the server goes on instead of losing what is done.
-- A run leaves once its report is delivered. The states are JSON that only `neo_server::fan_out` reads.
CREATE TABLE fan_out_runs (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    state      TEXT NOT NULL,
    -- Milliseconds: the last time the run moved forward.
    updated_at INTEGER NOT NULL
);
CREATE INDEX idx_fan_out_runs_session ON fan_out_runs (session_id);
CREATE TABLE fan_out_agents (
    run_id TEXT NOT NULL REFERENCES fan_out_runs (id) ON DELETE CASCADE,
    phase  INTEGER NOT NULL,
    idx    INTEGER NOT NULL,
    -- Its status and, once it is done, its result.
    state  TEXT NOT NULL,
    PRIMARY KEY (run_id, phase, idx)
);
