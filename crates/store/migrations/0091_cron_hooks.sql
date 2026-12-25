-- Webhooks entrants : l'adresse d'une tâche récurrente et ce qui y est arrivé. Le secret n'est pas ici : il se
-- déduit de la clé `hooks.key` du dossier de données, de l'id et de `generation` (renouveler = +1).
CREATE TABLE cron_hooks (
    id         TEXT PRIMARY KEY,
    job_id     TEXT NOT NULL UNIQUE REFERENCES cron_jobs (id) ON DELETE CASCADE,
    generation INTEGER NOT NULL DEFAULT 1,
    created_by TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
-- Le corps est effacé dès qu'une exécution l'a pris : la conversation de cette exécution le garde.
CREATE TABLE cron_hook_deliveries (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id      TEXT NOT NULL REFERENCES cron_jobs (id) ON DELETE CASCADE,
    delivery    TEXT,
    event       TEXT NOT NULL DEFAULT '',
    body        TEXT NOT NULL DEFAULT '',
    received_at INTEGER NOT NULL,
    taken_at    INTEGER
);
CREATE INDEX idx_cron_hook_deliveries_job ON cron_hook_deliveries (job_id, id);
CREATE UNIQUE INDEX idx_cron_hook_deliveries_key ON cron_hook_deliveries (job_id, delivery)
    WHERE delivery IS NOT NULL;
