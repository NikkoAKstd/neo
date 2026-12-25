-- Artefacts : les livrables autonomes que l'agent produit (document, page HTML, image SVG, code…), gardés
-- hors du fil de la conversation et versionnés. Une ligne par artefact, une ligne par version (contenu entier).
-- La conversation d'origine peut disparaître : l'artefact reste à son profil et à son propriétaire.
CREATE TABLE artifacts (
    id          TEXT PRIMARY KEY NOT NULL,
    profile     TEXT NOT NULL DEFAULT 'default',
    owner       TEXT,
    session_id  TEXT REFERENCES sessions(id) ON DELETE SET NULL,
    title       TEXT NOT NULL,
    kind        TEXT NOT NULL,
    language    TEXT NOT NULL DEFAULT '',
    version     INTEGER NOT NULL DEFAULT 1,
    size        INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    updated_at  INTEGER NOT NULL
);
CREATE INDEX artifacts_profile_updated ON artifacts (profile, updated_at);
CREATE INDEX artifacts_session ON artifacts (session_id);

CREATE TABLE artifact_versions (
    artifact_id TEXT NOT NULL REFERENCES artifacts(id) ON DELETE CASCADE,
    version     INTEGER NOT NULL,
    content     TEXT NOT NULL,
    note        TEXT NOT NULL DEFAULT '',
    author      TEXT NOT NULL DEFAULT 'agent',
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (artifact_id, version)
);
