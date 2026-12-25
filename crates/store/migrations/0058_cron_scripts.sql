-- Scripts of a cron job (side table of migrations 55 and 56). `script`, `monitor`: file names in
-- the human-managed folder `cron-scripts` (never paths). `no_agent`: the run is the script alone.
-- `monitor_hash`: hash of the monitor script's last output (an unchanged output skips the run).
ALTER TABLE cron_job_options ADD COLUMN script TEXT;
ALTER TABLE cron_job_options ADD COLUMN no_agent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE cron_job_options ADD COLUMN monitor TEXT;
ALTER TABLE cron_job_options ADD COLUMN monitor_hash TEXT;
