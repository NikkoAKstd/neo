-- Journal d'usage des skills (lot A3, auto-curation étape 1). Une ligne par chargement d'un skill
-- dans un tour : `loaded` = le modèle a lu le SKILL.md (outil skill_view), `used` = le skill a été
-- injecté dans le tour par une commande slash. `outcome` vaut `pending` jusqu'à la fin du tour,
-- puis `success` (tour terminé) ou `failure` (tour en erreur). Aucun contenu de skill, aucun texte
-- de message : seulement des noms, des dates et des compteurs.
CREATE TABLE skill_usage (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    skill      TEXT NOT NULL,
    profile    TEXT NOT NULL DEFAULT 'default',
    session_id TEXT NOT NULL DEFAULT '',
    kind       TEXT NOT NULL CHECK (kind IN ('loaded', 'used')),
    outcome    TEXT NOT NULL DEFAULT 'pending' CHECK (outcome IN ('pending', 'success', 'failure')),
    at         INTEGER NOT NULL
);
CREATE INDEX skill_usage_skill ON skill_usage (skill, at);
CREATE INDEX skill_usage_session ON skill_usage (session_id, outcome);
