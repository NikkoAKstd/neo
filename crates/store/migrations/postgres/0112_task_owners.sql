-- On whose behalf a task works (mode `enterprise`). `owner` NULL: a task of the team, which uses the identity of the
-- server. `results`: who may read what it produces (`owner` or `team`). `pending_owner`: the person a task is being
-- handed over to, until they accept.
ALTER TABLE cron_jobs ADD COLUMN owner TEXT;
ALTER TABLE cron_jobs ADD COLUMN results TEXT NOT NULL DEFAULT 'team';
ALTER TABLE cron_jobs ADD COLUMN pending_owner TEXT;
ALTER TABLE kanban_tasks ADD COLUMN owner TEXT;
ALTER TABLE kanban_tasks ADD COLUMN results TEXT NOT NULL DEFAULT 'team';
ALTER TABLE kanban_tasks ADD COLUMN pending_owner TEXT;
-- A conversation that works for one person and that the whole team may read (never write).
ALTER TABLE sessions ADD COLUMN team_read BIGINT NOT NULL DEFAULT 0;
