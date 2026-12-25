-- Liens de lecture d'une conversation : une copie figée, secrets masqués, jusqu'à `expires_at`.
CREATE TABLE session_shares (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    title      TEXT NOT NULL DEFAULT '',
    -- JSON : `[{role, text, at}]`.
    body       TEXT NOT NULL,
    messages   INTEGER NOT NULL,
    login      TEXT NOT NULL,
    -- Secondes, comme les jetons.
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    views      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_session_shares_session ON session_shares (session_id);
