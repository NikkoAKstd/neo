-- Sessions whose fan-out is on (a row = on): the agent may spread work over many sub-agents (`fan_out`). Set from the
-- client (`config.set fan_out`), off by default.
CREATE TABLE session_fan_out (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE
);
