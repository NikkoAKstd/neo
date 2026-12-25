-- Routage automatique (`routing.auto`) : ce que chaque palier (`simple`, `intermediate`, `complex`) et le
-- routeur (`router`) ont consommé, par jour UTC et profil. Seuls les appels routés y figurent : un modèle
-- de palier utilisé directement n'est compté que dans `usage_ledger`.
CREATE TABLE routing_usage (
    day       TEXT NOT NULL,
    profile   TEXT NOT NULL,
    tier      TEXT NOT NULL,
    model     TEXT NOT NULL,
    input     INTEGER NOT NULL DEFAULT 0,
    output    INTEGER NOT NULL DEFAULT 0,
    calls     INTEGER NOT NULL DEFAULT 0,
    cost_nusd INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, profile, tier, model)
);
