-- The background sub-agents whose result the conversation has not received yet: a server that starts delivers what
-- the former one left (`subagent_tasks` holds the results themselves).
CREATE TABLE subagent_owed (
    task_id TEXT PRIMARY KEY,
    parent  TEXT NOT NULL
);
