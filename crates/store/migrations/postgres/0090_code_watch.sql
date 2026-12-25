-- Code mode: how the pull request of a session is followed (JSON; NULL: it is not).
ALTER TABLE code_sessions ADD COLUMN watch TEXT;
