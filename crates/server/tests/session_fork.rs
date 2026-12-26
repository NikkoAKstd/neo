//! `session.branch {workspace: true}` : la copie reçoit ses fichiers, tels qu'ils étaient au dernier
//! message copié (un démon factice répond ; la copie elle-même est testée côté démon,
//! `crates/tools/tests/workspace_fork.rs`).
#![cfg(unix)]

mod support;

use neo_store::{NewMessage, Role, SessionId};
use serde_json::{json, Value};
use support::*;

const REPORT: &str = r#"{"copied":3,"rewound":1,"removed":1,"uncertain":["x.txt"],"uncertain_total":1,"skipped":[],"skipped_total":0,"truncated":false}"#;

async fn seeded(srv: &Srv) -> (Client, String, String) {
    let mut c = connect(srv).await;
    let (rt, stored) = create(&mut c).await;
    for (role, text) in [
        (Role::User, "write a file"),
        (Role::Assistant, "done"),
        (Role::User, "now another"),
        (Role::Assistant, "done too"),
    ] {
        srv.state
            .store
            .append_message(
                &SessionId(stored.clone()),
                NewMessage {
                    role,
                    content: text.into(),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
    }
    (c, rt, stored)
}

fn forks(srv: &Srv) -> Vec<(String, Value)> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|(_, tool, _)| tool == "workspace_fork")
        .map(|(session, _, args)| (session, args))
        .collect()
}

#[tokio::test]
async fn a_branch_with_files_gets_its_own_workspace_as_of_the_cut_message() {
    let srv = start_with(vec![], |_| {}).await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("workspace_fork".into(), (true, REPORT.into()));
    let (mut c, rt, _stored) = seeded(&srv).await;
    let r = call(
        &mut c,
        2,
        "session.branch",
        json!({"session_id": rt, "count": 2, "workspace": true}),
    )
    .await;
    let res = &r["result"];
    let w = &res["workspace"];
    assert_eq!(w["status"], "forked", "{r}");
    assert_eq!(
        (w["copied"].as_u64(), w["rewound"].as_u64()),
        (Some(3), Some(1))
    );
    assert_eq!(w["uncertain"][0], "x.txt");
    let name = w["name"].as_str().unwrap();
    assert!(name.starts_with("fork-"), "{name}");
    // The daemon was asked, from the workspace of the session, to copy into the new shared one,
    // as of the second message.
    let asked = forks(&srv);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].0, "p_default");
    assert_eq!(asked[0].1["to"], format!("s_{name}"));
    assert!(asked[0].1["before"].as_u64().unwrap() > 1_600_000_000);
    // The copy works in it from now on.
    let copy = res["stored_session_id"].as_str().unwrap();
    assert_eq!(
        srv.state
            .store
            .session_workspace(copy)
            .await
            .unwrap()
            .as_deref(),
        Some(name)
    );
    assert!(srv.state.store.get_shared(name).await.unwrap().is_some());
}

#[tokio::test]
async fn a_whole_branch_copies_the_files_as_they_are_now() {
    let srv = start_with(vec![], |_| {}).await;
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("workspace_fork".into(), (true, REPORT.into()));
    let (mut c, rt, _) = seeded(&srv).await;
    let r = call(
        &mut c,
        2,
        "session.branch",
        json!({"session_id": rt, "workspace": true}),
    )
    .await;
    assert_eq!(r["result"]["workspace"]["status"], "forked", "{r}");
    assert!(
        forks(&srv)[0].1.get("before").is_none(),
        "no instant: the state as it is"
    );
}

#[tokio::test]
async fn without_the_flag_nothing_changes() {
    let srv = start_with(vec![], |_| {}).await;
    let (mut c, rt, _) = seeded(&srv).await;
    let r = call(
        &mut c,
        2,
        "session.branch",
        json!({"session_id": rt, "count": 2}),
    )
    .await;
    assert!(r["result"]["workspace"].is_null(), "{r}");
    assert!(forks(&srv).is_empty());
    let copy = r["result"]["stored_session_id"].as_str().unwrap();
    assert_eq!(srv.state.store.session_workspace(copy).await.unwrap(), None);
}

#[tokio::test]
async fn a_failed_copy_keeps_the_history_and_leaves_nothing_behind() {
    let srv = start_with(vec![], |_| {}).await;
    srv.daemon.runner.scripted.lock().unwrap().insert(
        "workspace_fork".into(),
        (false, "workspace quota exceeded".into()),
    );
    let (mut c, rt, _) = seeded(&srv).await;
    let r = call(
        &mut c,
        2,
        "session.branch",
        json!({"session_id": rt, "count": 2, "workspace": true}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["message_count"], 2, "the history is copied anyway: {r}");
    assert_eq!(res["workspace"]["status"], "not_forked");
    assert!(
        res["workspace"]["reason"]
            .as_str()
            .unwrap()
            .contains("quota"),
        "{r}"
    );
    let copy = res["stored_session_id"].as_str().unwrap();
    assert_eq!(srv.state.store.session_workspace(copy).await.unwrap(), None);
    let listed = srv.state.store.list_shared_for("default").await.unwrap();
    assert!(listed.is_empty(), "{listed:?}");
}

#[tokio::test]
async fn a_daemon_that_does_not_know_the_tool_is_an_answer_not_a_crash() {
    // Unscripted: the fake daemon answers `unknown_tool`, as an older daemon would.
    let srv = start_with(vec![], |_| {}).await;
    let (mut c, rt, _) = seeded(&srv).await;
    let r = call(
        &mut c,
        2,
        "session.branch",
        json!({"session_id": rt, "workspace": true}),
    )
    .await;
    assert_eq!(r["result"]["workspace"]["status"], "not_forked", "{r}");
    assert!(
        r["result"]["workspace"]["reason"]
            .as_str()
            .unwrap()
            .contains("unknown_tool"),
        "{r}"
    );
    assert!(srv
        .state
        .store
        .list_shared_for("default")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_copy_that_could_not_be_made_stays_in_the_shared_workspace_of_the_original() {
    let srv = start_with(vec![], |_| {}).await;
    let (mut c, rt, stored) = seeded(&srv).await;
    let store = &srv.state.store;
    store.create_shared("default", "team").await.unwrap();
    store
        .set_session_workspace(&stored, Some("team"))
        .await
        .unwrap();
    // The fake daemon does not know the tool: the files are not copied.
    let r = call(
        &mut c,
        2,
        "session.branch",
        json!({"session_id": rt, "workspace": true}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["workspace"]["status"], "not_forked", "{r}");
    assert_eq!(res["workspace"]["same_files"], true, "{r}");
    let copy = res["stored_session_id"].as_str().unwrap();
    assert_eq!(
        store.session_workspace(copy).await.unwrap().as_deref(),
        Some("team")
    );
}
