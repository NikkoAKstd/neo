//! `Store::truncate_from_rank` : ce que `session.undo` fait au dernier tour.

use neo_store::{NewMessage, NewSession, Role, SessionId, Store};

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn msg(role: Role, content: &str) -> NewMessage {
    NewMessage {
        role,
        content: content.into(),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    }
}

#[tokio::test]
async fn rows_from_the_rank_on_go_and_the_earlier_ones_stay() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    for (role, text) in [
        (Role::User, "one"),
        (Role::Assistant, "first"),
        (Role::User, "two"),
        (Role::Assistant, "second"),
    ] {
        store.append_message(&s.id, msg(role, text)).await.unwrap();
    }
    let rows = store.load_messages(&s.id).await.unwrap();
    let from = rows.iter().find(|m| m.content == "two").unwrap().rank;

    let removed = store.truncate_from_rank(&s.id, from).await.unwrap();
    assert_eq!(removed, 2);
    let left: Vec<String> = store
        .load_messages(&s.id)
        .await
        .unwrap()
        .into_iter()
        .map(|m| m.content)
        .collect();
    assert_eq!(left, ["one", "first"]);
    assert_eq!(store.message_count(&s.id).await.unwrap(), 2);

    // Nothing at or after that rank any more: nothing to remove.
    assert_eq!(store.truncate_from_rank(&s.id, from).await.unwrap(), 0);
    // A new message takes the freed rank.
    store
        .append_message(&s.id, msg(Role::User, "three"))
        .await
        .unwrap();
    assert_eq!(store.message_count(&s.id).await.unwrap(), 3);
}

#[tokio::test]
async fn an_unknown_session_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let r = store.truncate_from_rank(&SessionId("nope".into()), 1).await;
    assert!(
        matches!(r, Err(neo_store::StoreError::NotFound(_))),
        "{r:?}"
    );
}
