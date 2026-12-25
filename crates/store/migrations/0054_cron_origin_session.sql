-- Conversation a cron job reports back to (`deliver = 'origin'` writes the result into it,
-- `deliver = 'new'` opens a new conversation in the same folder). No foreign key: the session
-- may be deleted later, and the delivery then falls back to `local`.
ALTER TABLE cron_jobs ADD COLUMN origin_session TEXT;
UPDATE cron_jobs SET origin_session = created_by_session WHERE created_by_session IS NOT NULL;
