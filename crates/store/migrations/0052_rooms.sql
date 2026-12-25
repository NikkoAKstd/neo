-- Group Chat rooms (hermex): a room, its append-only event log, and the tombstones of disbanded
-- room ids (a disbanded id is reserved for good, even after its rows are pruned).
CREATE TABLE rooms (
    room_id              TEXT PRIMARY KEY,
    name                 TEXT NOT NULL,
    members_json         TEXT NOT NULL,
    authority_gateway_id TEXT NOT NULL,
    authority_epoch      INTEGER NOT NULL DEFAULT 1,
    revision             INTEGER NOT NULL DEFAULT 1,
    -- the sequence number the next event takes: the log's latest `seq` is `next_seq - 1`
    next_seq             INTEGER NOT NULL DEFAULT 1,
    created_at           INTEGER NOT NULL,
    updated_at           INTEGER NOT NULL,
    disbanded_at         INTEGER
);
CREATE INDEX idx_rooms_updated ON rooms(updated_at DESC, room_id);

CREATE TABLE room_events (
    room_id         TEXT NOT NULL REFERENCES rooms(room_id) ON DELETE CASCADE,
    seq             INTEGER NOT NULL,
    event_id        TEXT NOT NULL,
    kind            TEXT NOT NULL,
    actor_json      TEXT NOT NULL,
    authority_epoch INTEGER NOT NULL,
    payload_json    TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    PRIMARY KEY (room_id, seq),
    UNIQUE (room_id, event_id)
);

CREATE TABLE retired_rooms (
    room_id    TEXT PRIMARY KEY,
    retired_at INTEGER NOT NULL
);
