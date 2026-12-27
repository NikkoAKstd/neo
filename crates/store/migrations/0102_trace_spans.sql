-- Spans of the agent runs, for local inspection (`telemetry.traces`). Names, counts, durations and outcomes only:
-- never a message, an argument or a result. Not the audit log: these are sampled, bounded and pruned.
CREATE TABLE trace_spans (
    trace_id    TEXT NOT NULL,
    span_id     TEXT NOT NULL,
    parent_id   TEXT,
    session_id  TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    name        TEXT NOT NULL,
    -- Microseconds since the Unix epoch.
    start_us    INTEGER NOT NULL,
    duration_us INTEGER NOT NULL,
    status      TEXT NOT NULL,
    -- JSON object of counts and names.
    attrs       TEXT NOT NULL,
    PRIMARY KEY (trace_id, span_id)
);
CREATE INDEX idx_trace_spans_session ON trace_spans (session_id, start_us);
CREATE INDEX idx_trace_spans_start ON trace_spans (start_us);
