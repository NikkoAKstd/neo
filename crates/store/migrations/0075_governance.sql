-- Gouvernance (mode `enterprise`, mais aussi utile en `personal`) : journal d'audit chaîné, annuaire des
-- logins vus, propriétaire d'une session et consommation par login.

-- Journal d'audit : `hash` = SHA-256(prev_hash || ligne canonique) ; une ligne modifiée ou supprimée casse
-- la chaîne (vérifiée par `GET /api/audit/verify`).
CREATE TABLE audit_log (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    at        INTEGER NOT NULL,           -- millisecondes
    actor     TEXT NOT NULL,              -- login, `agent:<session>` ou `system`
    action    TEXT NOT NULL,              -- `auth.login`, `config.write`, `approval.decide`...
    target    TEXT NOT NULL DEFAULT '',
    outcome   TEXT NOT NULL DEFAULT 'ok', -- `ok`, `denied`, `error`
    detail    TEXT NOT NULL DEFAULT '{}', -- JSON, jamais de secret ni de contenu de message
    prev_hash TEXT NOT NULL,
    hash      TEXT NOT NULL
);
CREATE INDEX idx_audit_at ON audit_log (at);
CREATE INDEX idx_audit_actor ON audit_log (actor, at);

-- Les logins vus par le serveur : groupes (de l'IdP), première et dernière visite, désactivation.
CREATE TABLE users (
    login      TEXT PRIMARY KEY NOT NULL COLLATE NOCASE,
    groups     TEXT NOT NULL DEFAULT '[]',
    first_seen INTEGER NOT NULL,
    last_seen  INTEGER NOT NULL,
    disabled   INTEGER NOT NULL DEFAULT 0
);

-- Le login qui a créé une session (NULL : avant ce lot, ou créée par le serveur : cron, Kanban, Iris).
ALTER TABLE sessions ADD COLUMN owner TEXT;
CREATE INDEX idx_sessions_owner ON sessions (owner);

-- Jetons dépensés par jour UTC, login et modèle (plafonds `enterprise.user_daily_*`).
CREATE TABLE user_ledger (
    day    TEXT NOT NULL,
    login  TEXT NOT NULL COLLATE NOCASE,
    model  TEXT NOT NULL,
    input  INTEGER NOT NULL DEFAULT 0,
    output INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, login, model)
);
