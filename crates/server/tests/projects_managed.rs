//! Projets *gérés* : un projet sans dossier d'hôte, relié à un workspace partagé. Ses sessions lui appartiennent
//! parce qu'elles travaillent dans ce workspace (pas par leur `cwd`).

mod support;

use serde_json::{json, Value};
use support::*;

fn ok(r: &Value) -> &Value {
    assert!(r.get("error").is_none(), "{r}");
    &r["result"]
}

fn project<'a>(tree: &'a Value, id: &str) -> Option<&'a Value> {
    tree["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id)
}

async fn new_session(c: &mut Client, id: i64, cwd: Option<&str>) -> (String, String) {
    let mut p = json!({"cols": 96, "source": "desktop"});
    if let Some(cwd) = cwd {
        p["cwd"] = json!(cwd);
    }
    let r = call(c, id, "session.create", p).await;
    let r = ok(&r);
    (
        r["session_id"].as_str().unwrap().to_owned(),
        r["stored_session_id"].as_str().unwrap().to_owned(),
    )
}

#[tokio::test]
async fn a_managed_project_owns_the_sessions_that_work_in_its_workspace() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "equipe"}),
    )
    .await;
    ok(&r);

    // A workspace the profile does not own is refused; so is a made-up one.
    let r = call(
        &mut c,
        2,
        "projects.create",
        json!({"name": "Fantôme", "folders": [], "workspace": "nope"}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");

    let r = call(
        &mut c,
        3,
        "projects.create",
        json!({"name": "Équipe", "folders": [], "workspace": "equipe"}),
    )
    .await;
    let created = ok(&r)["project"].clone();
    let pid = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["workspace"], "equipe");
    assert_eq!(created["folders"], json!([]));

    let (rt_in, stored_in) = new_session(&mut c, 4, None).await;
    let (_rt_out, _stored_out) = new_session(&mut c, 5, None).await;
    let r = call(
        &mut c,
        6,
        "session.workspace.use",
        json!({"session_id": rt_in, "name": "equipe"}),
    )
    .await;
    ok(&r);

    let tree = call(&mut c, 7, "projects.tree", json!({})).await;
    let tree = ok(&tree);
    assert_eq!(project(tree, &pid).unwrap()["session_count"], 1, "{tree}");
    // The other session stays in Home.
    assert_eq!(project(tree, "home").unwrap()["session_count"], 1, "{tree}");
    let rows = project(tree, &pid).unwrap()["preview_sessions"].clone();
    assert_eq!(rows[0]["id"], stored_in);

    // The detail lists them in one lane named after the workspace.
    let detail = call(
        &mut c,
        8,
        "projects.project_sessions",
        json!({"project_id": pid}),
    )
    .await;
    let lane = &ok(&detail)["project"]["repos"][0];
    assert_eq!(lane["label"], "equipe", "{detail}");
    assert_eq!(
        lane["groups"][0]["sessions"][0]["id"], stored_in,
        "{detail}"
    );

    // It cannot be detached from its workspace (it IS that workspace)...
    let r = call(
        &mut c,
        9,
        "projects.update",
        json!({"id": pid, "workspace": ""}),
    )
    .await;
    assert!(r.get("error").is_some(), "{r}");

    // ...and deleting the workspace takes it away.
    let r = call(
        &mut c,
        10,
        "workspaces.shared.delete",
        json!({"profile": "default", "name": "equipe"}),
    )
    .await;
    ok(&r);
    let tree = call(&mut c, 11, "projects.tree", json!({})).await;
    assert!(project(ok(&tree), &pid).is_none(), "{tree}");
}

#[tokio::test]
async fn a_session_in_a_host_folder_stays_with_that_folders_project() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    ok(&call(
        &mut c,
        1,
        "workspaces.shared.create",
        json!({"profile": "default", "name": "equipe"}),
    )
    .await);
    let managed = ok(&call(
        &mut c,
        2,
        "projects.create",
        json!({"name": "Géré", "folders": [], "workspace": "equipe"}),
    )
    .await)["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let host = ok(&call(
        &mut c,
        3,
        "projects.create",
        json!({"name": "Hôte", "folders": ["/srv/hote"], "primary_path": "/srv/hote"}),
    )
    .await)["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (rt, _) = new_session(&mut c, 4, Some("/srv/hote/src")).await;
    ok(&call(
        &mut c,
        5,
        "session.workspace.use",
        json!({"session_id": rt, "name": "equipe"}),
    )
    .await);
    let tree = call(&mut c, 6, "projects.tree", json!({})).await;
    let tree = ok(&tree);
    assert_eq!(project(tree, &host).unwrap()["session_count"], 1, "{tree}");
    assert_eq!(
        project(tree, &managed).unwrap()["session_count"],
        0,
        "{tree}"
    );
}
