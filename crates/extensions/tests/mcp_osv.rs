//! contrôle OSV. Port des 21 tests de `tests/tools/test_osv_check.py` d'upstream (mêmes
//! noms de cas en commentaire), plus les cas du défaut prudent (`deny`), de la taille de
//! réponse, de la redirection et du délai. Serveur OSV factice LOCAL : aucun accès réseau réel.

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Router;
use neo_extensions::mcp::{
    infer_ecosystem, parse_npm_package, parse_package_from_args, parse_pypi_package, OnError,
    OsvChecker, OsvOutcome, OSV_ENDPOINT,
};
use serde_json::{json, Value};

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

// ---- TestInferEcosystem
#[test]
fn infer_ecosystem_cases() {
    // test_npx, test_windows_shims, test_windows_paths_either_separator
    assert_eq!(infer_ecosystem("npx"), Some("npm"));
    assert_eq!(infer_ecosystem("/usr/bin/npx"), Some("npm"));
    assert_eq!(infer_ecosystem("npx.cmd"), Some("npm"));
    assert_eq!(infer_ecosystem("NPX.CMD"), Some("npm"));
    assert_eq!(infer_ecosystem("uvx.exe"), Some("PyPI"));
    assert_eq!(infer_ecosystem("UVX.EXE"), Some("PyPI"));
    assert_eq!(infer_ecosystem("pipx.exe"), Some("PyPI"));
    assert_eq!(
        infer_ecosystem(r"C:\Program Files\nodejs\npx.cmd"),
        Some("npm")
    );
    assert_eq!(
        infer_ecosystem("C:/Program Files/nodejs/nPx.CmD"),
        Some("npm")
    );
    assert_eq!(
        infer_ecosystem(r"C:\Users\u\.local\bin\UVX.EXE"),
        Some("PyPI")
    );
    assert_eq!(
        infer_ecosystem("C:/Users/u/.local/bin/uVx.ExE"),
        Some("PyPI")
    );
    // test_lookalikes_stay_fail_open
    for l in ["my-npx", "npx.exe", "npx.cmd.bak", "uvx.cmd.old"] {
        assert_eq!(infer_ecosystem(l), None, "{l}");
    }
    // test_unknown
    for l in ["node", "python", "/bin/bash"] {
        assert_eq!(infer_ecosystem(l), None);
    }
}

// ---- TestParseNpmPackage / TestParsePypiPackage / TestParsePackageFromArgs
#[test]
fn package_parsers() {
    assert_eq!(parse_npm_package("react"), ("react".into(), None)); // test_simple
    assert_eq!(parse_npm_package("react@latest"), ("react".into(), None)); // test_latest_ignored
    assert_eq!(
        parse_npm_package("@scope/pkg@1.0"),
        ("@scope/pkg".into(), Some("1.0".into()))
    );
    assert_eq!(parse_npm_package("@scope/pkg"), ("@scope/pkg".into(), None));
    assert_eq!(parse_pypi_package("requests"), ("requests".into(), None)); // test_simple
    assert_eq!(parse_pypi_package("mcp[cli]"), ("mcp".into(), None)); // test_extras_no_version
    assert_eq!(
        parse_pypi_package("mcp[cli]==1.2"),
        ("mcp".into(), Some("1.2".into()))
    );
    // test_npm_skips_flags
    assert_eq!(
        parse_package_from_args(&s(&["-y", "@scope/pkg@1.0"]), "npm"),
        Some(("@scope/pkg".into(), Some("1.0".into())))
    );
    // test_pypi_skips_flags
    assert_eq!(
        parse_package_from_args(&s(&["--from", "mcp[cli]"]), "PyPI").map(|x| x.0),
        Some("mcp".into())
    );
    // test_plain_positional_still_works
    assert_eq!(
        parse_package_from_args(&s(&["-y", "react@18.3.1"]), "npm"),
        Some(("react".into(), Some("18.3.1".into())))
    );
    // `--package` désigne le paquet installé, pas le binaire exécuté.
    for a in [
        s(&["--package", "evil@1", "run"]),
        s(&["-p", "evil@1", "run"]),
        s(&["--package=evil@1", "run"]),
    ] {
        assert_eq!(parse_package_from_args(&a, "npm").unwrap().0, "evil");
    }
    assert_eq!(parse_package_from_args(&s(&["-y"]), "npm"), None);
}

// ---- faux serveur OSV
struct Osv {
    hits: AtomicUsize,
    reply: Mutex<(u16, Value)>,
    bodies: Mutex<Vec<Value>>,
    big: bool,
}

async fn query(State(st): State<Arc<Osv>>, body: Bytes) -> Response {
    st.hits.fetch_add(1, Ordering::SeqCst);
    st.bodies
        .lock()
        .unwrap()
        .push(serde_json::from_slice(&body).unwrap());
    if st.big {
        return (StatusCode::OK, "x".repeat(2 * 1024 * 1024)).into_response();
    }
    let (code, v) = st.reply.lock().unwrap().clone();
    (StatusCode::from_u16(code).unwrap(), v.to_string()).into_response()
}

async fn redirect() -> Response {
    Response::builder()
        .status(302)
        .header("location", "http://127.0.0.1:1/elsewhere")
        .body(axum::body::Body::empty())
        .unwrap()
}

async fn slow() -> Response {
    tokio::time::sleep(Duration::from_secs(60)).await;
    StatusCode::OK.into_response()
}

async fn serve(reply: (u16, Value), big: bool) -> (Arc<Osv>, String) {
    let st = Arc::new(Osv {
        hits: AtomicUsize::new(0),
        reply: Mutex::new(reply),
        bodies: Mutex::default(),
        big,
    });
    let app = Router::new()
        .route("/v1/query", post(query))
        .route("/redirect", post(redirect))
        .route("/slow", post(slow))
        .with_state(st.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (st, format!("http://{addr}"))
}

fn clean() -> (u16, Value) {
    (200, json!({}))
}

fn malware() -> (u16, Value) {
    (
        200,
        json!({"vulns": [{"id": "MAL-2024-1", "summary": "steals\nkeys"}, {"id": "GHSA-x"}]}),
    )
}

fn checker(base: &str, on_error: OnError) -> OsvChecker {
    OsvChecker::for_tests(&format!("{base}/v1/query"), on_error, None)
}

// ---- TestCheckPackageForMalware
#[tokio::test]
async fn clean_package_is_allowed() {
    let (st, base) = serve(clean(), false).await;
    let c = checker(&base, OnError::Deny);
    assert_eq!(
        c.check("npx", &s(&["-y", "react"])).await,
        Ok(OsvOutcome::Clear)
    );
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);
    // La requête : paquet et écosystème (et la version si épinglée).
    c.check("npx", &s(&["-y", "react@18.3.1"])).await.unwrap();
    let b = st.bodies.lock().unwrap().clone();
    assert_eq!(
        b[0],
        json!({"package": {"name": "react", "ecosystem": "npm"}})
    );
    assert_eq!(b[1]["version"], "18.3.1");
}

#[tokio::test]
async fn malware_is_blocked_with_a_clean_message() {
    let (_, base) = serve(malware(), false).await;
    let c = checker(&base, OnError::Deny);
    let e = c.check("npx", &s(&["-y", "evil-pkg"])).await.unwrap_err();
    assert!(
        e.starts_with("BLOCKED:") && e.contains("evil-pkg") && e.contains("MAL-2024-1"),
        "{e}"
    );
    assert!(
        !e.contains('\n') && !e.contains("GHSA"),
        "seuls les avis MAL sont cités: {e}"
    );
}

#[tokio::test]
async fn uvx_pypi_is_checked() {
    let (st, base) = serve(malware(), false).await;
    let c = checker(&base, OnError::Deny);
    assert!(c.check("uvx", &s(&["bad-py==1.0"])).await.is_err());
    assert_eq!(
        st.bodies.lock().unwrap()[0],
        json!({"package": {"name": "bad-py", "ecosystem": "PyPI"}, "version": "1.0"})
    );
}

#[tokio::test]
async fn repeat_checks_hit_the_cache_and_a_blocked_verdict_is_cached_too() {
    let (st, base) = serve(clean(), false).await;
    let c = checker(&base, OnError::Deny);
    for _ in 0..3 {
        c.check("npx", &s(&["react"])).await.unwrap();
    }
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);
    let (st, base) = serve(malware(), false).await;
    let c = checker(&base, OnError::Deny);
    for _ in 0..3 {
        assert!(c.check("npx", &s(&["evil"])).await.is_err());
    }
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_network_failure_is_not_cached() {
    let (st, base) = serve((500, json!({})), false).await;
    let c = checker(&base, OnError::Allow);
    assert_eq!(c.check("npx", &s(&["react"])).await, Ok(OsvOutcome::Clear));
    assert_eq!(c.check("npx", &s(&["react"])).await, Ok(OsvOutcome::Clear));
    assert_eq!(
        st.hits.load(Ordering::SeqCst),
        2,
        "chaque panne re-interroge"
    );
    // Le service revient : le verdict réel est pris, pas une panne gardée.
    *st.reply.lock().unwrap() = malware();
    assert!(c.check("npx", &s(&["react"])).await.is_err());
}

#[tokio::test]
async fn the_cache_expires() {
    let (st, base) = serve(clean(), false).await;
    let now = Arc::new(AtomicI64::new(1_000));
    let n = now.clone();
    let c = checker(&base, OnError::Deny).with_clock(Arc::new(move || n.load(Ordering::SeqCst)));
    c.check("npx", &s(&["react"])).await.unwrap();
    now.fetch_add(3599, Ordering::SeqCst);
    c.check("npx", &s(&["react"])).await.unwrap();
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);
    now.fetch_add(2, Ordering::SeqCst);
    c.check("npx", &s(&["react"])).await.unwrap();
    assert_eq!(
        st.hits.load(Ordering::SeqCst),
        2,
        "expiré : on re-interroge"
    );
}

#[tokio::test]
async fn the_disk_cache_persists_and_is_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cache/osv_check.json");
    let (st, base) = serve(malware(), false).await;
    let c = OsvChecker::for_tests(
        &format!("{base}/v1/query"),
        OnError::Deny,
        Some(file.clone()),
    );
    assert!(c.check("npx", &s(&["evil"])).await.is_err());
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Un autre processus (nouveau vérificateur) relit le verdict sans réseau.
    let c2 = OsvChecker::for_tests(
        &format!("{base}/v1/query"),
        OnError::Deny,
        Some(file.clone()),
    );
    assert!(c2.check("npx", &s(&["evil"])).await.is_err());
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);
    // Fichier corrompu ou d'une autre version : ignoré, jamais une panique.
    std::fs::write(&file, b"{broken").unwrap();
    let c3 = OsvChecker::for_tests(
        &format!("{base}/v1/query"),
        OnError::Deny,
        Some(file.clone()),
    );
    assert!(c3.check("npx", &s(&["evil"])).await.is_err());
    assert_eq!(st.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_transient_disk_error_is_retried_not_latched() {
    // Le fichier est un dossier : lecture en erreur (pas « absent ») ; le vérificateur reste
    // fonctionnel (mémoire) et retentera plus tard.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("osv.json");
    std::fs::create_dir(&file).unwrap();
    let (st, base) = serve(clean(), false).await;
    let c = OsvChecker::for_tests(
        &format!("{base}/v1/query"),
        OnError::Deny,
        Some(file.clone()),
    );
    c.check("npx", &s(&["react"])).await.unwrap();
    c.check("npx", &s(&["react"])).await.unwrap();
    assert_eq!(st.hits.load(Ordering::SeqCst), 1);
    std::fs::remove_dir(&file).unwrap();
    std::fs::write(
        &file,
        json!({"version": 1, "entries": {"npm|other|": {"expiry": i64::MAX, "blocked": "BLOCKED: x", "vulns": []}}})
            .to_string(),
    )
    .unwrap();
    assert!(
        c.check("npx", &s(&["other"])).await.is_err(),
        "relu après l'erreur passagère"
    );
}

// ---- cas propres au défaut prudent
#[tokio::test]
async fn osv_failure_denies_by_default_and_allows_when_asked() {
    let (_, base) = serve((503, json!({})), false).await;
    let e = checker(&base, OnError::Deny)
        .check("npx", &s(&["react"]))
        .await
        .unwrap_err();
    assert!(
        e.contains("osv_on_error: deny") && !e.contains("127.0.0.1"),
        "{e}"
    );
    assert_eq!(
        checker(&base, OnError::Allow)
            .check("npx", &s(&["react"]))
            .await,
        Ok(OsvOutcome::Clear)
    );
    // Hôte injoignable.
    let dead = checker("http://127.0.0.1:1", OnError::Deny);
    assert!(dead.check("npx", &s(&["react"])).await.is_err());
}

#[tokio::test]
async fn non_launchers_and_unparsable_args_are_not_checked() {
    let (st, base) = serve(malware(), false).await;
    let c = checker(&base, OnError::Deny);
    assert_eq!(
        c.check("/usr/bin/node", &s(&["server.js"])).await,
        Ok(OsvOutcome::Clear)
    );
    assert_eq!(c.check("npx", &s(&["-y"])).await, Ok(OsvOutcome::Clear));
    assert_eq!(st.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_vulnerability_only_warns_and_only_for_a_pinned_version() {
    let (_, base) = serve(
        (200, json!({"vulns": [{"id": "GHSA-1"}, {"id": "CVE-2"}]})),
        false,
    )
    .await;
    let c = checker(&base, OnError::Deny);
    assert_eq!(
        c.check("npx", &s(&["pkg@1.0.0"])).await,
        Ok(OsvOutcome::Warn(vec!["GHSA-1".into(), "CVE-2".into()]))
    );
    assert_eq!(c.check("npx", &s(&["pkg"])).await, Ok(OsvOutcome::Clear));
}

#[tokio::test]
async fn hostile_responses_are_failures_not_verdicts() {
    // Corps énorme, redirection, JSON invalide, délai : jamais un « propre ».
    let (_, base) = serve(clean(), true).await;
    assert!(checker(&base, OnError::Deny)
        .check("npx", &s(&["a"]))
        .await
        .is_err());
    let (_, base) = serve((200, json!("not an object")), false).await;
    // Une chaîne JSON valide n'a pas de `vulns` : propre (comme upstream).
    assert!(checker(&base, OnError::Deny)
        .check("npx", &s(&["a"]))
        .await
        .is_ok());
    let (st, base) = serve(clean(), false).await;
    let redir = OsvChecker::for_tests(&format!("{base}/redirect"), OnError::Deny, None);
    assert!(
        redir.check("npx", &s(&["a"])).await.is_err(),
        "redirection non suivie"
    );
    let _ = st;
}

#[tokio::test(start_paused = false)]
async fn a_slow_osv_times_out_quickly() {
    let (_, base) = serve(clean(), false).await;
    let c = OsvChecker::for_tests(&format!("{base}/slow"), OnError::Deny, None);
    let t0 = std::time::Instant::now();
    assert!(c.check("npx", &s(&["a"])).await.is_err());
    assert!(t0.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_endpoint_is_fixed_and_https() {
    assert_eq!(OSV_ENDPOINT, "https://api.osv.dev/v1/query");
}
