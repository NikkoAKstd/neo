-- Tokens spent per UTC day, profile and model, by the main agent and by its subagents: what the daily
-- budgets (`budget.daily_*`) are checked against. `session_usage` is cumulative per session and says
-- nothing about WHEN the tokens were spent.
CREATE TABLE usage_ledger (
    day     TEXT NOT NULL,
    profile TEXT NOT NULL,
    model   TEXT NOT NULL,
    input   INTEGER NOT NULL DEFAULT 0,
    output  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, profile, model)
);
