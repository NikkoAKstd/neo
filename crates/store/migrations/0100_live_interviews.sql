-- Artefacts vivants : d'où viennent les chiffres d'une page (`sources`, JSON), et la dernière réponse de chacune
-- (`data` et `errors`, JSON par nom de source). Rien n'est demandé tant que personne ne regarde la page.
CREATE TABLE artifact_live (
    artifact_id TEXT PRIMARY KEY NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    sources     TEXT NOT NULL,
    every_s     INTEGER NOT NULL,
    data        TEXT NOT NULL DEFAULT '{}',
    errors      TEXT NOT NULL DEFAULT '{}',
    -- Secondes. `tried_at` : dernier essai (0 : aucun), `fresh_at` : dernière réponse sans erreur.
    tried_at    INTEGER NOT NULL DEFAULT 0,
    fresh_at    INTEGER NOT NULL DEFAULT 0
);

-- Interviews : les questions de l'agent à une personne sans compte, par un lien ; une seule réponse par lien.
CREATE TABLE interviews (
    id           TEXT PRIMARY KEY NOT NULL,
    session_id   TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    login        TEXT NOT NULL,
    title        TEXT NOT NULL,
    who          TEXT NOT NULL DEFAULT '',
    intro        TEXT NOT NULL DEFAULT '',
    -- JSON : `[{question, choices, many}]` et, une fois répondu, `[réponse]` dans le même ordre.
    questions    TEXT NOT NULL,
    answers      TEXT,
    -- Secondes.
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    opened_at    INTEGER,
    answered_at  INTEGER,
    -- Quand les réponses sont entrées dans la conversation.
    delivered_at INTEGER
);
CREATE INDEX idx_interviews_session ON interviews (session_id);
