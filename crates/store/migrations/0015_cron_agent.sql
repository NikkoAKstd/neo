-- Provenance of a scheduled job (lot A2 : outil `cronjob_manage` de l'agent).
-- `created_by` : `user` (REST, l'app : tous les jobs d'avant) ou `agent` (créé par l'outil d'une
-- session) ; `created_by_session` : id stocké de la session de l'agent qui l'a créé, sans clé
-- étrangère (la session peut être supprimée ; le job reste).
ALTER TABLE cron_jobs ADD COLUMN created_by TEXT NOT NULL DEFAULT 'user';
ALTER TABLE cron_jobs ADD COLUMN created_by_session TEXT;
