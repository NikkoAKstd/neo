-- Shared workspaces (docs/archive/workspaces.md, lot 3). A shared workspace has ONE owner profile,
-- whose tool daemon holds its files; the owner invites and excludes other profiles, read-only
-- (`ro`) or read-write (`rw`). The owner is not a row of `shared_members`.
CREATE TABLE shared_workspaces (
    name       TEXT PRIMARY KEY,
    owner      TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_shared_workspaces_owner ON shared_workspaces(owner);

CREATE TABLE shared_members (
    workspace TEXT NOT NULL REFERENCES shared_workspaces(name) ON DELETE CASCADE,
    profile   TEXT NOT NULL,
    mode      TEXT NOT NULL CHECK (mode IN ('ro', 'rw')),
    PRIMARY KEY (workspace, profile)
);
CREATE INDEX idx_shared_members_profile ON shared_members(profile);

-- The shared workspace a session works in (absent: the session's own profile workspace).
CREATE TABLE session_workspace (
    session_id TEXT PRIMARY KEY,
    workspace  TEXT NOT NULL REFERENCES shared_workspaces(name) ON DELETE CASCADE
);
