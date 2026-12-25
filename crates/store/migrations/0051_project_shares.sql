-- Project sharing between profiles. A project belongs to one profile (its owner, `projects.profile`);
-- a row here lets another profile SEE it and open its own sessions in its folders. `profile = '*'`
-- shares it with every profile. Only the owner changes, shares or deletes the project; sessions and
-- files are never shared, and sharing grants no access to the folders themselves.
CREATE TABLE project_shares (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    profile    TEXT NOT NULL,
    PRIMARY KEY (project_id, profile)
);
CREATE INDEX idx_project_shares_profile ON project_shares(profile);
