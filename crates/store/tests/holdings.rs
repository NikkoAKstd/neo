//! What an administrator sees of a person before they leave.

use neo_store::{NewSession, Store};

#[tokio::test]
async fn holdings_count_what_a_login_has_whatever_its_case() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let session = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    store
        .session_claim(&session.id, "Ann@example.com")
        .await
        .unwrap();
    let held = store.holdings("ann@example.com").await.unwrap();
    assert_eq!(
        (held.sessions, held.artifacts, held.shared_links),
        (1, 0, 0)
    );
    assert_eq!((held.scheduled_tasks, held.kanban_tasks), (0, 0));
    assert_eq!((held.api_keys, held.chat_accounts), (0, 0));
    assert_eq!(
        store.holdings("bob@example.com").await.unwrap(),
        Default::default()
    );
}
