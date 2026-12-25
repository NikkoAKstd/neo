-- More options of a cron job (side table of migration 55): the toolsets its runs are restricted
-- to, `continuity` (the run sees the job's own previous output), where a FAILURE notice goes,
-- how late a missed occurrence may still run (`grace_minutes`), and the reason it was paused.
ALTER TABLE cron_job_options ADD COLUMN enabled_toolsets TEXT NOT NULL DEFAULT '[]';
ALTER TABLE cron_job_options ADD COLUMN continuity INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cron_job_options ADD COLUMN failure_deliver TEXT;
ALTER TABLE cron_job_options ADD COLUMN grace_minutes INTEGER;
ALTER TABLE cron_job_options ADD COLUMN paused_reason TEXT;
