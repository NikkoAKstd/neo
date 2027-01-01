-- The queries compare these logins with `COLLATE NOCASE`, which the translation drops because such columns are meant
-- to be CITEXT. They were TEXT: a login written with another case escaped the listing, the export and the erasure.
ALTER TABLE sessions ALTER COLUMN owner TYPE CITEXT;
ALTER TABLE cron_jobs ALTER COLUMN owner TYPE CITEXT;
ALTER TABLE cron_jobs ALTER COLUMN pending_owner TYPE CITEXT;
ALTER TABLE kanban_tasks ALTER COLUMN owner TYPE CITEXT;
ALTER TABLE kanban_tasks ALTER COLUMN pending_owner TYPE CITEXT;
ALTER TABLE session_shares ALTER COLUMN login TYPE CITEXT;
ALTER TABLE audit_log ALTER COLUMN actor TYPE CITEXT;
