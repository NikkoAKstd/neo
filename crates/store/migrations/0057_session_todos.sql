-- The task list of a session (`todo_list` tool): one JSON list per session and a revision that
-- grows with every change. Removed with the session.
CREATE TABLE session_todos (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    items      TEXT NOT NULL DEFAULT '[]',
    revision   INTEGER NOT NULL DEFAULT 0
);
