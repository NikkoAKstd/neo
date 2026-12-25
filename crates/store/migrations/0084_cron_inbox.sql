-- Boîte de réception des tâches planifiées : une exécution terminée reste « non lue » tant que
-- `seen_at` est NULL. Les exécutions antérieures sont tenues pour lues.
ALTER TABLE cron_runs ADD COLUMN seen_at INTEGER;
UPDATE cron_runs SET seen_at = started_at;
