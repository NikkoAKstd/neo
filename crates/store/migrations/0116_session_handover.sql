-- A conversation handed over from a departing person (#183): who it came from.
CREATE TABLE session_handover (
    session_id TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    from_login TEXT NOT NULL
);
