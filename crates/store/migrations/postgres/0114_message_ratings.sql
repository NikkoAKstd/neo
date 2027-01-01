-- What a person thought of an answer: one rating per person and per answer. It leaves with its conversation;
-- `message_id` is not a foreign key, so that it stays when the conversation is compacted.
CREATE TABLE message_ratings (
    message_id BIGINT NOT NULL,
    login      TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    good       BIGINT NOT NULL,
    reason     TEXT,
    comment    TEXT,
    agent      TEXT NOT NULL,
    model      TEXT NOT NULL,
    updated_at BIGINT NOT NULL,
    PRIMARY KEY (message_id, login)
);
CREATE INDEX idx_message_ratings_session ON message_ratings (session_id);
