//! RPC `projects.*` et `session.workspace.move` : formes lues par `MessageNormalizer.normalizeProject(s)`
//! de hermes-conduit, et appartenance d'une session à un projet par son `cwd`.

mod support;

use serde_json::{json, Value};
use support::*;

fn ok(r: &Value) -> &Value {
    assert!(r.get("error").is_none(), "{r}");
    &r["result"]
}

fn err_code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error: {r}"))
}

async fn chat_in(c: &mut Client, id: i64, cwd: Option<&str>) -> String {
    let mut p = json!({"cols": 96, "source": "desktop"});
    if let Some(cwd) = cwd {
        p["cwd"] = json!(cwd);
    }
    let r = call(c, id, "session.create", p).await;
    ok(&r)["stored_session_id"].as_str().unwrap().to_owned()
}

fn project<'a>(tree: &'a Value, id: &str) -> &'a Value {
    tree["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
        .unwrap_or_else(|| panic!("{id} not in {tree}"))
}

#[tokio::test]
async fn an_empty_server_has_only_home() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "projects.tree", json!({"preview_limit": 3})).await;
    let rows = ok(&r)["projects"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["isNoProject"], true);
    assert_eq!(rows[0]["session_count"], 0);
}

#[tokio::test]
async fn a_project_is_created_listed_renamed_and_deleted() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "App", "folders": ["/work/app/", "/work/lib"], "primary_path": "/work/app", "use": true}),
    )
    .await;
    let created = ok(&r)["project"].clone();
    let id = created["id"].as_str().unwrap().to_owned();
    // `p_<hex>`: without that prefix the app treats the project as auto and refuses rename/delete
    assert!(id.starts_with("p_"), "{id}");
    assert_eq!(created["isAuto"], false);
    assert_eq!(created["path"], "/work/app");
    assert_eq!(
        created["folders"],
        json!([{"path": "/work/app"}, {"path": "/work/lib"}])
    );
    assert!(created["label"].is_string());

    let tree = call(&mut c, 2, "projects.tree", json!({})).await;
    assert_eq!(project(ok(&tree), &id)["name"], "App");

    let r = call(
        &mut c,
        3,
        "projects.update",
        json!({"id": id, "name": "Application"}),
    )
    .await;
    assert_eq!(ok(&r)["project"]["name"], "Application");
    let tree = call(&mut c, 4, "projects.tree", json!({})).await;
    assert_eq!(project(ok(&tree), &id)["label"], "Application");

    let r = call(&mut c, 5, "projects.delete", json!({"id": id})).await;
    ok(&r);
    let tree = call(&mut c, 6, "projects.tree", json!({})).await;
    assert_eq!(ok(&tree)["projects"].as_array().unwrap().len(), 1);
    // deleting twice: not found
    let r = call(&mut c, 7, "projects.delete", json!({"id": id})).await;
    assert_eq!(err_code(&r), 4084);
}

#[tokio::test]
async fn the_tree_says_which_folders_the_tools_can_reach_only_when_asked() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "App", "folders": ["/work/app"]}),
    )
    .await;
    let id = ok(&r)["project"]["id"].as_str().unwrap().to_owned();
    let plain = call(&mut c, 2, "projects.tree", json!({})).await;
    assert!(project(ok(&plain), &id).get("folder_roots").is_none());
    // No root is declared here: the folder is a label, no tool can open it.
    let checked = call(&mut c, 3, "projects.tree", json!({"check_folders": true})).await;
    assert_eq!(
        project(ok(&checked), &id)["folder_roots"],
        json!({"/work/app": null})
    );
}

#[tokio::test]
async fn bad_projects_are_refused() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    for params in [
        json!({"name": "  ", "folders": []}),
        json!({"name": "x", "folders": ["relative"]}),
        json!({"name": "x", "folders": ["/a/../b"]}),
        json!({"name": "x", "folders": ["/a"], "primary_path": "/elsewhere"}),
        json!({"name": "x", "folders": "/a"}),
    ] {
        let r = call(&mut c, 1, "projects.create", params.clone()).await;
        assert_eq!(err_code(&r), -32602, "{params}: {r}");
    }
}

#[tokio::test]
async fn sessions_follow_their_working_folder() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "App", "folders": ["/work/app"]}),
    )
    .await;
    let pid = ok(&r)["project"]["id"].as_str().unwrap().to_owned();
    let inside = chat_in(&mut c, 2, Some("/work/app/src")).await;
    let _sibling = chat_in(&mut c, 3, Some("/work/app2")).await;
    let _plain = chat_in(&mut c, 4, None).await;

    let tree = call(&mut c, 5, "projects.tree", json!({"preview_limit": 3})).await;
    let tree = ok(&tree);
    let p = project(tree, &pid);
    assert_eq!(p["session_count"], 1);
    assert_eq!(p["preview_sessions"][0]["id"], inside.as_str());
    // `/work/app2` is not inside `/work/app`: it, and the plain chat, are Home's
    assert_eq!(project(tree, "home")["session_count"], 2);

    let r = call(
        &mut c,
        6,
        "projects.project_sessions",
        json!({"project_id": pid}),
    )
    .await;
    let detail = &ok(&r)["project"];
    assert_eq!(detail["id"], pid.as_str());
    let group = &detail["repos"][0]["groups"][0];
    assert_eq!(group["path"], "/work/app/src");
    assert_eq!(group["sessions"][0]["id"], inside.as_str());

    let r = call(
        &mut c,
        7,
        "projects.project_sessions",
        json!({"project_id": "nope"}),
    )
    .await;
    assert_eq!(err_code(&r), 4084);
}

#[tokio::test]
async fn moving_a_session_re_homes_it_and_announces_the_change() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "App", "folders": ["/work/app"]}),
    )
    .await;
    let pid = ok(&r)["project"]["id"].as_str().unwrap().to_owned();
    let chat = chat_in(&mut c, 2, None).await;

    let (r, frames) = call_frames(
        &mut c,
        3,
        "session.workspace.move",
        json!({"session_key": chat, "cwd": "/work/app/"}),
    )
    .await;
    assert_eq!(ok(&r)["cwd"], "/work/app");
    let mut seen = frames;
    seen.extend(frames_within(&mut c, std::time::Duration::from_millis(200)).await);
    assert!(
        seen.iter().any(|f| is_event(f, "projects.changed")),
        "{seen:?}"
    );

    let tree = call(&mut c, 4, "projects.tree", json!({})).await;
    assert_eq!(project(ok(&tree), &pid)["session_count"], 1);
    assert_eq!(project(ok(&tree), "home")["session_count"], 0);

    let r = call(
        &mut c,
        5,
        "session.workspace.move",
        json!({"session_key": "missing", "cwd": "/x"}),
    )
    .await;
    assert!(r.get("error").is_some());
    let r = call(
        &mut c,
        6,
        "session.workspace.move",
        json!({"session_key": chat, "cwd": "rel"}),
    )
    .await;
    assert_eq!(err_code(&r), -32602);
}

#[tokio::test]
async fn projects_are_per_profile() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "Mine", "folders": []}),
    )
    .await;
    let pid = ok(&r)["project"]["id"].as_str().unwrap().to_owned();
    let r = call(&mut c, 2, "projects.tree", json!({"profile": "ghost"})).await;
    assert!(r.get("error").is_some(), "unknown profile: {r}");
    let r = call(
        &mut c,
        3,
        "projects.update",
        json!({"id": pid, "name": "Renamed", "profile": "default"}),
    )
    .await;
    assert_eq!(ok(&r)["project"]["name"], "Renamed");
}

#[tokio::test]
async fn a_session_info_names_its_project_and_workspace_not_an_id() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"name": "App", "folders": ["/work/app"]}),
    )
    .await;
    let pid = ok(&r)["project"]["id"].as_str().unwrap().to_owned();

    // Created inside the project's folder: its info carries the project's name.
    let r = call(
        &mut c,
        2,
        "session.create",
        json!({"cols": 96, "source": "web", "cwd": "/work/app/src"}),
    )
    .await;
    let info = &ok(&r)["info"];
    assert_eq!(info["project"]["id"], pid);
    assert_eq!(info["project"]["name"], "App");
    assert_eq!(info["workspace"], json!({"name": "App", "kind": "project"}));

    // No folder: no project, the profile's own space (named, never the session id).
    let r = call(
        &mut c,
        3,
        "session.create",
        json!({"cols": 96, "source": "web"}),
    )
    .await;
    let info = &ok(&r)["info"];
    assert!(info["project"].is_null(), "{info}");
    assert_eq!(info["workspace"]["kind"], "profile");
    assert_eq!(info["profile_name"], info["workspace"]["name"]);
}

#[tokio::test]
async fn a_project_workspace_is_validated_returned_and_detachable() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "profiles.create", json!({"name": "coder"})).await;
    assert!(r["error"].is_null(), "{r}");
    let r = call(
        &mut c,
        2,
        "projects.create",
        json!({"name": "P", "folders": ["/work/p"]}),
    )
    .await;
    let pid = ok(&r)["project"]["id"].as_str().unwrap().to_owned();
    // Unknown workspace: refused.
    let r = call(
        &mut c,
        3,
        "projects.update",
        json!({"id": pid, "workspace": "ghost"}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    // A workspace owned by another profile: refused.
    call(
        &mut c,
        4,
        "workspaces.shared.create",
        json!({"profile": "coder", "name": "theirs"}),
    )
    .await;
    let r = call(
        &mut c,
        5,
        "projects.update",
        json!({"id": pid, "workspace": "theirs"}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");
    // Its own: attached and returned by update and tree.
    call(
        &mut c,
        6,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "mine"}),
    )
    .await;
    let r = call(
        &mut c,
        7,
        "projects.update",
        json!({"id": pid, "workspace": "mine"}),
    )
    .await;
    assert_eq!(ok(&r)["project"]["workspace"], "mine");
    let r = call(&mut c, 8, "projects.tree", json!({})).await;
    assert_eq!(project(ok(&r), &pid)["workspace"], "mine");
    // An empty name detaches it (it keeps its host folder).
    let r = call(
        &mut c,
        9,
        "projects.update",
        json!({"id": pid, "workspace": ""}),
    )
    .await;
    assert!(ok(&r)["project"]["workspace"].is_null(), "{r}");
    // A managed project (no host folder) IS its workspace: it cannot be detached.
    let r = call(
        &mut c,
        10,
        "projects.create",
        json!({"name": "Managed", "folders": [], "workspace": "mine"}),
    )
    .await;
    let mid = ok(&r)["project"]["id"].as_str().unwrap().to_owned();
    let r = call(
        &mut c,
        11,
        "projects.update",
        json!({"id": mid, "workspace": ""}),
    )
    .await;
    assert!(
        r["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("cannot be detached")),
        "{r}"
    );
}
