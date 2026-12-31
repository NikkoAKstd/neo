//! `/api/fs/*` : l'explorateur et l'éditeur de fichiers de l'app, servis par les outils fichiers du
//! démon (ici un démon factice qui répond selon un script).

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn send(srv: &Srv, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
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
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let body = match body {
        Some(b) => {
            req = req.header(header::CONTENT_TYPE, "application/json");
            Body::from(b.to_string())
        }
        None => Body::empty(),
    };
    let resp = router(srv.state.clone())
        .oneshot(req.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn script(srv: &Srv, tool: &str, ok: bool, content: &str) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert(tool.into(), (ok, content.into()));
}

async fn session(srv: &Srv) -> String {
    let mut c = connect(srv).await;
    create(&mut c).await.1
}

#[tokio::test]
async fn a_workspace_folder_is_listed_dirs_first() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(
        &srv,
        "list_dir",
        true,
        "src/docs/\nsrc/b.txt (2 bytes)\nsrc/a.txt (1 bytes)\n[listing truncated at 3 entries]",
    );
    let (st, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/list?path=/workspace/{sid}/src&profile=default"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let names: Vec<_> = body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap(),
                e["isDirectory"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(names, [("docs", true), ("a.txt", false), ("b.txt", false)]);
    assert_eq!(
        body["entries"][1]["path"],
        format!("/workspace/{sid}/src/a.txt")
    );
    // the daemon was asked about the session's own workspace, a relative path
    let (session, tool, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(
        (session.as_str(), tool.as_str(), args["path"].as_str()),
        ("p_default", "list_dir", Some("src"))
    );

    // with `session_id` the path is the sandbox's own `/workspace`
    let (_, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/list?path=/workspace&session_id={sid}"),
        None,
    )
    .await;
    assert_eq!(body["entries"][0]["path"], "/workspace/docs");
    assert_eq!(srv.daemon.execs().last().unwrap().2["path"], ".");
}

#[tokio::test]
async fn other_paths_and_failures_list_as_the_upstream_does() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    for path in [
        "/etc",
        "/home/user",
        "relative",
        "/workspace",
        "/workspace/nosuchsession/x",
    ] {
        let (st, body) = send(&srv, "GET", &format!("/api/fs/list?path={path}"), None).await;
        assert_eq!(
            (
                st,
                &body["error"],
                body["entries"].as_array().unwrap().len()
            ),
            (StatusCode::OK, &json!("ENOENT"), 0),
            "{path}"
        );
    }
    script(&srv, "list_dir", false, "not a directory: a.txt");
    let (_, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/list?path=/workspace/{sid}/a.txt"),
        None,
    )
    .await;
    assert_eq!(body["error"], "ENOTDIR");
    script(&srv, "list_dir", false, "no such file or directory");
    let (_, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/list?path=/workspace/{sid}/zz"),
        None,
    )
    .await;
    assert_eq!(body["error"], "ENOENT");
    // `..` never reaches the daemon
    let before = srv.daemon.execs().len();
    let (st, _) = send(
        &srv,
        "GET",
        &format!("/api/fs/list?path=/workspace/{sid}/../x"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(srv.daemon.execs().len(), before);
    let (st, _) = send(&srv, "GET", "/api/fs/list", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn text_files_are_read_with_the_previews_fields() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(&srv, "read_file", true, "fn main() {}\n");
    let (st, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/read-text?path=/workspace/{sid}/src/main.rs"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["text"], "fn main() {}\n");
    assert_eq!(
        (
            body["language"].as_str(),
            body["mimeType"].as_str(),
            body["binary"].as_bool(),
            body["truncated"].as_bool()
        ),
        (Some("rust"), Some("text/plain"), Some(false), Some(false))
    );
    assert_eq!(body["byteSize"], 13);
    assert_eq!(body["path"], format!("/workspace/{sid}/src/main.rs"));
    let args = srv.daemon.execs().last().unwrap().2.clone();
    assert_eq!(
        (
            args["path"].as_str(),
            args["offset"].as_u64(),
            args["limit"].as_u64()
        ),
        (Some("src/main.rs"), Some(1), Some(512 * 1024))
    );

    script(
        &srv,
        "read_file",
        true,
        "start\n[truncated: read up to byte 524288 of 900000; continue with offset=524288]",
    );
    let (_, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/read-text?path=/workspace/a.md&session_id={sid}"),
        None,
    )
    .await;
    assert_eq!(
        (
            body["truncated"].as_bool(),
            body["byteSize"].as_u64(),
            body["text"].as_str(),
            body["language"].as_str()
        ),
        (Some(true), Some(900000), Some("start"), Some("markdown"))
    );
    assert_eq!(body["path"], "/workspace/a.md");

    script(
        &srv,
        "read_file",
        true,
        "x\n[some bytes were not valid UTF-8 and were replaced]",
    );
    let (_, body) = send(
        &srv,
        "GET",
        &format!("/api/fs/read-text?path=/workspace/{sid}/blob.bin"),
        None,
    )
    .await;
    assert_eq!(
        (body["binary"].as_bool(), body["text"].as_str()),
        (Some(true), Some(""))
    );

    script(&srv, "read_file", false, "file not found: nope.txt");
    let (st, _) = send(
        &srv,
        "GET",
        &format!("/api/fs/read-text?path=/workspace/{sid}/nope.txt"),
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send(&srv, "GET", "/api/fs/read-text?path=/etc/passwd", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send(
        &srv,
        "GET",
        "/api/fs/read-text?path=/workspace/a.txt&session_id=ghost",
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn text_is_saved_through_the_daemon() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(&srv, "write_file", true, "wrote 5 bytes");
    let (st, body) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "/workspace/notes.md", "content": "hello", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(
        (
            body["ok"].as_bool(),
            body["byteSize"].as_u64(),
            body["path"].as_str()
        ),
        (Some(true), Some(5), Some("/workspace/notes.md"))
    );
    let (session, tool, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(
        (
            session.as_str(),
            tool.as_str(),
            args["path"].as_str(),
            args["content"].as_str()
        ),
        ("p_default", "write_file", Some("notes.md"), Some("hello"))
    );

    // path inside the id form, an empty file, a directory, an escape, a stranger's path
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": format!("/workspace/{sid}/empty.txt"), "content": ""})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "/workspace", "content": "x", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": format!("/workspace/{sid}/../x"), "content": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "/etc/passwd", "content": "x"})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let big = "x".repeat(8 * 1024 * 1024 + 1);
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "/workspace/big.txt", "content": big, "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    script(&srv, "write_file", false, "permission denied: read-only");
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/write-text",
        Some(json!({"path": "/workspace/a", "content": "x", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn binary_routes_answer_not_found_and_every_route_needs_a_token() {
    let srv = start(vec![]).await;
    for uri in [
        "/api/fs/read-data-url?path=/workspace/a.png",
        "/api/fs/download?path=/workspace/a.pdf",
    ] {
        let (st, body) = send(&srv, "GET", uri, None).await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{uri}");
        assert!(body["detail"].is_string());
    }
    for (m, uri) in [
        ("GET", "/api/fs/list?path=/workspace"),
        ("GET", "/api/fs/read-text?path=/workspace/a"),
        ("POST", "/api/fs/write-text"),
        ("GET", "/api/fs/download?path=/x"),
    ] {
        let resp = router(srv.state.clone())
            .oneshot(
                Request::builder()
                    .method(m)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }
}

/// A session whose `cwd` is a plain label (a folder the server cannot see) is told to the app as
/// its real workspace, so the app's file space opens instead of « this folder is no longer on the
/// server ». A session without `cwd` still has none.
#[tokio::test]
async fn a_label_cwd_is_told_to_the_app_as_the_session_workspace() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let made = call(
        &mut c,
        1,
        "session.create",
        json!({"cols": 96, "cwd": "~/projects/neo"}),
    )
    .await;
    let (rt, stored) = (
        made["result"]["session_id"].as_str().unwrap().to_owned(),
        made["result"]["stored_session_id"]
            .as_str()
            .unwrap()
            .to_owned(),
    );
    let workspace = format!("/workspace/{stored}");
    assert_eq!(made["result"]["info"]["cwd"], workspace, "{made}");
    let resumed = call(&mut c, 2, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(resumed["result"]["info"]["cwd"], workspace, "{resumed}");
    let _ = rt;

    // The app lists exactly that path.
    script(&srv, "list_dir", true, "a.txt (1 bytes)");
    let (st, body) = send(&srv, "GET", &format!("/api/fs/list?path={workspace}"), None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert!(body.get("error").is_none_or(|e| e.is_null()), "{body}");
    assert_eq!(body["entries"][0]["name"], "a.txt");

    // No folder: none is told.
    let bare = call(&mut c, 3, "session.create", json!({"cols": 96})).await;
    assert_eq!(bare["result"]["info"]["cwd"], "", "{bare}");
}

#[tokio::test]
async fn a_file_or_empty_folder_is_deleted_through_the_daemon() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(&srv, "workspace_delete", true, "deleted notes.md");
    let (st, body) = send(
        &srv,
        "POST",
        "/api/fs/delete",
        Some(json!({"path": "/workspace/notes.md", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(body["ok"].as_bool(), Some(true));
    let (_, tool, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(
        (tool.as_str(), args["path"].as_str()),
        ("workspace_delete", Some("notes.md"))
    );

    // the root of the workspace, an escape and a stranger's path are refused before the daemon
    let before = srv.daemon.execs().len();
    for (path, want) in [
        ("/workspace", StatusCode::BAD_REQUEST),
        (&format!("/workspace/{sid}/../x"), StatusCode::BAD_REQUEST),
        ("/etc/passwd", StatusCode::NOT_FOUND),
    ] {
        let (st, _) = send(
            &srv,
            "POST",
            "/api/fs/delete",
            Some(json!({"path": path, "session_id": sid})),
        )
        .await;
        assert_eq!(st, want, "{path}");
    }
    assert_eq!(
        srv.daemon.execs().len(),
        before,
        "nothing reached the daemon"
    );

    // the daemon's refusal (a folder with content) is the answer
    script(
        &srv,
        "workspace_delete",
        false,
        "invalid arguments: the folder is not empty",
    );
    let (st, body) = send(
        &srv,
        "POST",
        "/api/fs/delete",
        Some(json!({"path": "/workspace/dir", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(body.to_string().contains("not empty"), "{body}");
}

#[tokio::test]
async fn folders_are_created_and_entries_renamed_through_the_daemon() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(&srv, "workspace_mkdir", true, "created x");
    let (st, body) = send(
        &srv,
        "POST",
        "/api/fs/mkdir",
        Some(json!({"path": "/workspace/docs", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (_, tool, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(
        (tool.as_str(), args["path"].as_str()),
        ("workspace_mkdir", Some("docs"))
    );

    script(&srv, "workspace_rename", true, "moved");
    let (st, body) = send(
        &srv,
        "POST",
        "/api/fs/rename",
        Some(json!({"from": "/workspace/a.txt", "to": "/workspace/docs/b.txt", "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let (_, tool, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(tool, "workspace_rename");
    assert_eq!(
        (args["from"].as_str(), args["to"].as_str()),
        (Some("a.txt"), Some("docs/b.txt"))
    );

    // the root, an escape, a missing field: refused before the daemon
    let before = srv.daemon.execs().len();
    for (uri, b) in [
        (
            "/api/fs/mkdir",
            json!({"path": "/workspace", "session_id": sid}),
        ),
        (
            "/api/fs/rename",
            json!({"from": "/workspace", "to": "/workspace/x", "session_id": sid}),
        ),
        (
            "/api/fs/rename",
            json!({"from": "/workspace/a", "to": "/workspace/../x", "session_id": sid}),
        ),
        (
            "/api/fs/rename",
            json!({"from": "/workspace/a", "session_id": sid}),
        ),
    ] {
        let (st, _) = send(&srv, "POST", uri, Some(b)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{uri}");
    }
    assert_eq!(srv.daemon.execs().len(), before);

    // a recursive delete reaches the daemon with its flag
    script(&srv, "workspace_delete", true, "deleted");
    let (st, _) = send(
        &srv,
        "POST",
        "/api/fs/delete",
        Some(json!({"path": "/workspace/docs", "recursive": true, "session_id": sid})),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (_, _, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(args["recursive"].as_bool(), Some(true));
}

#[tokio::test]
async fn a_file_is_uploaded_as_raw_bytes() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(&srv, "write_bytes", true, "{}");
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/fs/upload?path=/workspace/up.bin&session_id={sid}"
        ))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(Body::from(vec![1u8, 2, 3, 4]))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let (_, tool, args) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(tool, "write_bytes");
    assert_eq!(args["path"].as_str(), Some("up.bin"));
    assert_eq!(args["total"].as_u64(), Some(4));

    // too big: refused, nothing sent
    let before = srv.daemon.execs().len();
    let req = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/fs/upload?path=/workspace/big.bin&session_id={sid}"
        ))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(vec![0u8; 10 * 1024 * 1024 + 1]))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(srv.daemon.execs().len(), before);
}

#[tokio::test]
async fn a_media_file_is_streamed_to_the_daemon_in_slices_and_checked_first() {
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    script(&srv, "write_bytes", true, "{}");
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let post = |path: &str, len: Option<usize>, body: Vec<u8>| {
        let mut b = Request::builder()
            .method("POST")
            .uri(format!("/api/fs/upload-media?path={path}&session_id={sid}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        if let Some(n) = len {
            b = b.header(header::CONTENT_LENGTH, n);
        }
        b.body(Body::from(body)).unwrap()
    };
    // 600 000 bytes = 256 KiB + 256 KiB + the rest: three slices of one upload, in order.
    let before = srv.daemon.execs().len();
    let body = vec![7u8; 600_000];
    let resp = router(srv.state.clone())
        .oneshot(post("/workspace/clip-edit-1.webm", Some(600_000), body))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let calls: Vec<_> = srv.daemon.execs()[before..].to_vec();
    assert_eq!(calls.len(), 3);
    let offsets: Vec<u64> = calls
        .iter()
        .map(|c| c.2["offset"].as_u64().unwrap())
        .collect();
    assert_eq!(offsets, [0, 262_144, 524_288]);
    assert!(calls.iter().all(|c| c.2["total"].as_u64() == Some(600_000)
        && c.2["path"].as_str() == Some("clip-edit-1.webm")
        && c.2["upload"] == calls[0].2["upload"]));

    // Refused before any byte reaches the daemon: other extension, no length, over the limit, body shorter.
    let before = srv.daemon.execs().len();
    for (path, len, body, want) in [
        (
            "/workspace/x.html",
            Some(4),
            vec![1u8; 4],
            StatusCode::BAD_REQUEST,
        ),
        (
            "/workspace/x.png",
            None,
            vec![1u8; 4],
            StatusCode::LENGTH_REQUIRED,
        ),
        (
            "/workspace/x.png",
            Some(201 * 1024 * 1024),
            vec![1u8; 4],
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
        ("/workspace/x.png", Some(0), vec![], StatusCode::BAD_REQUEST),
    ] {
        let resp = router(srv.state.clone())
            .oneshot(post(path, len, body))
            .await
            .unwrap();
        assert_eq!(resp.status(), want, "{path} {len:?}");
    }
    assert_eq!(srv.daemon.execs().len(), before);
    // A body shorter than announced is refused (and never completes the file).
    let resp = router(srv.state.clone())
        .oneshot(post("/workspace/x.png", Some(10), vec![1u8; 4]))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_media_of_an_artifact_stays_readable_when_its_session_is_deleted() {
    use neo_store::{NewArtifact, SessionId};
    let srv = start(vec![]).await;
    let sid = session(&srv).await;
    let path = format!("/workspace/{sid}/videos/clip.mp4");
    srv.state
        .store
        .artifact_create(NewArtifact {
            profile: "default".into(),
            owner: None,
            session_id: Some(sid.clone()),
            title: "clip".into(),
            kind: "video".into(),
            language: String::new(),
            content: path.clone(),
        })
        .await
        .unwrap();
    script(
        &srv,
        "read_bytes",
        true,
        &json!({"size": 3, "data": "AQID", "eof": true}).to_string(),
    );
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let get = |p: String| {
        Request::builder()
            .uri(format!("/api/fs/download?path={p}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    srv.state
        .store
        .delete_session(&SessionId(sid.clone()))
        .await
        .unwrap();
    let resp = router(srv.state.clone())
        .oneshot(get(path.clone()))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "the artifact still points at its file"
    );
    let (session, tool, _) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(tool, "read_bytes");
    assert_eq!(session, "p_default", "routed to the profile's workspace");
    // The Studio writes what it derives next to the original (`<stem>-cut-<ts>.<ext>`): saving an edit of an
    // artifact whose conversation is gone must work.
    script(&srv, "write_bytes", true, "{}");
    let post = |p: String| {
        Request::builder()
            .method("POST")
            .uri(format!("/api/fs/upload-media?path={p}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_LENGTH, 3)
            .body(Body::from(vec![1u8, 2, 3]))
            .unwrap()
    };
    let resp = router(srv.state.clone())
        .oneshot(post(format!("/workspace/{sid}/videos/clip-cut-mb1x2.mp4")))
        .await
        .unwrap();
    let st = resp.status();
    let b = http_body_util::BodyExt::collect(resp.into_body())
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
    let (session, _, _) = srv.daemon.execs().last().cloned().unwrap();
    assert_eq!(session, "p_default");
    // Not any other name, nor another folder.
    for other in [
        "videos/other-cut-mb1x2.mp4",
        "videos/clip.other.mp4",
        "clip-cut-mb1x2.mp4",
        "videos/clip-secret.mp4",
    ] {
        let resp = router(srv.state.clone())
            .oneshot(post(format!("/workspace/{sid}/{other}")))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{other}");
    }
    // Only what an artifact points at: another file of the same dead session is not served.
    let resp = router(srv.state.clone())
        .oneshot(get(format!("/workspace/{sid}/secrets.txt")))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_files_of_a_project_are_those_of_its_shared_workspace() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let made = json!({"profile": "default", "name": "bail"});
    call(&mut c, 101, "workspaces.shared.create", made).await;
    let r = call(
        &mut c,
        102,
        "projects.create",
        json!({"name": "Bail", "folders": [], "workspace": "bail"}),
    )
    .await;
    let id = r["result"]["project"]["id"].as_str().unwrap().to_owned();
    script(&srv, "list_dir", true, "documents/bail.pdf (9 bytes)");
    let list = format!("/api/fs/list?path=/project/{id}/documents");
    let (st, body) = send(&srv, "GET", &list, None).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    assert_eq!(
        body["entries"],
        json!([{"name": "bail.pdf", "path": format!("/project/{id}/documents/bail.pdf"), "isDirectory": false}])
    );
    assert_eq!(srv.daemon.execs().pop().unwrap().0, "s_bail");

    // Neither out of it, nor its root, nor a project without a workspace.
    let up = format!("/api/fs/list?path=/project/{id}/../x");
    assert_eq!(
        send(&srv, "GET", &up, None).await.0,
        StatusCode::BAD_REQUEST
    );
    let root = json!({"path": format!("/project/{id}")});
    let (st, _) = send(&srv, "POST", "/api/fs/delete", Some(root)).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let host = json!({"name": "Hôte", "folders": ["/srv/x"]});
    let r = call(&mut c, 103, "projects.create", host).await;
    let host = r["result"]["project"]["id"].as_str().unwrap();
    for path in [
        format!("/project/{host}"),
        "/project/p_none".into(),
        "/project/".into(),
    ] {
        let (_, body) = send(&srv, "GET", &format!("/api/fs/list?path={path}"), None).await;
        assert_eq!(body["error"], "ENOENT", "{path}");
    }
    // The route is not a session: nothing else reaches the workspace by that name.
    let (_, body) = send(&srv, "GET", "/api/fs/list?path=/workspace/w_bail", None).await;
    assert_eq!(body["error"], "ENOENT", "{body}");
}

/// Whoever drops documents in a project may know which machine receives their text, and what is kept from it.
#[tokio::test]
async fn a_project_tells_where_its_documents_go() {
    for (exclude, workspaces, out) in [("*.csv", "other", 1), ("*.xls", "Bail", 2)] {
        let srv = support::start_with(vec![], |c| {
            c.semantic.enabled = true;
            c.semantic.provider = "far".into();
            c.semantic.model = "m".into();
            c.semantic.send_to = "models.example.com".into();
            c.semantic.exclude = vec![exclude.into()];
            c.semantic.exclude_workspaces = vec![workspaces.into()];
            let far = neo_store::config::ProviderEntry {
                base_url: "https://models.example.com/v1".into(),
                ..Default::default()
            };
            c.providers.insert("far".into(), far);
        })
        .await;
        let mut c = connect(&srv).await;
        let made = json!({"profile": "default", "name": "bail"});
        call(&mut c, 101, "workspaces.shared.create", made).await;
        let new = json!({"name": "Bail", "folders": [], "workspace": "bail"});
        let r = call(&mut c, 102, "projects.create", new).await;
        let id = r["result"]["project"]["id"].as_str().unwrap().to_owned();
        let listing = json!({"documents": [["bail.pdf", "a", "a"], ["loyers.csv", "b", "b"]]});
        script(&srv, "search_files", true, &listing.to_string());
        let uri = format!("/api/projects/{id}/semantic");
        let (st, v) = send(&srv, "GET", &uri, None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(
            (
                &v["host"],
                &v["local"],
                &v["documents"],
                &v["indexed"],
                &v["left_out"]
            ),
            (
                &json!("models.example.com"),
                &json!(false),
                &json!(2),
                &json!(0),
                &json!(out)
            ),
            "{v}"
        );
        assert_eq!(srv.daemon.execs().pop().unwrap().0, "s_bail");
        let none = send(&srv, "GET", "/api/projects/p_none/semantic", None).await;
        assert_eq!(none.0, StatusCode::NOT_FOUND);
    }
}
