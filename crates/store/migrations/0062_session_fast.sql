-- Sessions in the fast mode (a row = on). Set from the client (`config.set fast`); the model's
-- `fast_tier` (config.yaml) decides what is sent to the provider, and nothing is when it has none.
CREATE TABLE session_fast (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE
);
