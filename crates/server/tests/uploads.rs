//! Envoi d'images (`POST /api/chat/image-upload`) et de fichiers (`file.attach`) : le démon d'outils
//! est factice, les octets d'image sont gardés dans le dossier de données du serveur.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

fn data_url(mime: &str, bytes: &[u8]) -> String {
    format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

async fn post_image(srv: &Srv, body: Value, token: bool) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method("POST")
        .uri("/api/chat/image-upload?profile=default")
        .header(header::CONTENT_TYPE, "application/json");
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
        .oneshot(req.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn stored_images(srv: &Srv) -> Vec<String> {
    let dir = neo_server::uploads::images_dir(&srv.state.config.data_dir);
    match std::fs::read_dir(dir) {
        Ok(d) => d
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[tokio::test]
async fn an_image_is_kept_and_its_path_goes_back_to_the_app() {
    let srv = start(vec![]).await;
    let (st, v) = post_image(
        &srv,
        json!({"filename": "../My Photo.JPG", "data_url": data_url("image/jpeg", PNG)}),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["ok"], true);
    // The type is what the bytes say, whatever the client wrote.
    assert_eq!(v["mime_type"], "image/png");
    assert_eq!(v["bytes"], PNG.len());
    let name = v["name"].as_str().unwrap();
    assert!(
        name.starts_with("dashboard_") && name.ends_with("_My_Photo.png"),
        "{name}"
    );
    // Absolute (the app insists), and the one form `vision_analyze` reads.
    assert_eq!(v["path"], format!("/uploads/{name}"));
    assert_eq!(stored_images(&srv), [name.to_owned()]);
    let on_disk =
        std::fs::read(neo_server::uploads::images_dir(&srv.state.config.data_dir).join(name))
            .unwrap();
    assert_eq!(on_disk, PNG);
}

#[tokio::test]
async fn bad_uploads_are_refused_and_nothing_is_kept() {
    let srv = start(vec![]).await;
    let cases = [
        (json!({"filename": "a.png"}), StatusCode::BAD_REQUEST),
        (json!({"data_url": "hello"}), StatusCode::BAD_REQUEST),
        (
            json!({"data_url": "data:image/png,aGk="}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"data_url": "data:image/png;base64,@@@"}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"data_url": data_url("text/plain", b"hi")}),
            StatusCode::BAD_REQUEST,
        ),
        // Labelled an image, but the bytes are not one.
        (
            json!({"data_url": data_url("image/png", b"<svg onload=alert(1)>")}),
            StatusCode::BAD_REQUEST,
        ),
    ];
    for (body, want) in cases {
        let (st, v) = post_image(&srv, body.clone(), true).await;
        assert_eq!(st, want, "{body}: {v}");
        assert!(v["detail"].is_string(), "{v}");
    }
    let (st, _) = post_image(&srv, json!({"data_url": data_url("image/png", PNG)}), false).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert!(stored_images(&srv).is_empty(), "{:?}", stored_images(&srv));
}

fn script_write(srv: &Srv) {
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("write_bytes".into(), (true, "ok".into()));
}

fn writes(srv: &Srv) -> Vec<(String, Value)> {
    srv.daemon
        .execs()
        .into_iter()
        .filter(|(_, tool, _)| tool == "write_bytes")
        .map(|(session, _, args)| (session, args))
        .collect()
}

#[tokio::test]
async fn a_file_is_staged_in_the_session_workspace() {
    let srv = start(vec![]).await;
    script_write(&srv);
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    let name = "0F0E0D0C-1111-2222-3333-444455556666-my report.pdf";
    let r = call(
        &mut c,
        1,
        "file.attach",
        json!({"session_id": rt, "name": name, "data_url": data_url("application/pdf", b"%PDF-1.4 hi")}),
    )
    .await;
    let res = &r["result"];
    assert_eq!(res["attached"], true, "{r}");
    assert_eq!(res["uploaded"], true);
    let stored_name = "0F0E0D0C-1111-2222-3333-444455556666-my_report.pdf";
    assert_eq!(res["name"], stored_name);
    assert_eq!(res["ref_path"], format!("uploads/{stored_name}"));
    assert_eq!(res["ref_text"], format!("@file:uploads/{stored_name}"));
    assert_eq!(
        res["path"],
        format!("/workspace/{stored}/uploads/{stored_name}")
    );

    // One `write_bytes`, in this session's workspace, with the bytes as they came.
    let w = writes(&srv);
    assert_eq!(w.len(), 1, "{w:?}");
    assert_eq!(w[0].0, "p_default");
    assert_eq!(w[0].1["path"], format!("@workspace/uploads/{stored_name}"));
    assert_eq!(w[0].1["total"], 11);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(w[0].1["data"].as_str().unwrap())
            .unwrap(),
        b"%PDF-1.4 hi"
    );
}

#[tokio::test]
async fn a_name_cannot_leave_the_uploads_folder() {
    let srv = start(vec![]).await;
    script_write(&srv);
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let r = call(
        &mut c,
        1,
        "file.attach",
        json!({"session_id": rt, "name": "../../etc/cron.d/x", "data_url": data_url("text/plain", b"x")}),
    )
    .await;
    assert_eq!(r["result"]["ref_path"], "uploads/x", "{r}");
    assert_eq!(writes(&srv)[0].1["path"], "@workspace/uploads/x");
    // No name: a fixed one.
    let r = call(
        &mut c,
        2,
        "file.attach",
        json!({"session_id": rt, "data_url": data_url("text/plain", b"x")}),
    )
    .await;
    assert_eq!(r["result"]["ref_path"], "uploads/attachment", "{r}");
}

#[tokio::test]
async fn a_file_that_cannot_be_staged_says_why_and_writes_nothing() {
    let srv = start(vec![]).await;
    script_write(&srv);
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    let ok = data_url("text/plain", b"x");

    let code = |r: &Value| {
        r["error"]["code"]
            .as_i64()
            .unwrap_or_else(|| panic!("no error in {r}"))
    };
    // Neither bytes nor a host path: nothing to stage.
    let r = call(
        &mut c,
        1,
        "file.attach",
        json!({"session_id": rt, "name": "a"}),
    )
    .await;
    assert_eq!(code(&r), 4015, "{r}");
    let r = call(
        &mut c,
        2,
        "file.attach",
        json!({"session_id": rt, "path": "/etc/passwd"}),
    )
    .await;
    assert_eq!(code(&r), 4015, "a host path is never read: {r}");
    let r = call(
        &mut c,
        3,
        "file.attach",
        json!({"session_id": rt, "data_url": "data:text/plain;base64,@@@"}),
    )
    .await;
    assert_eq!(code(&r), 5028, "{r}");
    let r = call(
        &mut c,
        4,
        "file.attach",
        json!({"session_id": "nope", "name": "a", "data_url": ok}),
    )
    .await;
    assert_eq!(code(&r), 4001, "{r}");
    // Past the daemon's 10 MiB: a clean error, not a dropped connection, and nothing written.
    let big = data_url("application/octet-stream", &vec![7u8; 10 * 1024 * 1024 + 1]);
    let r = call(
        &mut c,
        5,
        "file.attach",
        json!({"session_id": rt, "name": "big", "data_url": big}),
    )
    .await;
    assert_eq!(code(&r), 4013, "{r}");
    assert!(writes(&srv).is_empty(), "{:?}", writes(&srv));
}

#[tokio::test]
async fn a_file_of_several_megabytes_goes_through_in_chunks() {
    let srv = start(vec![]).await;
    script_write(&srv);
    let mut c = connect(&srv).await;
    let (rt, _stored) = create(&mut c).await;
    // 5 MiB: its base64 text is above the 4 MiB the transport used to take.
    let data = vec![42u8; 5 * 1024 * 1024];
    let r = call(
        &mut c,
        1,
        "file.attach",
        json!({"session_id": rt, "name": "five", "data_url": data_url("application/octet-stream", &data)}),
    )
    .await;
    assert_eq!(r["result"]["attached"], true, "{r}");
    let w = writes(&srv);
    assert!(w.len() >= 20, "{} chunks", w.len());
    let sent: usize = w
        .iter()
        .map(|(_, a)| {
            base64::engine::general_purpose::STANDARD
                .decode(a["data"].as_str().unwrap())
                .unwrap()
                .len()
        })
        .sum();
    assert_eq!(sent, data.len());
}
