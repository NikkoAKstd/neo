-- Code mode: a session tied to a GitHub repository, a branch and an environment. The working folder of
-- such a session is disposable (its workspace goes with the session); the environment is what stays.
CREATE TABLE code_environments (
    id         TEXT PRIMARY KEY,
    profile    TEXT NOT NULL,
    name       TEXT NOT NULL,
    network    TEXT NOT NULL,
    variables  TEXT NOT NULL,
    -- The names of its secret variables; their values are in the vault.
    secrets    TEXT NOT NULL,
    setup      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (profile, name)
);
-- No foreign key to sessions: the row outlives a deleted session until its folder is gone (state 'dropping').
CREATE TABLE code_sessions (
    session_id     TEXT PRIMARY KEY,
    profile        TEXT NOT NULL,
    repo           TEXT NOT NULL,
    base_branch    TEXT NOT NULL,
    work_branch    TEXT NOT NULL,
    environment_id TEXT NOT NULL,
    workspace      TEXT NOT NULL,
    state          TEXT NOT NULL,
    detail         TEXT NOT NULL,
    pr_url         TEXT,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);
