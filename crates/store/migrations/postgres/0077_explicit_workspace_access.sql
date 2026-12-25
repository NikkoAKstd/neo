-- Explicit workspace access (docs/archive/conception/specs/2026-12-13-projets-espaces-salons-design.md, § 2.2).
-- Until now, sharing a project attached to a shared workspace silently gave `rw` on that workspace
-- (`Store::shared_role` via `project_shares`). That access is now an ordinary invitation, visible and
-- revocable in one place. To remove nobody's access, every grant the old rule produced becomes a
-- `shared_members` row in `rw`. An existing invitation wins (`DO NOTHING`: a `ro` member stays `ro`).
--
-- Profiles named in a share: one row each. A share with everyone (`*`): the profiles the database knows
-- (they own or use sessions, projects or workspaces) — profiles live on disk, not in a table, so a profile
-- that never left a trace is not covered; the owner can invite it.
INSERT INTO shared_members (workspace, profile, mode)
SELECT DISTINCT p.workspace, s.profile, 'rw'
FROM projects p
JOIN shared_workspaces w ON w.name = p.workspace AND w.owner = p.profile
JOIN project_shares s ON s.project_id = p.id
WHERE s.profile <> '*' AND s.profile <> w.owner
ON CONFLICT (workspace, profile) DO NOTHING;

INSERT INTO shared_members (workspace, profile, mode)
SELECT DISTINCT p.workspace, k.profile, 'rw'
FROM projects p
JOIN shared_workspaces w ON w.name = p.workspace AND w.owner = p.profile
JOIN project_shares s ON s.project_id = p.id AND s.profile = '*'
JOIN (
    SELECT profile FROM sessions
    UNION SELECT profile FROM projects
    UNION SELECT profile FROM shared_members
    UNION SELECT owner FROM shared_workspaces
) k ON k.profile <> w.owner
WHERE k.profile IS NOT NULL
ON CONFLICT (workspace, profile) DO NOTHING;
