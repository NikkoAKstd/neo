-- Auto-curation des skills (lot A3, étapes 2 et 3) : propositions du curateur (le diff complet
-- est stocké pour la carte d'approbation) et journal des cycles. Une proposition ne change
-- rien tant qu'un humain ne l'a pas approuvée ; `base_hash` est l'empreinte du skill au moment
-- de la proposition (une proposition périmée est refusée à l'application).
CREATE TABLE skill_proposals (
    id           TEXT PRIMARY KEY NOT NULL,
    created_at   INTEGER NOT NULL,
    cycle_id     TEXT NOT NULL,
    kind         TEXT NOT NULL CHECK (kind IN ('patch', 'consolidate', 'archive')),
    skill        TEXT NOT NULL,
    other_skills TEXT NOT NULL DEFAULT '[]',
    title        TEXT NOT NULL,
    rationale    TEXT NOT NULL,
    base_hash    TEXT NOT NULL,
    payload      TEXT NOT NULL,
    diff         TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending'
                 CHECK (status IN ('pending', 'applied', 'rejected', 'expired', 'failed')),
    decided_at   INTEGER,
    backup_id    TEXT,
    note         TEXT NOT NULL DEFAULT ''
);
CREATE INDEX skill_proposals_status ON skill_proposals (status, created_at);

CREATE TABLE curator_runs (
    id          TEXT PRIMARY KEY NOT NULL,
    started_at  INTEGER NOT NULL,
    finished_at INTEGER,
    status      TEXT NOT NULL CHECK (status IN ('running', 'done', 'failed', 'skipped')),
    reviewed    INTEGER NOT NULL DEFAULT 0,
    proposed    INTEGER NOT NULL DEFAULT 0,
    error       TEXT NOT NULL DEFAULT ''
);
