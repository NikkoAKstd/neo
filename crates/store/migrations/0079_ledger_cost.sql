-- Dollars réellement facturés, en nano-dollars, quand le fournisseur les rapporte (OpenRouter : `usage.cost`).
-- Sans eux, le coût se déduisait des seuls jetons × tarif de la table, qui ignore les remises de cache.
ALTER TABLE usage_ledger ADD COLUMN cost_nusd INTEGER NOT NULL DEFAULT 0;
