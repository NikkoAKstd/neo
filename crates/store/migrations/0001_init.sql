CREATE TABLE sessions (
    id            TEXT PRIMARY KEY NOT NULL,
    title         TEXT,
    model         TEXT NOT NULL,
    system_prompt TEXT NOT NULL,
    tools_json    TEXT NOT NULL,
    cwd           TEXT,
    pinned        INTEGER NOT NULL DEFAULT 0,
    archived      INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE INDEX idx_sessions_updated_at ON sessions (updated_at);

CREATE TABLE messages (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id      TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    rank            INTEGER NOT NULL,
    role            TEXT NOT NULL CHECK (role IN ('system', 'user', 'assistant', 'tool')),
    content         TEXT NOT NULL,
    tool_calls_json TEXT,
    interrupted     INTEGER NOT NULL DEFAULT 0,
    created_at      INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_messages_session_rank ON messages (session_id, rank);
