-- Politique effective gelée avec la session (lot P5 : droits par profil). NULL : la session date
-- d'avant P5 (ou n'a pas été créée par une voie qui la gèle) ; le serveur la résout alors depuis
-- son profil, et échoue fermé si c'est impossible.
ALTER TABLE sessions ADD COLUMN policy_json TEXT;
