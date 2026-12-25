//! Shared workspaces: one owner, invited members `ro` or `rw`, calls routed to `s_<name>`.
//! The tool daemon is a fake that records `(workspace key, tool, args)`.
#![cfg(unix)]

mod support;

use neo_tools::wire::Limits;
use serde_json::{json, Value};
use support::*;

async fn session_in(c: &mut Client, id: i64, profile: &str) -> (String, String) {
    let r = call(
        c,
        id,
        "session.create",
        json!({"cols": 96, "source": "desktop", "profile": profile}),
    )
    .await;
    (
        r["result"]["session_id"].as_str().unwrap().to_owned(),
        r["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    )
}

async fn list_dir(c: &mut Client, id: i64, rt: &str, profile: &str) {
    call(
        c,
        id,
        "complete.path",
        json!({"word": "src/", "session_id": rt, "profile": profile}),
    )
    .await;
}

async fn ws(c: &mut Client, id: i64, method: &str, params: Value) -> Value {
    call(c, id, method, params).await
}

fn last_key(srv: &Srv) -> String {
    srv.daemon
        .execs()
        .pop()
        .expect("a call reached the daemon")
        .0
}

async fn raw_call(srv: &Srv, session: &str, tool: &str) -> Result<String, String> {
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    srv.state
        .sessions
        .tools
        .as_ref()
        .unwrap()
        .exec(
            session,
            "t1",
            tool,
            json!({"path": "a.txt", "content": "x", "command": "ls"}),
            Limits {
                timeout_s: 5,
                max_output: 4096,
            },
            tx,
        )
        .await
        .map(|o| o.content)
        .map_err(|e| e.to_string())
}

#[tokio::test]
async fn a_shared_workspace_is_served_to_its_members_by_mode_and_to_nobody_else() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    call(&mut c, 1, "profiles.create", json!({"name": "writer"})).await;
    call(&mut c, 2, "profiles.create", json!({"name": "stranger"})).await;
    let (own_rt, own) = session_in(&mut c, 3, "default").await;
    let (w_rt, w) = session_in(&mut c, 4, "writer").await;
    let (s_rt, s) = session_in(&mut c, 5, "stranger").await;

    // Everyone starts in its own profile's workspace.
    list_dir(&mut c, 6, &own_rt, "default").await;
    assert_eq!(last_key(&srv), "p_default");
    list_dir(&mut c, 7, &w_rt, "writer").await;
    assert_eq!(last_key(&srv), "p_writer");

    // The default profile owns `docs`, invites `writer` read-only; `stranger` is not in it.
    let r = ws(
        &mut c,
        8,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "docs"}),
    )
    .await;
    assert_eq!(r["result"]["role"], "owner", "{r}");
    let r = ws(
        &mut c,
        9,
        "workspaces.shared.invite",
        json!({"profile": "default", "name": "docs", "member": "writer", "mode": "ro"}),
    )
    .await;
    assert_eq!(
        r["result"]["members"],
        json!([{"profile": "writer", "mode": "ro"}]),
        "{r}"
    );
    // Only the owner invites.
    let r = ws(
        &mut c,
        10,
        "workspaces.shared.invite",
        json!({"profile": "writer", "name": "docs", "member": "stranger", "mode": "rw"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4072, "{r}");

    let r = ws(
        &mut c,
        11,
        "session.workspace.use",
        json!({"session_id": w_rt, "name": "docs"}),
    )
    .await;
    assert_eq!(r["result"]["role"], "ro", "{r}");
    let r = ws(
        &mut c,
        12,
        "session.workspace.use",
        json!({"session_id": s_rt, "name": "docs"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4072, "a stranger cannot use it: {r}");

    // The member's calls go to the shared workspace; reading works, writing and commands do not.
    list_dir(&mut c, 13, &w_rt, "writer").await;
    assert_eq!(last_key(&srv), "s_docs");
    assert!(raw_call(&srv, &w, "read_file").await.is_ok());
    for tool in ["write_file", "shell_exec", "execute_code", "process"] {
        let e = raw_call(&srv, &w, tool).await.unwrap_err();
        assert!(e.contains("read-only"), "{tool}: {e}");
    }
    // Upgraded to `rw`: it writes.
    ws(
        &mut c,
        14,
        "workspaces.shared.invite",
        json!({"profile": "default", "name": "docs", "member": "writer", "mode": "rw"}),
    )
    .await;
    assert!(raw_call(&srv, &w, "write_file").await.is_ok());
    assert_eq!(last_key(&srv), "s_docs");
    // The other sessions did not move.
    assert!(raw_call(&srv, &own, "write_file").await.is_ok());
    assert_eq!(last_key(&srv), "p_default");
    assert!(raw_call(&srv, &s, "write_file").await.is_ok());
    assert_eq!(last_key(&srv), "p_stranger");

    // Excluded: back to its own workspace at once, and writing there is fine.
    ws(
        &mut c,
        15,
        "workspaces.shared.kick",
        json!({"profile": "default", "name": "docs", "member": "writer"}),
    )
    .await;
    assert!(raw_call(&srv, &w, "write_file").await.is_ok());
    assert_eq!(last_key(&srv), "p_writer");
    // The list shows what each profile belongs to.
    let r = ws(
        &mut c,
        16,
        "workspaces.shared.list",
        json!({"profile": "writer"}),
    )
    .await;
    assert_eq!(r["result"]["workspaces"], json!([]), "{r}");
    let r = ws(
        &mut c,
        17,
        "workspaces.shared.list",
        json!({"profile": "default"}),
    )
    .await;
    assert_eq!(r["result"]["workspaces"][0]["name"], "docs", "{r}");
    // Deleted: the owner's session is back to its own workspace too.
    ws(
        &mut c,
        18,
        "session.workspace.use",
        json!({"session_id": own_rt, "name": "docs"}),
    )
    .await;
    assert!(raw_call(&srv, &own, "write_file").await.is_ok());
    assert_eq!(last_key(&srv), "s_docs");
    ws(
        &mut c,
        19,
        "workspaces.shared.delete",
        json!({"profile": "default", "name": "docs"}),
    )
    .await;
    assert!(raw_call(&srv, &own, "write_file").await.is_ok());
    assert_eq!(last_key(&srv), "p_default");
}

#[tokio::test]
async fn unknown_profiles_and_bad_names_are_refused() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = ws(
        &mut c,
        1,
        "workspaces.shared.create",
        json!({"profile": "ghost", "name": "docs"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4071, "{r}");
    let r = ws(
        &mut c,
        2,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "../x"}),
    )
    .await;
    assert!(r["error"].is_object(), "{r}");
    ws(
        &mut c,
        3,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "docs"}),
    )
    .await;
    let r = ws(
        &mut c,
        4,
        "workspaces.shared.invite",
        json!({"profile": "default", "name": "docs", "member": "ghost", "mode": "ro"}),
    )
    .await;
    assert_eq!(r["error"]["code"], 4071, "{r}");
    let r = ws(
        &mut c,
        5,
        "workspaces.shared.invite",
        json!({"profile": "default", "name": "docs", "member": "default", "mode": "maybe"}),
    )
    .await;
    assert!(r["error"].is_object(), "{r}");
}
