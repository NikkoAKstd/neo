//! Tables `fan_out_runs` and `fan_out_agents`: what a restarted server finds.

use neo_store::{FanOutAgentRow, NewSession, SessionId, Store};

fn agent(phase: i64, idx: i64, state: &str) -> FanOutAgentRow {
    FanOutAgentRow {
        phase,
        idx,
        state: state.into(),
    }
}

async fn session(s: &Store) -> SessionId {
    s.create_session(NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    })
    .await
    .unwrap()
    .id
}

#[tokio::test]
async fn a_run_is_found_as_last_saved_and_leaves_with_its_session() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("h.db")).unwrap();
    let (a, b) = (session(&s).await, session(&s).await);
    s.fan_out_save("r1", &a, "v1".into()).await.unwrap();
    s.fan_out_save("r2", &b, "x".into()).await.unwrap();
    s.fan_out_save_agents(
        "r1",
        vec![agent(1, 0, "c"), agent(0, 1, "b"), agent(0, 0, "a")],
    )
    .await
    .unwrap();
    s.fan_out_save_agents("r1", vec![agent(0, 1, "b2")])
        .await
        .unwrap();
    s.fan_out_save("r1", &a, "v2".into()).await.unwrap();
    // Unknown run: nothing, and no error.
    s.fan_out_save_agents("gone", vec![agent(0, 0, "a")])
        .await
        .unwrap();

    let mut rows = s.fan_out_unfinished().await.unwrap();
    rows.sort_by(|x, y| x.id.cmp(&y.id));
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[0].session.clone(), rows[0].state.as_str()),
        (a.clone(), "v2")
    );
    assert!(rows[0].updated_at > 0);
    assert_eq!(
        rows[0].agents,
        [agent(0, 0, "a"), agent(0, 1, "b2"), agent(1, 0, "c")]
    );

    s.delete_session(&a).await.unwrap();
    s.fan_out_delete("r2").await.unwrap();
    assert!(s.fan_out_unfinished().await.unwrap().is_empty());
}
