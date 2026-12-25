-- Usage par session ET par modèle qui a servi l'appel : `session_usage` ne connaît que le total, et
-- `sessions.model` que le modèle choisi (avec le routage automatique, `auto`, alors que chaque tour
-- tourne sur le modèle d'un palier, et que le routeur est lui-même un modèle facturé).
CREATE TABLE session_model_usage (
    session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    model      TEXT NOT NULL,
    input      INTEGER NOT NULL DEFAULT 0,
    output     INTEGER NOT NULL DEFAULT 0,
    calls      INTEGER NOT NULL DEFAULT 0,
    cost_nusd  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session_id, model)
);
-- L'historique : tout ce qui est déjà compté l'est sous le modèle actuel de la session (comme avant).
INSERT INTO session_model_usage (session_id, model, input, output, calls, cost_nusd)
SELECT u.session_id, s.model, u.input, u.output, u.calls, u.cost_nusd
FROM session_usage u JOIN sessions s ON s.id = u.session_id
WHERE u.input > 0 OR u.output > 0 OR u.calls > 0;
