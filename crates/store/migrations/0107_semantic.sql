-- Search by meaning in the documents (`semantic`, off by default). Everything here can be computed again.
CREATE TABLE semantic_docs (
    -- What the daemon calls the document: a hash of where it is, its size and its times. It says nothing by itself.
    identity TEXT PRIMARY KEY,
    -- Hash of the place: the workspace and the name in it. A changed document takes the row of the former one.
    place    TEXT NOT NULL UNIQUE,
    -- Provider, model and prefix of the vectors.
    model    TEXT NOT NULL,
    dims     INTEGER NOT NULL,
    -- 8 bytes per passage (the beginning of the SHA-256 of its text), then `dims` signed bytes per passage.
    ids      BLOB NOT NULL,
    vectors  BLOB NOT NULL,
    -- Milliseconds: last time a listing of a folder had it.
    seen_at  INTEGER NOT NULL
);
CREATE INDEX idx_semantic_docs_seen ON semantic_docs (seen_at);

-- The folders searched, so that the index goes on after a restart and follows what changes in them.
CREATE TABLE semantic_folders (
    -- The conversation (or the project) through which it was searched: its rights are the ones used.
    session  TEXT NOT NULL,
    path     TEXT NOT NULL,
    -- The folders of the host it could read then (JSON), NULL: all those offered.
    grants   TEXT,
    used_at  INTEGER NOT NULL,
    PRIMARY KEY (session, path)
);

CREATE TABLE semantic_state (
    id     INTEGER PRIMARY KEY CHECK (id = 1),
    paused INTEGER NOT NULL
);
