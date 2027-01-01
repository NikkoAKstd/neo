//! Rating the answers of an agent (#160).

use neo_store::{NewMessage, NewSession, Rating, Role, Store};

#[tokio::test]
async fn one_rating_per_person_and_answer_and_only_for_final_answers() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let session = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap()
        .id;
    let say = |role, content: &str, calls: Option<&str>| NewMessage {
        role,
        content: content.into(),
        tool_calls_json: calls.map(str::to_owned),
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    };
    let question = store
        .append_message(&session, say(Role::User, "why?", None))
        .await
        .unwrap()
        .id;
    let step = store
        .append_message(&session, say(Role::Assistant, "let me look", Some("[{}]")))
        .await
        .unwrap()
        .id;
    let answer = store
        .append_message(&session, say(Role::Assistant, "because", None))
        .await
        .unwrap()
        .id;
    let rating = |message_id, good| Rating {
        message_id,
        good,
        reason: Some("wrong".into()),
        comment: Some("  no  ".into()),
    };
    let id = session.0.as_str();
    for not_an_answer in [question, step, answer + 100] {
        assert!(store
            .rating_set(id, "alice", rating(not_an_answer, true))
            .await
            .is_err());
    }
    store
        .rating_set(id, "alice", rating(answer, false))
        .await
        .unwrap();
    store
        .rating_set(id, "bob", rating(answer, true))
        .await
        .unwrap();
    let mine = store.ratings_of(id, "alice").await.unwrap();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].comment.as_deref(), Some("no"));
    let totals = store.rating_totals().await.unwrap();
    assert_eq!((totals[0].count, totals[0].good), (2, 1));
    // Exported rows hold neither a name nor a comment, and the day only.
    let rows = store.rating_rows().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|r| r.good).count(), 1);
    assert!(rows.iter().all(|r| r.day > 0 && r.day % 86_400_000 == 0));

    // Changed, then taken back.
    store
        .rating_set(id, "alice", rating(answer, true))
        .await
        .unwrap();
    assert_eq!(store.ratings_of(id, "alice").await.unwrap()[0].reason, None);
    store.rating_remove(id, "alice", answer).await.unwrap();
    assert!(store.ratings_of(id, "alice").await.unwrap().is_empty());

    // The export holds them, the erasure removes them, and they leave with their conversation.
    let export = store.export_user("bob").await.unwrap();
    assert_eq!(export["ratings"].as_array().unwrap().len(), 1);
    store.purge_user("bob").await.unwrap();
    assert!(store.rating_totals().await.unwrap().is_empty());
    store
        .rating_set(id, "alice", rating(answer, true))
        .await
        .unwrap();
    store.delete_session(&session).await.unwrap();
    assert!(store.rating_totals().await.unwrap().is_empty());
}
