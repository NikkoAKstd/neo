-- Dossiers d'artefacts (un seul niveau, par profil et propriétaire) et rattachement d'un artefact à un
-- projet. Supprimer un dossier ou un projet détache ses artefacts ; ils ne sont jamais supprimés.
CREATE TABLE artifact_folders (
    id          TEXT PRIMARY KEY NOT NULL,
    profile     TEXT NOT NULL DEFAULT 'default',
    owner       TEXT,
    name        TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);
CREATE INDEX artifact_folders_profile ON artifact_folders (profile, name);
ALTER TABLE artifacts ADD COLUMN folder_id TEXT REFERENCES artifact_folders(id) ON DELETE SET NULL;
ALTER TABLE artifacts ADD COLUMN project_id TEXT REFERENCES projects(id) ON DELETE SET NULL;
CREATE INDEX artifacts_folder ON artifacts (folder_id);
CREATE INDEX artifacts_project ON artifacts (project_id);
