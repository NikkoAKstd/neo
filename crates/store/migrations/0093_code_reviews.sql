-- Sessions de code qui relisent la PR d'une autre personne : la PR, et les commentaires pas encore envoyés.
CREATE TABLE code_reviews (
    session_id TEXT PRIMARY KEY,
    number     INTEGER NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    author     TEXT NOT NULL DEFAULT '',
    -- Le commit relu : les numéros de ligne des commentaires sont les siens.
    head       TEXT NOT NULL,
    summary    TEXT NOT NULL DEFAULT '',
    -- JSON : `[{id, path, old_path, old, new, line, excerpt, body}]`.
    comments   TEXT NOT NULL DEFAULT '[]',
    sent_at    INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
