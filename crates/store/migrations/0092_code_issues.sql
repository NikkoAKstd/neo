-- Issues GitHub confiées à l'agent : les dépôts surveillés, et ce que chaque issue est devenue.
CREATE TABLE code_issue_watches (
    id             TEXT PRIMARY KEY,
    repo           TEXT NOT NULL UNIQUE,
    label          TEXT NOT NULL,
    profile        TEXT NOT NULL,
    branch         TEXT NOT NULL DEFAULT '',
    environment_id TEXT NOT NULL DEFAULT '',
    -- Son accès à GitHub sert, et les sessions lui appartiennent.
    login          TEXT NOT NULL,
    auto           INTEGER NOT NULL DEFAULT 0,
    -- 0 : pas d'adresse pour le webhook. Le secret se déduit de `hooks.key`, de l'id et de ce nombre.
    generation     INTEGER NOT NULL DEFAULT 0,
    error          TEXT NOT NULL DEFAULT '',
    checked_at     INTEGER NOT NULL DEFAULT 0,
    created_at     INTEGER NOT NULL
);
CREATE TABLE code_issues (
    repo       TEXT NOT NULL,
    number     INTEGER NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    -- La pose de l'étiquette qui a compté : la reposer est une nouvelle demande.
    event      INTEGER NOT NULL DEFAULT 0,
    -- `updated_at` de GitHub au dernier passage : une issue qui n'a pas bougé n'est pas relue.
    seen       TEXT NOT NULL DEFAULT '',
    labeler    TEXT NOT NULL DEFAULT '',
    state      TEXT NOT NULL,
    session_id TEXT,
    started_at INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (repo, number)
);
CREATE INDEX idx_code_issues_session ON code_issues (session_id);
