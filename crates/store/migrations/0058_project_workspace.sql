-- Project workspace: a project can reference a shared workspace (by name).
-- When set, sessions in this project use that workspace instead of their profile's.
ALTER TABLE projects ADD COLUMN workspace TEXT;
-- No FK to shared_workspaces because it may not exist yet; validated on use.
