//! Handing over the work of someone who leaves (#183).

use neo_store::{NewArtifact, NewSession, Store, Work};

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
    let artifact = store.artifact_create(artifact).await.unwrap().id;

    // One part to one colleague, the other to another.
    let (conversations, files) = (Some(Work::Conversations), Some(Work::Artifacts));
    assert_eq!(
        store
            .work_transfer("alice", "bob", conversations)
            .await
            .unwrap(),
        (1, 0)
    );
    assert_eq!(
        store.work_transfer("alice", "carol", files).await.unwrap(),
        (0, 1)
    );
    assert_eq!(
        store.work_transfer("carol", "bob", None).await.unwrap(),
        (0, 1)
    );
    assert_eq!(
        store.session_owner(&session).await.unwrap().as_deref(),
        Some("bob")
    );
    // The conversation says where it came from, until that person is erased.
    assert_eq!(
        store
            .session_handed_from(&session.0)
            .await
            .unwrap()
            .as_deref(),
        Some("alice")
    );
    // So does the artifact: from its latest handover.
    assert_eq!(
        store
            .artifact_handed_from(&artifact)
            .await
            .unwrap()
            .as_deref(),
        Some("carol")
    );
    store.purge_user("alice").await.unwrap();
    assert_eq!(store.session_handed_from(&session.0).await.unwrap(), None);
    let export = store.export_user("bob").await.unwrap();
    assert_eq!(export["artifacts"].as_array().unwrap().len(), 1);
    assert_eq!(
        store.work_transfer("alice", "bob", None).await.unwrap(),
        (0, 0)
    );
}
