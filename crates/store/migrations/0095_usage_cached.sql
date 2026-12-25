-- Tokens d'entrée que le fournisseur a relus dans son cache de prompt (compris dans `input`), quand il les
-- rapporte : ce qui dit si le cache sert vraiment.
ALTER TABLE session_usage ADD COLUMN cached INTEGER NOT NULL DEFAULT 0;
ALTER TABLE session_model_usage ADD COLUMN cached INTEGER NOT NULL DEFAULT 0;
