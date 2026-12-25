-- Kanban : workers (battement de cœur et métadonnées d'un run) et pièces jointes.
ALTER TABLE kanban_runs ADD COLUMN last_heartbeat_at INTEGER;
ALTER TABLE kanban_runs ADD COLUMN metadata TEXT;

-- Les octets vivent sous <data_dir>/kanban/attachments/<id>/ ; ici seulement leur description.
-- `stored_name` est un nom choisi par le serveur (jamais un chemin du client).
CREATE TABLE kanban_attachments (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id      TEXT NOT NULL REFERENCES kanban_tasks(id) ON DELETE CASCADE,
    filename     TEXT NOT NULL,
    stored_name  TEXT NOT NULL,
    content_type TEXT,
    size         INTEGER NOT NULL,
    uploaded_by  TEXT,
    created_at   INTEGER NOT NULL
);
CREATE INDEX idx_kanban_attachments_task ON kanban_attachments(task_id);
