-- An artifact handed over from a departing person (#183): who it came from.
CREATE TABLE artifact_handover (
    artifact_id TEXT PRIMARY KEY REFERENCES artifacts (id) ON DELETE CASCADE,
    from_login  TEXT NOT NULL
);
