-- What a person keeps accepting on approval cards, and the rules they made of it ("stop asking for this").
CREATE TABLE approval_rules (
    id         TEXT PRIMARY KEY,
    owner      TEXT NOT NULL,
    profile    TEXT NOT NULL,
    -- Where the command runs, as the card says it.
    place      TEXT NOT NULL,
    -- The command, or its beginning followed by an ellipsis (`neo_core::approval::learn`).
    command    TEXT NOT NULL,
    -- Times it was accepted; starts again after a refusal.
    accepted   BIGINT NOT NULL,
    updated_at BIGINT NOT NULL,
    -- Milliseconds: when the person made it a rule; NULL, only counted.
    rule_at    BIGINT,
    -- Times the rule stood in for a card.
    used       BIGINT NOT NULL DEFAULT 0,
    used_at    BIGINT,
    UNIQUE (owner, profile, place, command)
);
