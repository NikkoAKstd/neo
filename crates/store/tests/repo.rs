use neo_core::{NewHistoryMessage, RepoError, SessionRepo};
use neo_store::{NewSession, Store};

#[tokio::test]
async fn store_implements_session_repo_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    let repo: &dyn SessionRepo = &store;
    let id = s.id.0.as_str();

    let snap = repo.session(id).await.unwrap();
    assert_eq!(
        (
            snap.id.as_str(),
            snap.model.as_str(),
            snap.system_prompt.as_str()
        ),
        (id, "m", "sys")
    );

    for (role, content, interrupted) in [("user", "hi", false), ("assistant", "par", true)] {
        repo.append(
            id,
            NewHistoryMessage {
                role: role.into(),
                content: content.into(),
                interrupted,
                display_kind: None,
                tool_calls_json: None,
                tool_call_id: None,
            },
        )
        .await
        .unwrap();
    }
    let h = repo.history(id).await.unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!((h[0].role.as_str(), h[0].interrupted), ("user", false));
    assert_eq!(
        (h[1].role.as_str(), h[1].content.as_str(), h[1].interrupted),
        ("assistant", "par", true)
    );

    // Error mapping.
    let bad = NewHistoryMessage {
        role: "wizard".into(),
        content: "x".into(),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    };
    assert!(matches!(
        repo.append(id, bad).await,
        Err(RepoError::Other(_))
    ));
    assert_eq!(repo.session("nope").await.unwrap_err(), RepoError::NotFound);
    assert_eq!(repo.history("nope").await.unwrap_err(), RepoError::NotFound);
    let huge = NewHistoryMessage {
        role: "user".into(),
        content: "a".repeat(neo_store::MAX_MESSAGE_BYTES + 1),
        interrupted: false,
        display_kind: None,
        tool_calls_json: None,
        tool_call_id: None,
    };
    assert_eq!(
        repo.append(id, huge).await.unwrap_err(),
        RepoError::TooLarge
    );
}

#[tokio::test]
async fn history_returns_hidden_rows_with_display_kind() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    let repo: &dyn SessionRepo = &store;
    for (content, kind) in [("shown", None), ("secret", Some("hidden"))] {
        repo.append(
            &s.id.0,
            NewHistoryMessage {
                role: "user".into(),
                content: content.into(),
                interrupted: false,
                display_kind: kind.map(str::to_owned),
                tool_calls_json: None,
                tool_call_id: None,
            },
        )
        .await
        .unwrap();
    }
    let h = repo.history(&s.id.0).await.unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].display_kind, None);
    assert_eq!(h[1].content, "secret");
    assert_eq!(h[1].display_kind.as_deref(), Some("hidden"));
}

#[tokio::test]
async fn tool_fields_round_trip_through_the_repo() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    let repo: &dyn SessionRepo = &store;
    let id = s.id.0.as_str();
    repo.append(
        id,
        NewHistoryMessage {
            role: "assistant".into(),
            content: String::new(),
            interrupted: false,
            display_kind: None,
            tool_calls_json: Some(r#"[{"id":"c1"}]"#.into()),
            tool_call_id: None,
        },
    )
    .await
    .unwrap();
    repo.append(
        id,
        NewHistoryMessage {
            role: "tool".into(),
            content: "ok".into(),
            interrupted: false,
            display_kind: None,
            tool_calls_json: None,
            tool_call_id: Some("c1".into()),
        },
    )
    .await
    .unwrap();
    let h = repo.history(id).await.unwrap();
    assert_eq!(h[0].tool_calls_json.as_deref(), Some(r#"[{"id":"c1"}]"#));
    assert_eq!(h[1].tool_call_id.as_deref(), Some("c1"));
    assert_eq!(h[1].role, "tool");
}
