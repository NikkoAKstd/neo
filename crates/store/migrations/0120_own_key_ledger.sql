-- What each person paid with their own model key (#167): their budgets of the shared key leave it out.
CREATE TABLE own_key_ledger (
    day       TEXT    NOT NULL,
    login     TEXT    NOT NULL,
    model     TEXT    NOT NULL,
    input     INTEGER NOT NULL DEFAULT 0,
    output    INTEGER NOT NULL DEFAULT 0,
    cost_nusd INTEGER NOT NULL DEFAULT 0,
    cached    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, login, model)
);
