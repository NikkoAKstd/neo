-- Slack and Microsoft Teams: the accounts linked to a login, the threads that are conversations of neo, and what was
-- received (one delivery is handled once). No text of a message is kept here.
CREATE TABLE chat_links (
    id         TEXT PRIMARY KEY,
    -- 'slack' or 'teams'.
    platform   TEXT NOT NULL,
    -- The Slack workspace, or the Microsoft tenant.
    team       TEXT NOT NULL,
    account    TEXT NOT NULL,
    -- As the platform shows it. Proves nothing.
    name       TEXT NOT NULL,
    -- Lower case.
    login      TEXT NOT NULL,
    -- Milliseconds.
    created_at INTEGER NOT NULL,
    UNIQUE (platform, team, account)
);
CREATE INDEX idx_chat_links_login ON chat_links (login);

-- A code a signed-in person sends from the account they want to link, then the account that sent it, which the person
-- still has to confirm in neo.
CREATE TABLE chat_codes (
    id         TEXT PRIMARY KEY,
    -- SHA-256 of the code.
    hash       TEXT NOT NULL UNIQUE,
    login      TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    platform   TEXT,
    team       TEXT,
    account    TEXT,
    name       TEXT
);
CREATE INDEX idx_chat_codes_login ON chat_codes (login);

CREATE TABLE chat_threads (
    platform   TEXT NOT NULL,
    team       TEXT NOT NULL,
    channel    TEXT NOT NULL,
    thread     TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    PRIMARY KEY (platform, team, channel, thread)
);
CREATE INDEX idx_chat_threads_session ON chat_threads (session_id);

CREATE TABLE chat_events (
    platform    TEXT NOT NULL,
    event_id    TEXT NOT NULL,
    -- Where the answer goes (JSON).
    place       TEXT NOT NULL,
    -- 0: received, not answered yet.
    done        INTEGER NOT NULL DEFAULT 0,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (platform, event_id)
);
CREATE INDEX idx_chat_events_received ON chat_events (received_at);
