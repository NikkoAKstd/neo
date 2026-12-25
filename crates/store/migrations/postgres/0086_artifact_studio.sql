-- Studio : qui peut modifier un artefact (`owner` : son propriétaire et les administrateurs ; `anyone` : tous
-- ceux qui le voient, hors lecteurs), version écrite par le Studio (fusionnée avec la précédente tant qu'elle
-- est récente) et aperçu PNG (base64) de la version, pour l'agent qui ne sait pas lire un diagramme.
ALTER TABLE artifacts ADD COLUMN editable_by TEXT NOT NULL DEFAULT 'owner';
ALTER TABLE artifact_versions ADD COLUMN studio INTEGER NOT NULL DEFAULT 0;
ALTER TABLE artifact_versions ADD COLUMN preview TEXT NOT NULL DEFAULT '';
