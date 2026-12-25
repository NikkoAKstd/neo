-- Scheduled jobs and their runs.
--
-- A run is an ordinary session (`sessions.source = 'cron'`, as upstream:
-- `source` / `created_source` "cron"). The new column defaults to 'desktop',
-- which is what every existing row (and every non-cron session) is, so the
-- existing list queries keep returning the same rows; callers that must hide
-- cron sessions (the app excludes `cron,kanban,tool,oneshot`) filter on it.
ALTER TABLE sessions ADD COLUMN source TEXT NOT NULL DEFAULT 'desktop';

-- Times are Unix milliseconds (UTC), like the rest of the store; the REST
-- layer renders them as ISO 8601. `schedule` holds the normalized schedule
-- string ('every 60m', a 5-field cron expression, or an RFC 3339 instant for
-- a one-shot): the server parses it, the store does not. `deliver` is any
-- string (upstream accepts anything). `state` is the recorded
-- scheduled | paused | completed.
CREATE TABLE cron_jobs (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    prompt      TEXT NOT NULL,
    schedule    TEXT NOT NULL,
    timezone    TEXT NOT NULL,
    deliver     TEXT NOT NULL DEFAULT 'local',
    model       TEXT,
    provider    TEXT,
    base_url    TEXT,
    enabled     INTEGER NOT NULL DEFAULT 1,
    state       TEXT NOT NULL DEFAULT 'scheduled'
                CHECK (state IN ('scheduled', 'paused', 'completed')),
    paused_at   INTEGER,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    next_run_at INTEGER,
    last_run_at INTEGER,
    last_status TEXT,
    last_error  TEXT
);

CREATE INDEX idx_cron_jobs_due ON cron_jobs (next_run_at) WHERE enabled = 1;

-- `session_id` goes NULL when the session is deleted: the history of runs
-- outlives its transcript.
CREATE TABLE cron_runs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id      TEXT NOT NULL REFERENCES cron_jobs (id) ON DELETE CASCADE,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER,
    state       TEXT NOT NULL
                CHECK (state IN ('running', 'waiting_approval', 'succeeded',
                                 'failed', 'interrupted', 'skipped')),
    session_id  TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    error       TEXT
);

CREATE INDEX idx_cron_runs_job ON cron_runs (job_id, started_at);
-- At most one live run per job (the REST `trigger` answers 409 otherwise).
CREATE UNIQUE INDEX idx_cron_runs_live ON cron_runs (job_id)
    WHERE state IN ('running', 'waiting_approval');
