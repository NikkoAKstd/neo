-- Usage des modèles par session : totaux (lot A1) et dernière requête, qui sert de référence à
-- l'estimation de la taille du contexte. `anchor_rows` NULL : l'historique a changé depuis
-- (compression, changement de modèle), la dernière requête ne le décrit plus.
CREATE TABLE session_usage (
    session_id      TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    input           INTEGER NOT NULL DEFAULT 0,
    output          INTEGER NOT NULL DEFAULT 0,
    calls           INTEGER NOT NULL DEFAULT 0,
    compressions    INTEGER NOT NULL DEFAULT 0,
    last_prompt     INTEGER NOT NULL DEFAULT 0,
    last_completion INTEGER NOT NULL DEFAULT 0,
    anchor_rows     INTEGER
);
