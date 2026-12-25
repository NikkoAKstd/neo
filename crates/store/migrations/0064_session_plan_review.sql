-- Sessions that ask for the plan to be validated before the agent runs it (a row = on). Set from the
-- client (`config.set plan_review`); off by default: a plan the agent writes is validated outright.
CREATE TABLE session_plan_review (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE
);
