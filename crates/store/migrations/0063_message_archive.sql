-- Rows a compaction replaced by its summary. They used to be deleted; they are kept here (bounded per
-- session, oldest first out) so that `session_search` can give back what the summary dropped, tool
-- output included. Removed with their session.
CREATE TABLE message_archive (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id      TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    rank            INTEGER NOT NULL,
    role            TEXT NOT NULL,
    content         TEXT NOT NULL,
    tool_calls_json TEXT,
    tool_call_id    TEXT,
    created_at      INTEGER NOT NULL,
    archived_at     INTEGER NOT NULL
);
CREATE INDEX idx_message_archive_session ON message_archive (session_id, rank);
