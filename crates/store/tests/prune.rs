//! `prune_tool_results`: the model reads a short line, the person keeps the whole result.

use neo_core::context::is_pruned;
use neo_core::SessionRepo;
use neo_store::{NewMessage, NewSession, Role, Store};

fn msg(role: Role, content: &str, call: Option<&str>) -> NewMessage {
    NewMessage {
        role,
        content: content.into(),
        tool_calls_json: None,
        tool_call_id: call.map(str::to_owned),
        interrupted: false,
        display_kind: None,
    }
}

#[tokio::test]
async fn the_model_reads_less_and_the_person_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("t.db")).unwrap();
    let rec = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    for m in [
        msg(Role::User, "question", None),
        msg(Role::Tool, "first result", Some("a")),
        msg(Role::Tool, "second result", Some("b")),
    ] {
        store.append_message(&rec.id, m).await.unwrap();
    }
    store
        .record_session_usage(&rec.id, 100, 10, 0, 3)
        .await
        .unwrap();
    // A message of the person is never touched, a row twice counts once, an unknown one is ignored.
    let repo: &dyn SessionRepo = &store;
    assert_eq!(repo.prune_results(&rec.id.0, &[0, 1, 9]).await.unwrap(), 1);
    assert_eq!(repo.prune_results(&rec.id.0, &[1]).await.unwrap(), 0);

    let read = |rows: Vec<neo_core::HistoryMessage>| {
        rows.into_iter().map(|m| m.content).collect::<Vec<_>>()
    };
    let seen = read(repo.history(&rec.id.0).await.unwrap());
    assert_eq!(
        (seen[0].as_str(), seen[2].as_str()),
        ("question", "second result")
    );
    assert!(
        is_pruned(&seen[1]) && seen[1].contains("12 characters"),
        "{}",
        seen[1]
    );
    // Always the same text: another one would lose the provider's cache at every call.
    assert_eq!(read(repo.history(&rec.id.0).await.unwrap()), seen);
    let shown = store.load_messages(&rec.id).await.unwrap();
    assert_eq!(shown[1].content, "first result");
    // The provider's last count was made on the longer conversation.
    assert_eq!(
        store.session_usage(&rec.id).await.unwrap().anchor_rows,
        None
    );

    // A copy of the conversation is read like the original.
    let copy = store.branch_session(&rec.id, None, None).await.unwrap();
    assert_eq!(read(repo.history(&copy.id.0).await.unwrap()), seen);
}

#[tokio::test]
async fn what_a_subagent_spends_is_its_parents() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("t.db")).unwrap();
    let rec = store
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
        .record_session_usage(&rec.id, 100, 10, 0, 3)
        .await
        .unwrap();
    let spent = neo_store::Spent {
        input: 500,
        output: 20,
        cached: 300,
        cost_nusd: 7,
    };
    store
        .record_subagent_usage(&rec.id, "small", 4, spent)
        .await
        .unwrap();
    let u = store.session_usage(&rec.id).await.unwrap();
    assert_eq!((u.input, u.output, u.cached, u.calls), (600, 30, 300, 5));
    // Its reading is not in the parent's context.
    assert_eq!((u.last_prompt, u.anchor_rows), (100, Some(3)));
    let by_model = store.session_models_usage(&rec.id).await.unwrap();
    assert_eq!(by_model.len(), 2);
    let small = &by_model.iter().find(|(m, _)| m == "small").unwrap().1;
    assert_eq!((small.input, small.cached), (500, 300));
}
