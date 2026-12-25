-- Iris devient Oracle : mêmes tables, nouveau nom. Les réglages, les notes et le tableau du travail sont gardés.
ALTER TABLE iris_state RENAME TO oracle_state;
ALTER TABLE iris_work RENAME TO oracle_work;
ALTER INDEX iris_work_session RENAME TO oracle_work_session;
ALTER INDEX iris_work_open RENAME TO oracle_work_open;
UPDATE sessions SET source = 'oracle' WHERE source = 'iris';
-- Les outils d'une conversation sont figés à son ouverture : ceux de l'ancienne s'appellent `iris_*`. La
-- suivante s'ouvre donc de zéro ; l'ancienne reste dans la base.
DELETE FROM oracle_state WHERE key = 'conversation';
