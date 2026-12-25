-- Profil d'un job planifié (cron par profil) : ses runs s'ouvrent dans CE profil (persona, modèle,
-- droits, outils MCP, identifiants). `default` : tous les jobs d'avant.
ALTER TABLE cron_jobs ADD COLUMN profile TEXT NOT NULL DEFAULT 'default';
