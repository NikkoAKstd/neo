-- Échéance et étiquettes d'une tâche Kanban (table à part : les tâches existantes n'en ont pas).
CREATE TABLE kanban_task_meta (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES kanban_tasks(id) ON DELETE CASCADE,
    due     INTEGER,
    labels  TEXT NOT NULL DEFAULT '[]'
);
