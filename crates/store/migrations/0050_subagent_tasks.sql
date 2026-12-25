-- Tâches de sous-agents (lot A5.3) : l'état durable d'une tâche déléguée, pour la consulter par
-- identifiant (status / result / wait) et la retrouver après un redémarrage. Au démarrage, toute
-- ligne `running` devient `interrupted` (jamais relancée : choix prudent). `structured` est le JSON
-- validé contre le schéma demandé par le parent (`schema`), NULL sinon.
CREATE TABLE subagent_tasks (
    id            TEXT PRIMARY KEY NOT NULL,
    parent        TEXT NOT NULL,
    delegation_id TEXT NOT NULL,
    task_index    INTEGER NOT NULL,
    goal          TEXT NOT NULL,
    status        TEXT NOT NULL,
    started_at    INTEGER NOT NULL,
    ended_at      INTEGER,
    summary       TEXT NOT NULL DEFAULT '',
    schema        TEXT,
    structured    TEXT,
    structured_error TEXT,
    tool_count    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX subagent_tasks_parent ON subagent_tasks (parent, started_at);
