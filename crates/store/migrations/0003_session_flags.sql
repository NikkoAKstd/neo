-- Display kind of a message (e.g. 'hidden' = kept in the history but never
-- shown or counted in the session list), and per-session UI flags.
ALTER TABLE messages ADD COLUMN display_kind TEXT;
ALTER TABLE sessions ADD COLUMN unread INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
