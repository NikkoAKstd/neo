-- Where each piece of traced work comes from: one row per segment (a turn, a workflow, a Matrix run, a sub-agent, a
-- job handed over for later), written BEFORE it starts, so that a stop in the middle leaves a mark. Identifiers, times
-- and outcomes only: never a message, a goal, an argument or a result. Sampled and pruned like `trace_spans`.
CREATE TABLE trace_segments (
    trace_id       TEXT NOT NULL,
    span_id        TEXT NOT NULL,
    -- The durable id of the work (run, workflow, Matrix run, sub-agent, `cron:<job>`, `kanban:<task>`): it stays the
    -- same when the work is taken up again under another trace.
    work_id        TEXT NOT NULL,
    session_id     TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    kind           TEXT NOT NULL,
    -- The first work of the chain this one belongs to.
    flow           TEXT NOT NULL,
    -- Why it started: message, queued, resume, report, schedule...
    cause          TEXT NOT NULL,
    -- 'none', 'linked', 'missing' (there was earlier work, nothing is known of its trace), 'expired'.
    origin         TEXT NOT NULL,
    origin_session TEXT,
    origin_trace   TEXT,
    origin_span    TEXT,
    -- Microseconds since the Unix epoch. No end: at work, or cut short (its end is not known).
    start_us       INTEGER NOT NULL,
    end_us         INTEGER,
    -- 'running', 'ok', 'error', 'cancelled', 'interrupted'.
    status         TEXT NOT NULL,
    -- The start of neo it ran in, and its lock when that is not the server (see `run-owners`).
    instance       TEXT NOT NULL,
    process        TEXT,
    PRIMARY KEY (trace_id, span_id, work_id)
);
CREATE INDEX idx_trace_segments_session ON trace_segments (session_id, start_us);
CREATE INDEX idx_trace_segments_work ON trace_segments (work_id, start_us);
CREATE INDEX idx_trace_segments_flow ON trace_segments (flow);
CREATE INDEX idx_trace_segments_start ON trace_segments (start_us);
