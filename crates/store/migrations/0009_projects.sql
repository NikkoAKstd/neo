-- Projects (hermes-conduit's `projects.*`): a named set of host folders, per profile.
-- A session belongs to a project when its `cwd` is inside one of the folders; the
-- sessions themselves are never touched by creating, renaming or deleting a project.
CREATE TABLE projects (
    id           TEXT PRIMARY KEY NOT NULL,
    profile      TEXT NOT NULL DEFAULT 'default',
    name         TEXT NOT NULL,
    primary_path TEXT,
    icon         TEXT,
    color        TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);
CREATE INDEX idx_projects_profile ON projects(profile);

CREATE TABLE project_folders (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    rank       INTEGER NOT NULL,
    path       TEXT NOT NULL,
    PRIMARY KEY (project_id, rank)
);
