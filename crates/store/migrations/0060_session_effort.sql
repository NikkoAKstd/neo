-- Reasoning effort chosen for a session (absent: the provider's default). Set from the client
-- (`config.set reasoning_effort`), sent to the provider with every request of the session.
CREATE TABLE session_effort (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    effort     TEXT NOT NULL
);
