-- Settings a Group Chat room applies to its members' hidden sessions before each of their turns:
-- reasoning effort, fast mode, approval mode. No row (or NULL / 0): the member's own defaults.
CREATE TABLE room_settings (
    room_id  TEXT PRIMARY KEY,
    effort   TEXT,
    fast     INTEGER NOT NULL DEFAULT 0,
    approval TEXT
);
