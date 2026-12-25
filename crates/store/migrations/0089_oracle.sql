-- Iris devient Oracle : mêmes tables, nouveau nom. Les réglages, les notes et le tableau du travail sont gardés.
ALTER TABLE iris_state RENAME TO oracle_state;
ALTER TABLE iris_work RENAME TO oracle_work;
DROP INDEX iris_work_session;
DROP INDEX iris_work_open;
CREATE INDEX oracle_work_session ON oracle_work (session_id, closed_at);
CREATE INDEX oracle_work_open ON oracle_work (closed_at, updated_at);
UPDATE sessions SET source = 'oracle' WHERE source = 'iris';
-- Les outils d'une conversation sont figés à son ouverture : ceux de l'ancienne s'appellent `iris_*`. La
-- suivante s'ouvre donc de zéro ; l'ancienne reste dans la base.
DELETE FROM oracle_state WHERE key = 'conversation';
