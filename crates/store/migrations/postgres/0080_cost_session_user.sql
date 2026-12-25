-- Dollars réellement facturés (nano-dollars, rapportés par le fournisseur) par session et par login.
ALTER TABLE session_usage ADD COLUMN cost_nusd BIGINT NOT NULL DEFAULT 0;
ALTER TABLE user_ledger ADD COLUMN cost_nusd BIGINT NOT NULL DEFAULT 0;
