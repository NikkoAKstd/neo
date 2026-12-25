//! Kanban : liens, pièces jointes, diagnostics, stats, assignees, workers, runs, export/import.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::profiles::{NewProfile, ProfileRegistry};
use neo_store::{NewKanbanTask, StatusChange};
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const K: &str = "/api/plugins/kanban";

async fn srv() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    ProfileRegistry::new(dir.path())
        .create(
            NewProfile {
                name: "coder".into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    start_in(dir, vec![], |c| c.kanban.attachment_max_bytes = 2048).await
}

async fn raw(
    srv: &Srv,
    method: &str,
    uri: &str,
    ctype: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let mut req = Request::builder()
        .method(method)
        .uri(format!("{K}{uri}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    if let Some(c) = ctype {
        req = req.header(header::CONTENT_TYPE, c);
    }
    let resp = router(srv.state.clone())
        .oneshot(req.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    let (st, h) = (resp.status(), resp.headers().clone());
    (
        st,
        h,
        resp.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
}

async fn rest(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let (st, _, b) = raw(
        srv,
        method,
        uri,
        body.as_ref().map(|_| "application/json"),
        body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
    )
    .await;
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

async fn task(srv: &Srv, title: &str, assignee: Option<&str>) -> String {
    srv.state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: title.into(),
            assignee: assignee.map(str::to_owned),
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

#[tokio::test]
async fn links_are_added_and_removed_and_cycles_are_refused() {
    let s = srv().await;
    let (a, b) = (task(&s, "A", None).await, task(&s, "B", None).await);
    let (st, r) = rest(
        &s,
        "POST",
        "/links",
        Some(json!({"parent_id": a, "child_id": b})),
    )
    .await;
    assert_eq!(
        (st, r["ok"].as_bool(), r["gated"].as_bool()),
        (StatusCode::OK, Some(true), Some(true)),
        "{r}"
    );
    assert_eq!(
        s.state.store.kanban_get_task(&b).await.unwrap().status,
        "todo"
    );
    let (st, _) = rest(
        &s,
        "POST",
        "/links",
        Some(json!({"parent_id": b, "child_id": a})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = rest(
        &s,
        "POST",
        "/links",
        Some(json!({"parent_id": a, "child_id": a})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = rest(
        &s,
        "POST",
        "/links",
        Some(json!({"parent_id": a, "child_id": "t_none"})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (_, r) = rest(
        &s,
        "DELETE",
        &format!("/links?parent_id={a}&child_id={b}"),
        None,
    )
    .await;
    assert_eq!(r["ok"], true);
    let (_, r) = rest(
        &s,
        "DELETE",
        &format!("/links?parent_id={a}&child_id={b}"),
        None,
    )
    .await;
    assert_eq!(r["ok"], false);
    assert_eq!(
        s.state.store.kanban_get_task(&b).await.unwrap().status,
        "ready"
    );
}

#[tokio::test]
async fn attachments_are_stored_by_the_server_under_a_safe_name_and_downloaded_as_files() {
    let s = srv().await;
    let t = task(&s, "A", None).await;
    // raw body with a hostile name: only a label
    let (st, _, b) = raw(
        &s,
        "POST",
        &format!("/tasks/{t}/attachments?filename=..%2F..%2F.ssh%2Fid%20rsa.txt"),
        Some("text/plain"),
        b"hello".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let a: Value = serde_json::from_slice(&b).unwrap();
    let att = &a["attachment"];
    assert_eq!(att["filename"], "id rsa.txt");
    assert_eq!(
        (att["size"].as_i64(), att["content_type"].as_str()),
        (Some(5), Some("text/plain"))
    );
    assert!(att.get("stored_path").is_none());
    let id = att["id"].as_i64().unwrap();
    // multipart, same name again: made unique
    let body = b"--XX\r\nContent-Disposition: form-data; name=\"uploaded_by\"\r\n\r\nalice\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"id rsa.txt\"\r\nContent-Type: application/octet-stream\r\n\r\nbin\r\n--XX--\r\n".to_vec();
    let (st, _, b) = raw(
        &s,
        "POST",
        &format!("/tasks/{t}/attachments"),
        Some("multipart/form-data; boundary=XX"),
        body,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let a2: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(
        (
            a2["attachment"]["filename"].as_str(),
            a2["attachment"]["uploaded_by"].as_str()
        ),
        (Some("id rsa (1).txt"), Some("alice"))
    );
    // the file is inside the data directory, under the task
    let dir = s._dir.path().join("kanban/attachments").join(&t);
    let files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(files.len(), 2, "{files:?}");
    assert!(files.iter().all(|f| !f.contains('/') && !f.contains(' ')));
    // list, detail and download
    let (_, l) = rest(&s, "GET", &format!("/tasks/{t}/attachments"), None).await;
    assert_eq!(l["attachments"].as_array().unwrap().len(), 2);
    let (_, d) = rest(&s, "GET", &format!("/tasks/{t}"), None).await;
    assert_eq!(d["attachments"].as_array().unwrap().len(), 2);
    let (st, h, bytes) = raw(&s, "GET", &format!("/attachments/{id}"), None, vec![]).await;
    assert_eq!(
        (st, bytes.as_slice()),
        (StatusCode::OK, b"hello".as_slice())
    );
    assert!(h[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .starts_with("attachment;"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    // too large, empty name, unknown task
    let (st, _, _) = raw(
        &s,
        "POST",
        &format!("/tasks/{t}/attachments?filename=big"),
        None,
        vec![0; 4096],
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    let (st, _, _) = raw(
        &s,
        "POST",
        &format!("/tasks/{t}/attachments"),
        None,
        b"x".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _, _) = raw(
        &s,
        "POST",
        "/tasks/t_none/attachments?filename=x",
        None,
        b"x".to_vec(),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // delete removes the bytes; deleting the task removes the directory
    let (_, r) = rest(&s, "DELETE", &format!("/attachments/{id}"), None).await;
    assert_eq!(r["ok"], true);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    assert_eq!(
        rest(&s, "GET", &format!("/attachments/{id}"), None).await.0,
        StatusCode::NOT_FOUND
    );
    rest(&s, "DELETE", &format!("/tasks/{t}"), None).await;
    assert!(!dir.exists());
}

#[tokio::test]
async fn diagnostics_flag_repeated_failures_stale_workers_and_blocked_tasks() {
    let s = srv().await;
    let st = &s.state.store;
    // repeated failures (blocked by the dispatcher's limit)
    let f = task(&s, "F", Some("coder")).await;
    for _ in 0..2 {
        let c = st.kanban_claim(&f, "coder").await.unwrap().unwrap();
        st.kanban_fail_run(&f, c.run.id, "failed", "boom", 2)
            .await
            .unwrap();
    }
    // a worker without a heartbeat
    let w = task(&s, "W", Some("coder")).await;
    st.kanban_claim(&w, "coder").await.unwrap().unwrap();
    // a healthy task
    task(&s, "OK", None).await;
    let (code, d) = rest(&s, "GET", "/diagnostics", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(d["count"], 1, "{d}");
    let row = &d["diagnostics"][0];
    assert_eq!(
        (row["task_id"].as_str(), row["task_status"].as_str()),
        (Some(f.as_str()), Some("blocked"))
    );
    let diag = &row["diagnostics"][0];
    assert_eq!(
        (
            diag["kind"].as_str(),
            diag["severity"].as_str(),
            diag["count"].as_i64()
        ),
        (Some("repeated_failures"), Some("error"), Some(2))
    );
    assert!(diag["title"].as_str().unwrap().contains("boom"));
    assert_eq!(diag["actions"][0]["kind"], "unblock");
    assert_eq!(diag["actions"][0]["suggested"], true);
    // on the board and in the detail
    let (_, board) = rest(&s, "GET", "/board", None).await;
    let blocked = board["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "blocked")
        .unwrap()["tasks"][0]
        .clone();
    assert_eq!(blocked["warnings"]["highest_severity"], "error");
    assert_eq!(blocked["diagnostics"][0]["kind"], "repeated_failures");
    let (_, det) = rest(&s, "GET", &format!("/tasks/{f}"), None).await;
    assert_eq!(det["task"]["diagnostics"][0]["kind"], "repeated_failures");
    assert_eq!(
        rest(&s, "GET", "/diagnostics?severity=bogus", None).await.0,
        StatusCode::BAD_REQUEST
    );
    // severity filter
    let (_, d) = rest(&s, "GET", "/diagnostics?severity=error", None).await;
    assert_eq!(d["count"], 1);
    let (_, d) = rest(&s, "GET", "/diagnostics?severity=critical", None).await;
    assert_eq!(d["count"], 0);
    // an old heartbeat makes the worker stale (the loop is not running here: nothing beats)
    s.state
        .store
        .exec_for_tests(
            "UPDATE kanban_tasks SET last_heartbeat_at = last_heartbeat_at - 4000 WHERE id = ?1",
            &[&w],
        )
        .unwrap();
    let (_, d) = rest(&s, "GET", "/diagnostics", None).await;
    let kinds: Vec<&str> = d["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["diagnostics"].as_array().unwrap())
        .map(|x| x["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"stale_running"), "{kinds:?}");
    // a task blocked for two days with no comment
    let b = task(&s, "B", None).await;
    st.kanban_set_status(
        &b,
        "blocked",
        StatusChange {
            reason: Some("wait".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    s.state
        .store
        .exec_for_tests(
            "UPDATE kanban_events SET created_at = created_at - 200000 WHERE task_id = ?1",
            &[&b],
        )
        .unwrap();
    let (_, d) = rest(&s, "GET", "/diagnostics", None).await;
    let kinds: Vec<&str> = d["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["diagnostics"].as_array().unwrap())
        .map(|x| x["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"stuck_in_blocked"), "{kinds:?}");
    st.kanban_add_comment(&b, "me", "looking").await.unwrap();
    let (_, d) = rest(&s, "GET", "/diagnostics", None).await;
    let kinds: Vec<&str> = d["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|r| r["diagnostics"].as_array().unwrap())
        .map(|x| x["kind"].as_str().unwrap())
        .collect();
    assert!(
        !kinds.contains(&"stuck_in_blocked"),
        "a comment clears it: {kinds:?}"
    );
}

#[tokio::test]
async fn stats_assignees_workflow_workers_and_runs() {
    let s = srv().await;
    let st = &s.state.store;
    let a = task(&s, "A", Some("coder")).await;
    task(&s, "B", Some("ghost")).await;
    let (_, stats) = rest(&s, "GET", "/stats", None).await;
    assert_eq!(stats["by_status"], json!({"ready": 2}));
    assert_eq!(stats["by_assignee"]["coder"], json!({"ready": 1}));
    assert!(stats["oldest_ready_age_seconds"].as_i64().unwrap() >= 0);
    let (_, asg) = rest(&s, "GET", "/assignees", None).await;
    let rows = asg["assignees"].as_array().unwrap();
    let by = |n: &str| rows.iter().find(|r| r["name"] == n).unwrap().clone();
    assert_eq!(
        (
            by("coder")["on_disk"].as_bool(),
            by("ghost")["on_disk"].as_bool()
        ),
        (Some(true), Some(false))
    );
    assert_eq!(by("ghost")["counts"], json!({"ready": 1}));
    assert!(rows.iter().any(|r| r["name"] == "default"));
    let (_, wf) = rest(&s, "GET", "/workflow", None).await;
    assert_eq!(wf["columns"][0]["key"], "triage");
    assert_eq!(wf["archived"], "archived");

    assert_eq!(rest(&s, "GET", "/workers/active", None).await.1["count"], 0);
    let c = st.kanban_claim(&a, "coder").await.unwrap().unwrap();
    let (_, w) = rest(&s, "GET", "/workers/active", None).await;
    assert_eq!(
        (
            w["count"].as_i64(),
            w["workers"][0]["run_id"].as_i64(),
            w["workers"][0]["task_id"].as_str()
        ),
        (Some(1), Some(c.run.id), Some(a.as_str()))
    );
    let (_, r) = rest(&s, "GET", &format!("/runs/{}", c.run.id), None).await;
    assert_eq!(
        (r["run"]["status"].as_str(), r["run"]["profile"].as_str()),
        (Some("running"), Some("coder"))
    );
    assert_eq!(
        rest(&s, "GET", "/runs/99999", None).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, i) = rest(&s, "GET", &format!("/runs/{}/inspect", c.run.id), None).await;
    assert_eq!(
        i["alive"], false,
        "no worker of this process carries a hand-made claim"
    );
    // terminate: the task goes back to ready, the run ends; a second time is a conflict
    let (code, t) = rest(
        &s,
        "POST",
        &format!("/runs/{}/terminate", c.run.id),
        Some(json!({"reason": "enough"})),
    )
    .await;
    assert_eq!(
        (code, t["task_id"].as_str()),
        (StatusCode::OK, Some(a.as_str())),
        "{t}"
    );
    assert_eq!(st.kanban_get_task(&a).await.unwrap().status, "ready");
    assert_eq!(
        st.kanban_run(c.run.id).await.unwrap().outcome.as_deref(),
        Some("reclaimed")
    );
    assert_eq!(
        rest(
            &s,
            "POST",
            &format!("/runs/{}/terminate", c.run.id),
            Some(json!({}))
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn a_board_is_exported_to_the_server_and_imported_as_a_new_board() {
    let s = srv().await;
    let a = task(&s, "A", Some("coder")).await;
    let b = s
        .state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: "B".into(),
            parents: vec![a.clone()],
            ..Default::default()
        })
        .await
        .unwrap()
        .id;
    s.state
        .store
        .kanban_add_comment(&b, "me", "hi")
        .await
        .unwrap();
    // a client-chosen output path is ignored
    let (st, ex) = rest(
        &s,
        "POST",
        "/boards/default/export",
        Some(json!({"output": "/etc/cron.d/evil", "inline": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{ex}");
    let name = ex["archive"].as_str().unwrap().to_owned();
    assert!(name.starts_with("default-") && name.ends_with(".json") && !name.contains('/'));
    assert!(s
        ._dir
        .path()
        .join("kanban/board-exports")
        .join(&name)
        .is_file());
    assert_eq!(ex["counts"]["tasks"], 2);
    // import by file name
    let (st, im) = rest(
        &s,
        "POST",
        "/boards/import",
        Some(json!({"archive": name, "slug": "copy", "switch": true})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{im}");
    assert_eq!(
        (
            im["board"].as_str(),
            im["renamed"].as_bool(),
            im["activated"].as_bool(),
            im["current"].as_str()
        ),
        (Some("copy"), Some(false), Some(true), Some("copy"))
    );
    let (_, board) = rest(&s, "GET", "/board?board=copy", None).await;
    assert_eq!(
        board["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["tasks"].as_array().unwrap().len())
            .sum::<usize>(),
        2
    );
    // import inline, slug taken
    let (_, im) = rest(
        &s,
        "POST",
        "/boards/import",
        Some(json!({"data": ex["data"], "slug": "copy"})),
    )
    .await;
    assert_eq!(
        (im["board"].as_str(), im["renamed"].as_bool()),
        (Some("copy-2"), Some(true))
    );
    // paths are never read
    for bad in ["/etc/passwd", "../x.json", ".hidden", "a/b.json"] {
        let (st, _) = rest(&s, "POST", "/boards/import", Some(json!({"archive": bad}))).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(
        rest(
            &s,
            "POST",
            "/boards/import",
            Some(json!({"archive": "nope.json"}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        rest(
            &s,
            "POST",
            "/boards/import",
            Some(json!({"data": {"x": 1}}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        rest(&s, "POST", "/boards/ghost/export", Some(json!({})))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
