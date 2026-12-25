-- Résultat d'outil que le modèle ne relit plus (`compression.prune_tool_results`) : la conversation affichée
-- garde le texte entier.
ALTER TABLE messages ADD COLUMN pruned INTEGER NOT NULL DEFAULT 0;
