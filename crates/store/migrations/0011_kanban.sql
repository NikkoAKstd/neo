-- Kanban (the app's « Tasks » board): boards, tasks, parent/child links, comments, events, runs.
-- Times are Unix SECONDS (the app reads `created_at` & co. as integers of seconds).
CREATE TABLE kanban_boards (
    slug                   TEXT PRIMARY KEY NOT NULL,
    name                   TEXT NOT NULL,
    description            TEXT NOT NULL DEFAULT '',
    icon                   TEXT,
    color                  TEXT,
    archived               INTEGER NOT NULL DEFAULT 0,
    default_workdir        TEXT,
    default_workspace_kind TEXT,
    project_id             TEXT,
    created_at             INTEGER NOT NULL
);
INSERT INTO kanban_boards (slug, name, created_at) VALUES ('default', 'Default', CAST(strftime('%s','now') AS INTEGER));

-- current_board, orchestrator_profile, default_assignee, auto_decompose, auto_promote_children
CREATE TABLE kanban_settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);

CREATE TABLE kanban_tasks (
    id                    TEXT PRIMARY KEY NOT NULL,
    board                 TEXT NOT NULL REFERENCES kanban_boards(slug),
    title                 TEXT NOT NULL,
    body                  TEXT,
    status                TEXT NOT NULL,
    assignee              TEXT,
    priority              INTEGER NOT NULL DEFAULT 0,
    tenant                TEXT,
    created_by            TEXT,
    created_at            INTEGER NOT NULL,
    updated_at            INTEGER NOT NULL,
    started_at            INTEGER,
    completed_at          INTEGER,
    result                TEXT,
    latest_summary        TEXT,
    block_reason          TEXT,
    model_override        TEXT,
    provider_override     TEXT,
    reasoning_effort      TEXT,
    workspace_kind        TEXT,
    workspace_path        TEXT,
    branch_name           TEXT,
    idempotency_key       TEXT,
    max_runtime_seconds   INTEGER,
    consecutive_failures  INTEGER NOT NULL DEFAULT 0,
    last_failure_error    TEXT,
    worker_session        TEXT,
    last_heartbeat_at     INTEGER
);
CREATE INDEX idx_kanban_tasks_board_status ON kanban_tasks(board, status);
CREATE UNIQUE INDEX idx_kanban_tasks_idem ON kanban_tasks(board, idempotency_key) WHERE idempotency_key IS NOT NULL;

CREATE TABLE kanban_links (
    parent_id TEXT NOT NULL REFERENCES kanban_tasks(id) ON DELETE CASCADE,
    child_id  TEXT NOT NULL REFERENCES kanban_tasks(id) ON DELETE CASCADE,
    PRIMARY KEY (parent_id, child_id)
);
CREATE INDEX idx_kanban_links_child ON kanban_links(child_id);

CREATE TABLE kanban_comments (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id    TEXT NOT NULL REFERENCES kanban_tasks(id) ON DELETE CASCADE,
    author     TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_kanban_comments_task ON kanban_comments(task_id);

-- Kept after a task is deleted (a `deleted` event is the last word on it).
CREATE TABLE kanban_events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    board      TEXT NOT NULL,
    task_id    TEXT,
    kind       TEXT NOT NULL,
    payload    TEXT,
    created_at INTEGER NOT NULL,
    run_id     INTEGER
);
CREATE INDEX idx_kanban_events_board ON kanban_events(board, id);
CREATE INDEX idx_kanban_events_task ON kanban_events(task_id);

CREATE TABLE kanban_runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id    TEXT NOT NULL REFERENCES kanban_tasks(id) ON DELETE CASCADE,
    profile    TEXT,
    status     TEXT NOT NULL,
    outcome    TEXT,
    summary    TEXT,
    error      TEXT,
    session_id TEXT,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
);
CREATE INDEX idx_kanban_runs_task ON kanban_runs(task_id);
