-- Iris : l'assistant unique qui pilote Hermes (voir docs/oracle.md).
-- `iris_state` : petits documents JSON par clé (réglages, conversation courante, notes, dates du brief et de la
-- passe de nuit). `iris_work` : le tableau du travail confié à des sessions, une ligne par travail.
CREATE TABLE iris_state (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE iris_work (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id  TEXT NOT NULL,
    title       TEXT NOT NULL,
    project     TEXT,
    -- running | waiting | answered | failed | taken_over | done
    status      TEXT NOT NULL DEFAULT 'running',
    -- 1 : la session a été ouverte par Iris (rangée aux archives à la clôture) ; 0 : une session reprise.
    created     INTEGER NOT NULL DEFAULT 1,
    rounds      INTEGER NOT NULL DEFAULT 1,
    report      TEXT,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL,
    closed_at   INTEGER
);
CREATE INDEX iris_work_session ON iris_work (session_id, closed_at);
CREATE INDEX iris_work_open ON iris_work (closed_at, updated_at);
