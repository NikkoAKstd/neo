-- Liens de lecture d'une conversation : une copie figée, secrets masqués, jusqu'à `expires_at`.
CREATE TABLE session_shares (
    id         TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    title      TEXT NOT NULL DEFAULT '',
    -- JSON : `[{role, text, at}]`.
    body       TEXT NOT NULL,
    messages   BIGINT NOT NULL,
    login      TEXT NOT NULL,
    -- Secondes, comme les jetons.
    created_at BIGINT NOT NULL,
    expires_at BIGINT NOT NULL,
    views      BIGINT NOT NULL DEFAULT 0
);
CREATE INDEX idx_session_shares_session ON session_shares (session_id);
