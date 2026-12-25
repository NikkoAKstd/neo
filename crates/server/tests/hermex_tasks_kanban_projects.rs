//! Trois écrans de hermex qui échouaient sur un vrai hôte : Tâches (une colonne `cron_jobs.profile`
//! absente d'une base de production), Kanban (`GET /api/plugins/kanban/config`, dont le 404 fait
//! demander d'activer le plugin) et la création de projets (`projects.create`, avec la couleur et un
//! dossier `~/…`).
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::Store;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn get(srv: &Srv, uri: &str, token: bool) -> (StatusCode, Value) {
    let mut req = Request::builder().method("GET").uri(uri);
    if token {
        let t = srv
            .state
            .auth
            .tokens
            .issue(LOGIN, now())
            .await
            .unwrap()
            .access;
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let resp = router(srv.state.clone())
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error in {r}"))
}

#[tokio::test]
async fn kanban_answers_its_config_so_the_plugin_is_not_reported_missing() {
    let srv = start(vec![]).await;
    let (st, v) = get(&srv, "/api/plugins/kanban/config", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(
        v,
        json!({"default_tenant": "", "lane_by_profile": true,
               "include_archived_by_default": false, "render_markdown": true})
    );
    let (st, _) = get(&srv, "/api/plugins/kanban/config", false).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // The rest of what the screen reads next.
    let (st, boards) = get(&srv, "/api/plugins/kanban/boards", true).await;
    assert_eq!(st, StatusCode::OK, "{boards}");
    assert!(
        boards["boards"].is_array() && boards["current"].is_string(),
        "{boards}"
    );
}

#[tokio::test]
async fn a_database_that_skipped_a_migration_lists_its_scheduled_tasks_after_a_restart() {
    // An old SQLite file: SQLite only.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("neo.db");
    // A host whose `user_version` is past migration 16 although the column it adds never existed.
    drop(Store::open(&db).unwrap());
    let c = rusqlite::Connection::open(&db).unwrap();
    for col in ["profile", "created_by_session", "created_by"] {
        c.execute_batch(&format!("ALTER TABLE cron_jobs DROP COLUMN {col}"))
            .unwrap();
    }
    drop(c);

    // The server opens it: the missing columns come back, and the Tasks screen works.
    let srv = start_in(dir, vec![], |_| {}).await;
    let (st, v) = get(&srv, "/api/cron/jobs", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let jobs = v
        .as_array()
        .or_else(|| v["jobs"].as_array())
        .expect("a list of jobs");
    assert!(jobs.is_empty(), "{v}");
}

#[tokio::test]
async fn a_project_is_created_with_the_parameters_hermex_sends() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    // `NeoCall.projectsCreate`.
    let r = call(
        &mut c,
        1,
        "projects.create",
        json!({"profile": "default", "name": "Site", "folders": ["/srv/site"],
               "primary_path": "/srv/site", "color": "#3366ff"}),
    )
    .await;
    let p = &r["result"]["project"];
    assert!(
        p["id"].as_str().is_some_and(|id| id.starts_with("p_")),
        "{r}"
    );
    assert_eq!(
        p["color"], "#3366ff",
        "the color the app picked is kept: {r}"
    );
    assert_eq!(p["path"], "/srv/site");

    // A folder under the home folder, as the app offers them: kept as typed.
    let r = call(
        &mut c,
        2,
        "projects.create",
        json!({"profile": "default", "name": "Notes", "folders": ["~/notes/"], "primary_path": "~/notes/"}),
    )
    .await;
    assert_eq!(r["result"]["project"]["path"], "~/notes", "{r}");

    // `projects.tree` lists both (what `readNeoProjects` reads after the creation).
    let tree = call(&mut c, 3, "projects.tree", json!({"profile": "default"})).await;
    let names: Vec<&str> = tree["result"]["projects"]
        .as_array()
        .unwrap_or_else(|| panic!("{tree}"))
        .iter()
        .filter_map(|n| n["label"].as_str())
        .collect();
    assert!(
        names.contains(&"Site") && names.contains(&"Notes"),
        "{tree}"
    );
}

#[tokio::test]
async fn a_project_folder_that_cannot_be_kept_says_so() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    for (id, folder) in [
        (1, "relative/dir"),
        (2, "/srv/../etc"),
        (3, "~root/x"),
        (4, ""),
    ] {
        let r = call(
            &mut c,
            id,
            "projects.create",
            json!({"profile": "default", "name": "X", "folders": [folder], "primary_path": folder}),
        )
        .await;
        // An empty folder is not a folder; the others are refused with the reason in the message.
        if folder.is_empty() {
            continue;
        }
        assert_eq!(code(&r), -32602, "{folder}: {r}");
        assert!(
            r["error"]["message"]
                .as_str()
                .unwrap()
                .contains("project folder"),
            "{r}"
        );
    }
    let r = call(
        &mut c,
        5,
        "projects.create",
        json!({"profile": "default", "name": "  ", "folders": ["/a"]}),
    )
    .await;
    assert_eq!(code(&r), -32602, "{r}");
    let r = call(
        &mut c,
        6,
        "projects.create",
        json!({"profile": "nobody", "name": "X", "folders": ["/a"]}),
    )
    .await;
    assert_eq!(code(&r), -32602, "{r}");
}
