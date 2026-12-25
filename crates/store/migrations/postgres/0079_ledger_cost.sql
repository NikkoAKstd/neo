-- Dollars réellement facturés, en nano-dollars, quand le fournisseur les rapporte (OpenRouter : `usage.cost`).
ALTER TABLE usage_ledger ADD COLUMN cost_nusd BIGINT NOT NULL DEFAULT 0;
