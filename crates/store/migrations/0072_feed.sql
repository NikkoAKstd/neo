-- Journal de notifications : une ligne par événement du serveur (fin d'une tâche planifiée, tâche Kanban, tour en
-- échec, sous-agent terminé…), sans contenu de conversation. Borné par `Store::feed_add` (les 1000 plus récents).
CREATE TABLE feed (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    ts     INTEGER NOT NULL,
    event  TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT '',
    title  TEXT NOT NULL,
    data   TEXT NOT NULL DEFAULT '{}',
    seen   INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX feed_event ON feed (event, id);
