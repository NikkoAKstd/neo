-- Dollars réellement facturés (nano-dollars, rapportés par le fournisseur) pour les totaux par session et
-- par login, comme `usage_ledger.cost_nusd` (migration 79) pour le registre du jour.
ALTER TABLE session_usage ADD COLUMN cost_nusd INTEGER NOT NULL DEFAULT 0;
ALTER TABLE user_ledger ADD COLUMN cost_nusd INTEGER NOT NULL DEFAULT 0;
