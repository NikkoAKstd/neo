//! Erasing a person leaves no table with their login, and their export holds what is erased.

use neo_store::Store;
use rusqlite::Connection;

/// Every column that may hold the login of a person, and why an erasure may leave it. A new one fails the test
/// below: handle it in `purge_user` (and in the export), then add it here.
const KNOWN: &[(&str, &str)] = &[
    ("sessions", "owner"),
    ("auth_tokens", "login"),
    ("cron_jobs", "created_by"),
    ("cron_jobs", "owner"),
    ("cron_jobs", "pending_owner"),
    ("cron_hooks", "created_by"),
    ("kanban_tasks", "created_by"),
    ("kanban_tasks", "owner"),
    ("kanban_tasks", "pending_owner"),
    ("kanban_comments", "author"),
    ("kanban_attachments", "uploaded_by"),
    ("room_events", "actor_json"),
    ("users", "login"),
    ("user_ledger", "login"),
    ("own_key_ledger", "login"),
    ("scim_group_members", "login"),
    ("artifacts", "owner"),
    ("artifact_versions", "author"),
    ("artifact_folders", "owner"),
    ("code_issue_watches", "login"),
    ("session_shares", "login"),
    ("approval_rules", "owner"),
    ("interviews", "login"),
    ("message_ratings", "login"),
    ("session_handover", "from_login"),
    ("artifact_handover", "from_login"),
    ("welcome_seen", "login"),
    ("skill_lifecycle_events", "actor"),
    ("api_keys", "owner"),
    ("chat_links", "login"),
    ("chat_codes", "login"),
    // Kept: the audit log (traceability).
    ("audit_log", "actor"),
    // Not a person of neo: a profile, the author of a pull request on the forge, fields of the rooms.
    ("shared_workspaces", "owner"),
    ("code_reviews", "author"),
    ("artifacts", "editable_by"),
    ("rooms", "authority_gateway_id"),
    ("rooms", "authority_epoch"),
    ("room_events", "authority_epoch"),
    ("agent_runs", "user_row_id"),
];

/// Both tests read and write the SQLite file itself. The same SQL runs on PostgreSQL in the governance tests.
fn on_postgres() -> bool {
    std::env::var_os("NEO_TEST_POSTGRES_URL").is_some()
}

#[test]
fn every_column_that_may_name_a_person_is_known() {
    if on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    drop(Store::open(&path).unwrap());
    let db = Connection::open(&path).unwrap();
    let mut stmt = db
        .prepare(
            "SELECT m.name, p.name FROM sqlite_master m JOIN pragma_table_info(m.name) p \
             WHERE m.type = 'table'",
        )
        .unwrap();
    let columns: Vec<(String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let may_name = |c: &str| {
        [
            "owner",
            "login",
            "user",
            "author",
            "actor",
            "email",
            "person",
            "recipient",
        ]
        .iter()
        .any(|w| c.contains(w))
            || c.ends_with("_by")
    };
    let missing: Vec<_> = columns
        .iter()
        .filter(|(_, c)| may_name(c))
        .filter(|(t, c)| !KNOWN.contains(&(t.as_str(), c.as_str())))
        .collect();
    assert!(
        missing.is_empty(),
        "not handled by the erasure: {missing:?}"
    );
}

#[tokio::test]
async fn erasing_removes_or_anonymizes_and_the_export_holds_it() {
    if on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    let store = Store::open(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO auth_tokens (hash, kind, family_id, login, issued_at, expires_at)
             VALUES (printf('%064d', 1), 'access', 'f', 'Ann@ex.com', 1, 2);
         INSERT INTO artifacts (id, owner, title, kind, created_at, updated_at)
             VALUES ('a1', 'ann@ex.com', 'Report', 'markdown', 1, 1);
         INSERT INTO artifact_versions (artifact_id, version, content, author, created_at)
             VALUES ('a1', 1, 'the text', 'ann@ex.com', 1);
         INSERT INTO artifacts (id, owner, title, kind, created_at, updated_at)
             VALUES ('a2', 'bob@ex.com', 'Plan', 'markdown', 1, 1);
         INSERT INTO artifact_versions (artifact_id, version, content, author, created_at)
             VALUES ('a2', 1, 'x', 'ann@ex.com', 1);
         INSERT INTO user_ledger (day, login, model, input, output)
             VALUES ('2027-01-01', 'ann@ex.com', 'm', 5, 7);",
    )
    .unwrap();

    let export = store.export_user("ann@ex.com").await.unwrap();
    assert_eq!(export["artifacts"][0]["content"], "the text", "{export}");
    assert_eq!(export["usage"][0]["output"], "7", "{export}");

    store.purge_user("ann@ex.com").await.unwrap();
    for (table, column) in KNOWN.iter().filter(|(t, _)| *t != "audit_log") {
        let left: i64 = db
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM {table} WHERE LOWER(CAST({column} AS TEXT)) LIKE '%ann@ex.com%'"
                ),
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "{table}.{column}");
    }
    let others: i64 = db
        .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(others, 1);
}
