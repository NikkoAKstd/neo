//! A login is the same whatever its case, on SQLite as on PostgreSQL.

use neo_store::{NewSession, Store};

#[tokio::test]
async fn export_and_erasure_find_the_conversations_of_a_login_written_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let id = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "s".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap()
        .id;
    store
        .session_assign_task(&id, "Alice@Example.com", false)
        .await
        .unwrap();
    let export = store.export_user("alice@example.com").await.unwrap();
    assert_eq!(export["sessions"].as_array().map(Vec::len), Some(1));
    assert_eq!(store.purge_user("ALICE@example.com").await.unwrap(), 1);
}
