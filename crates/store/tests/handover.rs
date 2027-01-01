//! Handing over the work of someone who leaves (#183).

use neo_store::{NewArtifact, NewSession, Store};

#[tokio::test]
async fn conversations_and_artifacts_move_together() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    let store = Store::open(&path).unwrap();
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
    store
        .session_assign_task(&session, "Alice", false)
        .await
        .unwrap();
    let artifact = NewArtifact {
        profile: "default".into(),
        owner: Some("alice".into()),
        session_id: Some(session.0.clone()),
        title: "Report".into(),
        kind: "markdown".into(),
        language: String::new(),
        content: "x".into(),
    };
    store.artifact_create(artifact).await.unwrap();

    assert_eq!(store.work_transfer("alice", "bob").await.unwrap(), (1, 1));
    assert_eq!(
        store.session_owner(&session).await.unwrap().as_deref(),
        Some("bob")
    );
    let export = store.export_user("bob").await.unwrap();
    assert_eq!(export["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(store.work_transfer("alice", "bob").await.unwrap(), (0, 0));
}
