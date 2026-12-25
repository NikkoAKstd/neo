-- Historique d'un sous-agent, gardé tant que sa tâche n'a pas abouti, pour le reprendre là où il s'est
-- arrêté (`delegate_task` action `continue`). `seq` 0 : ses réglages (outils, agent) ; 1 et suivants :
-- ses messages, en JSON.
CREATE TABLE subagent_history (
    task_id TEXT NOT NULL,
    seq     INTEGER NOT NULL,
    message TEXT NOT NULL,
    PRIMARY KEY (task_id, seq)
);
