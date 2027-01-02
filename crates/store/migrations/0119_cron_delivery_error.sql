-- Why the result of the last run of a task did not reach where it goes (#176).
ALTER TABLE cron_jobs ADD COLUMN delivery_error TEXT;
