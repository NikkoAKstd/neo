-- Skill activation per profile. A row now has a scope: `profile = ''` is the global override that
-- every existing row becomes (nothing changes for them), a profile name scopes it to that profile.
-- Effective state of a skill for a profile: the profile's own row, else the global row, else the
-- configured default.
CREATE TABLE extension_state_new (
    kind       TEXT NOT NULL CHECK (kind IN ('skill', 'mcp')),
    name       TEXT NOT NULL,
    profile    TEXT NOT NULL DEFAULT '',
    enabled    INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (kind, name, profile)
);
INSERT INTO extension_state_new (kind, name, profile, enabled, updated_at)
    SELECT kind, name, '', enabled, updated_at FROM extension_state;
DROP TABLE extension_state;
ALTER TABLE extension_state_new RENAME TO extension_state;
