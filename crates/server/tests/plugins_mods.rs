//! Mods d'interface : `GET /api/dashboard/mods` ne sert que les mods des plugins ACTIFS, après
//! validation contre la liste blanche ; une partie invalide est écartée avec sa raison, sans retirer les autres.
#![cfg(unix)]

mod support;

use std::fs;
use std::path::Path;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

fn mod_plugin(data: &Path, name: &str, manifest: &str, files: &[(&str, &str)]) {
    let d = data.join("plugins").join(name);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("plugin.yaml"), manifest).unwrap();
    for (f, t) in files {
        fs::write(d.join(f), t).unwrap();
    }
}

async fn get(srv: &Srv, auth: bool) -> (StatusCode, Value) {
    let mut req = Request::builder().uri("/api/dashboard/mods");
    if auth {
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
    let r = router(srv.state.clone())
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let s = r.status();
    let b = r.into_body().collect().await.unwrap().to_bytes();
    (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

const MANIFEST: &str = "name: nuit\nversion: 1.0.0\ndescription: Un mod\nmod:\n  theme: theme.json\n  status: status.json\n  toasts: toasts.json\n";
const THEME: &str =
    r##"{"dark": {"accent": "#33ccff"}, "light": {"accent": "oklch(0.55 0.15 230)"}}"##;

#[tokio::test]
async fn needs_a_token() {
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |_| {}).await;
    assert_eq!(get(&srv, false).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_installed_mod_is_not_served_until_it_is_active() {
    let dir = tempfile::tempdir().unwrap();
    mod_plugin(dir.path(), "nuit", MANIFEST, &[("theme.json", THEME)]);
    let srv = start_in(dir, vec![], |_| {}).await;
    let (s, v) = get(&srv, true).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["mods"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn an_active_mod_is_validated_part_by_part() {
    let dir = tempfile::tempdir().unwrap();
    mod_plugin(
        dir.path(),
        "nuit",
        MANIFEST,
        &[
            ("theme.json", THEME),
            ("status.json", r#"{"template": "{model} · {context_pct}%"}"#),
            // Une couleur qui tente d'injecter du CSS : la partie est écartée.
            (
                "toasts.json",
                r#"{"rules": [{"on": "keypress", "message": "x"}]}"#,
            ),
        ],
    );
    let srv = start_in(dir, vec![], |c| c.plugins.enabled = vec!["nuit".into()]).await;
    let (_, v) = get(&srv, true).await;
    let m = &v["mods"][0];
    assert_eq!(m["name"], "nuit");
    assert_eq!(m["theme"]["dark"]["accent"], "#33ccff");
    assert_eq!(m["status"]["template"], "{model} · {context_pct}%");
    assert!(m["toasts"].is_null());
    assert_eq!(m["problems"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_hostile_theme_never_reaches_the_browser() {
    let dir = tempfile::tempdir().unwrap();
    mod_plugin(
        dir.path(),
        "nuit",
        "name: nuit\nversion: 1.0.0\ndescription: x\nmod:\n  theme: theme.json\n",
        &[(
            "theme.json",
            r#"{"dark": {"accent": "url(https://evil.example/x)"}}"#,
        )],
    );
    let srv = start_in(dir, vec![], |c| c.plugins.enabled = vec!["nuit".into()]).await;
    let (_, v) = get(&srv, true).await;
    assert!(v["mods"][0]["theme"].is_null());
    assert!(!v.to_string().contains("evil.example"));
}

#[tokio::test]
async fn a_bad_mod_section_makes_the_manifest_invalid() {
    let dir = tempfile::tempdir().unwrap();
    // Un chemin qui sort du dossier, puis une clé inconnue : le manifeste est refusé, rien n'est servi.
    mod_plugin(
        dir.path(),
        "a",
        "name: a\nversion: 1\ndescription: x\nmod:\n  theme: ../x.json\n",
        &[],
    );
    mod_plugin(
        dir.path(),
        "b",
        "name: b\nversion: 1\ndescription: x\nmod:\n  script: x.js\n",
        &[],
    );
    let srv = start_in(dir, vec![], |c| {
        c.plugins.enabled = vec!["a".into(), "b".into()]
    })
    .await;
    let (_, v) = get(&srv, true).await;
    assert_eq!(v["mods"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn an_installed_inactive_mod_can_be_previewed_but_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    mod_plugin(dir.path(), "nuit", MANIFEST, &[("theme.json", THEME)]);
    mod_plugin(
        dir.path(),
        "plain",
        "name: plain\nversion: 1\ndescription: x\nskills: skills\n",
        &[],
    );
    let srv = start_in(dir, vec![], |_| {}).await;
    let t = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let call = |uri: &'static str, auth: bool| {
        let app = router(srv.state.clone());
        let t = t.clone();
        async move {
            let mut req = Request::builder().uri(uri);
            if auth {
                req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
            }
            let r = app.oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
            let s = r.status();
            let b = r.into_body().collect().await.unwrap().to_bytes();
            (
                s,
                serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null),
            )
        }
    };
    let (s, v) = call("/api/dashboard/agent-plugins/nuit/mod", true).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["theme"]["dark"]["accent"], "#33ccff");
    // L'aperçu n'active rien : la liste des mods actifs reste vide.
    assert_eq!(get(&srv, true).await.1["mods"].as_array().unwrap().len(), 0);
    assert_eq!(
        call("/api/dashboard/agent-plugins/plain/mod", true).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call("/api/dashboard/agent-plugins/absent/mod", true)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call("/api/dashboard/agent-plugins/nuit/mod", false).await.0,
        StatusCode::UNAUTHORIZED
    );
}
