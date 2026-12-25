//! `/api/fs/read-data-url` et `/api/fs/download`, de bout en bout : le serveur parle à un
//! VRAI démon (`DaemonRunner`) qui lit de vrais fichiers (Linux : `openat2`).
//!
//! `U:` = cas repris de l'upstream (`hermes_cli/web_routers/files.py` : forme `{dataUrl}`, limite de
//! 16 Mio, `Content-Disposition` du téléchargement, fichiers sensibles) ; `R:` = propre à
//! neo (types actifs, sniffing, confinement).
#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use base64::Engine;
use http_body_util::BodyExt;
use neo_core::roots::{RootMode, RootSpec};
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::FakeLlm;
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::server::{serve as serve_daemon, ServerCaps};
use neo_tools::daemon::workspace::{HostRoots, WorkspaceRoot};
use neo_tools::daemon::DaemonRunner;
use serde_json::Value;
use support::*;
use tokio::net::UnixListener;
use tower::ServiceExt;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDRxxxxxxxx";

struct Real {
    srv: Srv,
    tmp: tempfile::TempDir,
    sid: String,
}

impl Real {
    fn ws(&self, rel: &str) -> std::path::PathBuf {
        let p = self.tmp.path().join("ws").join("p_default").join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    }
    fn host(&self, root: &str, rel: &str) -> std::path::PathBuf {
        let p = self.tmp.path().join(root).join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    }
}

async fn start_real() -> Real {
    let tmp = tempfile::tempdir().unwrap();
    for d in ["projects", "docs"] {
        fs::create_dir(tmp.path().join(d)).unwrap();
    }
    let ws = tmp.path().join("ws");
    let specs = vec![
        RootSpec {
            name: "projects".into(),
            path: tmp.path().join("projects").to_str().unwrap().into(),
            mode: RootMode::Rw,
        },
        RootSpec {
            name: "docs".into(),
            path: tmp.path().join("docs").to_str().unwrap().into(),
            mode: RootMode::Ro,
        },
    ];
    let (host, _) = HostRoots::open(&specs, 1 << 30, Some(&ws));
    let root = Arc::new(
        WorkspaceRoot::open(&ws, 1 << 30)
            .unwrap()
            .with_host_roots(host),
    );
    let sock = tmp.path().join("t.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(serve_daemon(
        listener,
        Arc::new(DaemonRunner::new(root, ws, None)),
        ServerCaps::default(),
    ));
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeLlm::start_routed(vec![]);
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    cfg.tools.roots = specs;
    let client = Arc::new(ToolClient::connect(&sock, ClientCaps::default()));
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client.is_available() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("daemon reachable");
    let state = AppState::build_with_tools(store, Arc::new(cfg), dir.path(), Some(client));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    let srv = Srv {
        addr,
        state: state.clone(),
        daemon: Daemon::start(),
        fake,
        _dir: dir,
    };
    let mut c = connect(&srv).await;
    let (_, sid) = create(&mut c).await;
    Real { srv, tmp, sid }
}

async fn raw(srv: &Srv, method: &str, uri: &str, auth: bool) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method(method).uri(uri);
    if auth {
        let token = srv
            .state
            .auth
            .tokens
            .issue(LOGIN, now())
            .await
            .unwrap()
            .access;
        req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let resp = router(AppState::clone(&srv.state))
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, bytes.to_vec())
}

async fn data_url(r: &Real, uri: &str) -> (StatusCode, HeaderMap, Value) {
    let (st, h, b) = raw(&r.srv, "GET", uri, true).await;
    (st, h, serde_json::from_slice(&b).unwrap_or(Value::Null))
}

fn decode(url: &Value) -> (String, Vec<u8>) {
    let s = url["dataUrl"].as_str().expect("dataUrl");
    let rest = s.strip_prefix("data:").unwrap();
    let (mime, b64) = rest.split_once(";base64,").unwrap();
    (
        mime.to_owned(),
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap(),
    )
}

fn blob(n: usize) -> Vec<u8> {
    let mut v = PNG.to_vec();
    v.extend((0..n).map(|i| (i.wrapping_mul(2654435761) >> 9) as u8));
    v
}

// ------------------------------------------------------------------ read-data-url

#[tokio::test]
async fn u_read_data_url_returns_the_data_url_of_a_workspace_image() {
    let r = start_real().await;
    let data = blob(700_000); // plusieurs tranches du démon
    fs::write(r.ws("img/a.png"), &data).unwrap();
    let uri = format!("/api/fs/read-data-url?path=/workspace/{}/img/a.png", r.sid);
    let (st, h, v) = data_url(&r, &uri).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let (mime, bytes) = decode(&v);
    assert_eq!(mime, "image/png");
    assert_eq!(bytes, data);
    assert_eq!(h[header::CACHE_CONTROL], "private, no-cache");
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    // La forme `/workspace/<rel>` avec `session_id` aussi.
    let uri = format!(
        "/api/fs/read-data-url?path=/workspace/img/a.png&session_id={}",
        r.sid
    );
    let (st, _, v) = data_url(&r, &uri).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(decode(&v).1, data);
}

#[tokio::test]
async fn r_active_and_lying_files_never_get_a_dangerous_type() {
    let r = start_real().await;
    let cases: [(&str, &[u8], &str); 8] = [
        (
            "p.html",
            b"<html><script>alert(1)</script></html>",
            "text/plain",
        ),
        (
            "p.svg",
            b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>",
            "text/plain",
        ),
        ("p.xml", b"<?xml version='1.0'?><a/>", "text/plain"),
        ("p.js", b"alert(1)", "text/plain"),
        // Extension d'image, contenu de page.
        ("evil.png", b"<html><body onload=alert(1)>", "text/plain"),
        // Extension d'image, octets quelconques.
        ("junk.png", b"just some bytes", "application/octet-stream"),
        // Les octets font foi.
        ("really-a-png.txt", PNG, "image/png"),
        // Une extension de texte reste du texte.
        ("n.md", b"# title", "text/markdown"),
    ];
    for (name, body, want) in cases {
        fs::write(r.ws(name), body).unwrap();
        let uri = format!("/api/fs/read-data-url?path=/workspace/{}/{name}", r.sid);
        let (st, h, v) = data_url(&r, &uri).await;
        assert_eq!(st, StatusCode::OK, "{name}");
        let (mime, bytes) = decode(&v);
        assert_eq!(mime, want, "{name}");
        assert_eq!(bytes, body, "{name}");
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    }
}

#[tokio::test]
async fn u_a_file_over_16_mib_is_413_and_missing_or_odd_targets_are_refused() {
    let r = start_real().await;
    // Fichier creux : pas de disque consommé.
    let big = fs::File::create(r.ws("big.png")).unwrap();
    big.set_len(16 * 1024 * 1024 + 1).unwrap();
    let uri = format!("/api/fs/read-data-url?path=/workspace/{}/big.png", r.sid);
    let (st, _, v) = data_url(&r, &uri).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE, "{v}");
    // Exactement 16 Mio : permis.
    big.set_len(16 * 1024 * 1024).unwrap();
    let (st, _, v) = data_url(&r, &uri).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    // Plus que la borne du démon (20 Mio) : 413 aussi.
    big.set_len(25 * 1024 * 1024).unwrap();
    let (st, _, _) = data_url(&r, &uri).await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    // Absent.
    let uri = format!("/api/fs/read-data-url?path=/workspace/{}/nope.png", r.sid);
    assert_eq!(data_url(&r, &uri).await.0, StatusCode::NOT_FOUND);
    // Dossier, lien symbolique, fichier spécial : jamais 200.
    fs::create_dir_all(r.ws("d/x")).unwrap();
    fs::write(r.ws("real.png"), PNG).unwrap();
    std::os::unix::fs::symlink(r.ws("real.png"), r.ws("ln.png")).unwrap();
    for name in ["d", "ln.png"] {
        let uri = format!("/api/fs/read-data-url?path=/workspace/{}/{name}", r.sid);
        let st = data_url(&r, &uri).await.0;
        assert!(st.is_client_error(), "{name}: {st}");
    }
    // Chemins hors de l'espace de travail, `..`, paramètre manquant, session inconnue.
    for uri in [
        "/api/fs/read-data-url?path=/etc/passwd".to_string(),
        format!("/api/fs/read-data-url?path=/workspace/{}/../x.png", r.sid),
        "/api/fs/read-data-url".to_string(),
        "/api/fs/read-data-url?path=/workspace/a.png&session_id=nosuchsession".to_string(),
    ] {
        let st = data_url(&r, &uri).await.0;
        assert!(
            st == StatusCode::NOT_FOUND || st == StatusCode::BAD_REQUEST,
            "{uri}: {st}"
        );
    }
}

#[tokio::test]
async fn r_host_roots_are_served_with_the_same_guarantees() {
    let r = start_real().await;
    fs::write(r.host("projects", "pics/a.png"), PNG).unwrap();
    fs::write(r.host("docs", "d.png"), PNG).unwrap();
    for path in [
        "@projects/pics/a.png",
        "/host/projects/pics/a.png",
        "@docs/d.png",
    ] {
        let (st, _, v) = data_url(&r, &format!("/api/fs/read-data-url?path={path}")).await;
        assert_eq!(st, StatusCode::OK, "{path}: {v}");
        assert_eq!(decode(&v).1, PNG);
    }
    // Fichiers sensibles (U: liste de refus) : 403, même présents.
    for rel in [".ssh/id_rsa", ".env", ".aws/credentials"] {
        fs::write(r.host("projects", rel), b"SECRET").unwrap();
        let (st, _, v) = data_url(&r, &format!("/api/fs/read-data-url?path=@projects/{rel}")).await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{rel}: {v}");
        assert!(!v.to_string().contains("SECRET"));
        let (st, _, b) = raw(
            &r.srv,
            "GET",
            &format!("/api/fs/download?path=@projects/{rel}"),
            true,
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN, "{rel}");
        assert!(!String::from_utf8_lossy(&b).contains("SECRET"));
    }
    // Un lien dans une racine n'est jamais suivi.
    fs::write(r.host("docs", "target.png"), PNG).unwrap();
    std::os::unix::fs::symlink(r.host("docs", "target.png"), r.host("docs", "link.png")).unwrap();
    let (st, _, _) = data_url(&r, "/api/fs/read-data-url?path=@docs/link.png").await;
    assert!(st.is_client_error());
    // Racine inconnue : comme un chemin hors de l'espace de travail.
    let (st, _, _) = data_url(&r, "/api/fs/read-data-url?path=@nope/a.png").await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    // La racine elle-même n'est pas un fichier.
    let (st, _, _) = data_url(&r, "/api/fs/read-data-url?path=@projects").await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

// ------------------------------------------------------------------ download

#[tokio::test]
async fn u_download_is_an_attachment_with_a_safe_type() {
    let r = start_real().await;
    let data = blob(300_000);
    fs::write(r.ws("out/report.png"), &data).unwrap();
    let uri = format!("/api/fs/download?path=/workspace/{}/out/report.png", r.sid);
    let (st, h, body) = raw(&r.srv, "GET", &uri, true).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body, data);
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    let disp = h[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert_eq!(
        disp,
        "attachment; filename=\"report.png\"; filename*=UTF-8''report.png"
    );
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_eq!(
        h[header::CONTENT_SECURITY_POLICY],
        "sandbox; default-src 'none'"
    );
    assert_eq!(h[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        h[header::CONTENT_LENGTH].to_str().unwrap(),
        data.len().to_string()
    );
    // Un PDF reste un PDF.
    fs::write(r.ws("c.pdf"), b"%PDF-1.7\n%\xE2\xE3").unwrap();
    let (_, h, _) = raw(
        &r.srv,
        "GET",
        &format!("/api/fs/download?path=/workspace/{}/c.pdf", r.sid),
        true,
    )
    .await;
    assert_eq!(h[header::CONTENT_TYPE], "application/pdf");
}

#[tokio::test]
async fn r_download_never_serves_html_or_svg_as_a_page() {
    let r = start_real().await;
    for (name, body) in [
        ("x.html", &b"<html><script>alert(1)</script>"[..]),
        ("x.svg", b"<svg onload=alert(1)>"),
        ("x.xhtml", b"<x/>"),
        ("lying.png", b"<!doctype html><p>"),
        ("noext", b"<script>alert(1)</script>"),
    ] {
        fs::write(r.ws(name), body).unwrap();
        let (st, h, b) = raw(
            &r.srv,
            "GET",
            &format!("/api/fs/download?path=/workspace/{}/{name}", r.sid),
            true,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{name}");
        assert_eq!(
            h[header::CONTENT_TYPE],
            "application/octet-stream",
            "{name}"
        );
        assert!(h[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment;"));
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(b, body);
    }
}

#[tokio::test]
async fn r_download_file_names_are_sanitised() {
    let r = start_real().await;
    // Nom Unicode : forme étendue en pourcent-encodage, repli ASCII.
    fs::write(r.ws("rapport é€.txt"), b"x").unwrap();
    let (_, h, _) = raw(
        &r.srv,
        "GET",
        &format!(
            "/api/fs/download?path=/workspace/{}/rapport%20%C3%A9%E2%82%AC.txt",
            r.sid
        ),
        true,
    )
    .await;
    let disp = h[header::CONTENT_DISPOSITION].to_str().unwrap().to_owned();
    assert_eq!(
        disp,
        "attachment; filename=\"rapport __.txt\"; filename*=UTF-8''rapport%20%C3%A9%E2%82%AC.txt"
    );
    // Guillemet et retour à la ligne dans le nom : retirés (pas de forgerie d'en-tête).
    fs::write(r.ws("a\"b\r\nX-Evil: 1.txt"), b"x").unwrap();
    let (st, h, _) = raw(
        &r.srv,
        "GET",
        &format!(
            "/api/fs/download?path=/workspace/{}/a%22b%0D%0AX-Evil%3A%201.txt",
            r.sid
        ),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(h.get("x-evil").is_none());
    let disp = h[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(!disp.contains('\r') && !disp.contains('\n'));
    assert!(
        disp.starts_with("attachment; filename=\"abX-Evil: 1.txt\""),
        "{disp}"
    );
}

#[tokio::test]
async fn u_download_head_has_no_body_and_unknown_files_are_404() {
    let r = start_real().await;
    fs::write(r.ws("a.png"), PNG).unwrap();
    let (st, h, b) = raw(
        &r.srv,
        "HEAD",
        &format!("/api/fs/download?path=/workspace/{}/a.png", r.sid),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert!(b.is_empty());
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    let (st, _, _) = raw(
        &r.srv,
        "GET",
        &format!("/api/fs/download?path=/workspace/{}/missing", r.sid),
        true,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn u_both_routes_need_a_token() {
    let r = start_real().await;
    fs::write(r.ws("a.png"), PNG).unwrap();
    for uri in [
        format!("/api/fs/read-data-url?path=/workspace/{}/a.png", r.sid),
        format!("/api/fs/download?path=/workspace/{}/a.png", r.sid),
    ] {
        let (st, _, b) = raw(&r.srv, "GET", &uri, false).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{uri}");
        assert!(!b.starts_with(b"\x89PNG"));
    }
}
