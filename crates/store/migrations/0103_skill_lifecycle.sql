-- Trust lifecycle of the skills the agent writes: the state of the current version of each, and the
-- history of every version and decision. No skill text: names, digests, states, findings and results.
CREATE TABLE skill_lifecycle (
    name           TEXT PRIMARY KEY,
    state          TEXT NOT NULL,
    -- Digest of the files of the version the state is about.
    hash           TEXT NOT NULL,
    version        INTEGER NOT NULL,
    creator        TEXT NOT NULL,
    profile        TEXT NOT NULL,
    -- Provenance outlives the conversation: no foreign key.
    source_session TEXT,
    source_run     TEXT,
    model          TEXT,
    -- JSON array of the findings of the static checks.
    checks         TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
);
CREATE TABLE skill_lifecycle_events (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL,
    version     INTEGER NOT NULL,
    hash        TEXT NOT NULL,
    body_digest TEXT NOT NULL,
    from_state  TEXT,
    to_state    TEXT NOT NULL,
    actor       TEXT NOT NULL,
    reason      TEXT NOT NULL,
    -- JSON object: findings or evaluation results.
    details     TEXT NOT NULL,
    at          INTEGER NOT NULL
);
CREATE INDEX idx_skill_lifecycle_events_name ON skill_lifecycle_events (name, id);
CREATE INDEX idx_skill_lifecycle_events_body ON skill_lifecycle_events (body_digest);
