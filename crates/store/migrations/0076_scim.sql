-- Provisionnement SCIM 2.0 : identifiant SCIM des logins, groupes de l'IdP et leurs membres.
ALTER TABLE users ADD COLUMN scim_id TEXT;
ALTER TABLE users ADD COLUMN external_id TEXT;
ALTER TABLE users ADD COLUMN display_name TEXT;
ALTER TABLE users ADD COLUMN provisioned INTEGER NOT NULL DEFAULT 0;
CREATE UNIQUE INDEX users_scim_id ON users(scim_id) WHERE scim_id IS NOT NULL;

CREATE TABLE scim_groups (
    id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    external_id TEXT,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL
);

CREATE TABLE scim_group_members (
    group_id TEXT NOT NULL REFERENCES scim_groups(id) ON DELETE CASCADE,
    login TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY (group_id, login)
);
CREATE INDEX scim_group_members_login ON scim_group_members(login);
