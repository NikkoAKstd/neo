//! Import depuis un autre agent : aperçu, application non destructive, secrets retenus.

mod support;

use std::io::Write;

use axum::body::Body;
use axum::http::{header, Request};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = zip::write::SimpleFileOptions::default();
    for (n, c) in files {
        w.start_file(*n, o).unwrap();
        w.write_all(c.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

async fn post(srv: &Srv, uri: &str, body: Vec<u8>) -> (u16, Value) {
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
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(body))
        .unwrap();
    let resp = router(srv.state.clone()).oneshot(req).await.unwrap();
    let st = resp.status().as_u16();
    let b = resp.into_body().collect().await.unwrap().to_bytes();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

#[tokio::test]
async fn preview_changes_nothing_and_apply_keeps_what_exists() {
    let srv = start(vec![]).await;
    let home = srv._dir.path().to_path_buf();
    std::fs::create_dir_all(home.join("skills/devops/old")).unwrap();
    std::fs::write(home.join("skills/devops/old/SKILL.md"), "mine").unwrap();
    let z = zip_of(&[
        (".neo/SOUL.md", "Tu es un pirate."),
        (".neo/skills/devops/old/SKILL.md", "theirs"),
        (
            ".neo/skills/devops/fresh/SKILL.md",
            "---\nname: fresh\n---\nhello",
        ),
        (
            ".neo/skills/leak/SKILL.md",
            "key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789",
        ),
        (".neo/.env", "TOKEN=1"),
        ("../evil/SOUL.md", "x"),
    ]);
    let (st, r) = post(&srv, "/api/import/preview", z.clone()).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["counts"]["new"], 2, "{r}");
    assert_eq!(r["counts"]["exists"], 1, "{r}");
    assert_eq!(r["counts"]["secret"], 1, "{r}");
    assert!(!home.join("skills/devops/fresh").exists());

    let (st, r) = post(&srv, "/api/import/apply", z.clone()).await;
    assert_eq!(st, 200, "{r}");
    assert_eq!(r["written"], 2, "{r}");
    assert_eq!(
        std::fs::read_to_string(home.join("skills/devops/old/SKILL.md")).unwrap(),
        "mine"
    );
    assert!(home.join("skills/devops/fresh/SKILL.md").exists());
    assert!(!home.join("skills/leak").exists());
    assert_eq!(
        std::fs::read_to_string(home.join("SOUL.md")).unwrap(),
        "Tu es un pirate."
    );

    // second run: everything exists now
    let (_, r) = post(&srv, "/api/import/apply", z).await;
    assert_eq!(r["written"], 0, "{r}");

    let (st, _) = post(&srv, "/api/import/preview", b"not a zip".to_vec()).await;
    assert_eq!(st, 400);
}
