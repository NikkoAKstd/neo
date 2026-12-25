-- A session belongs to a profile (a « bot » of hermes-conduit). Existing sessions
-- belong to the built-in `default` profile, so nothing changes for them.
ALTER TABLE sessions ADD COLUMN profile TEXT NOT NULL DEFAULT 'default';
CREATE INDEX idx_sessions_profile ON sessions(profile);
