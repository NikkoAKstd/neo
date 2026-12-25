-- The shared workspace a scheduled job works in (its runs' tools act on its files, for a profile that is
-- its owner or a member); NULL: the profile's own workspace. No `tools.roots` involved.
ALTER TABLE cron_job_options ADD COLUMN workspace TEXT;
