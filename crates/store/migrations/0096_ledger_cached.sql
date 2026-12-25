-- Tokens d'entrée relus du cache du fournisseur (compris dans `input`), dans les registres d'où viennent les
-- dollars : ils ont leur propre prix.
ALTER TABLE usage_ledger ADD COLUMN cached INTEGER NOT NULL DEFAULT 0;
ALTER TABLE user_ledger ADD COLUMN cached INTEGER NOT NULL DEFAULT 0;
ALTER TABLE routing_usage ADD COLUMN cached INTEGER NOT NULL DEFAULT 0;
