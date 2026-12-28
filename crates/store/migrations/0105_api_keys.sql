-- Keys of the OpenAI-compatible API (`/v1`): each belongs to a login and opens only the agents it names. The key
-- itself is never stored, only its SHA-256.
CREATE TABLE api_keys (
    id           TEXT PRIMARY KEY,
    -- Lower case.
    owner        TEXT NOT NULL,
    name         TEXT NOT NULL,
    hash         TEXT NOT NULL UNIQUE,
    -- JSON array of agent names.
    agents       TEXT NOT NULL,
    -- 1: a call waits while its approval cards are shown in neo. 0: what needs a card is refused.
    wait_cards   INTEGER NOT NULL DEFAULT 0,
    -- 1: a call may write to the agent's memory.
    memory       INTEGER NOT NULL DEFAULT 0,
    -- Milliseconds.
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER,
    last_used_at INTEGER
);
CREATE INDEX idx_api_keys_owner ON api_keys (owner, created_at);

-- The conversation a program named (`X-Neo-Conversation`): its next calls go on in the same session.
CREATE TABLE api_conversations (
    key_id     TEXT NOT NULL REFERENCES api_keys (id) ON DELETE CASCADE,
    name       TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    PRIMARY KEY (key_id, name)
);
CREATE INDEX idx_api_conversations_session ON api_conversations (session_id);
