//! OAuth des serveurs MCP, contre un faux serveur d'autorisation scripté (aucun réseau).
//! Cas upstream repris : `test_mcp_oauth*` (jetons 0600, corruption, 201, redirect, état),
//! `test_mcp_oauth_manager` (rotation, rafraîchissement unique, 400 efface), `..._metadata`,
//! `..._issuer_binding`, `..._issuer_origin`, `..._missing_iss`, `..._callback_latch` (premier
//! retour gagne), `..._cold_load_expiry`, `test_mcp_dashboard_oauth` (un seul retour, flux),
//! `..._bidirectional` (enregistrement fabriqué refusé).
#![cfg(unix)]

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use neo_server::extensions::mcp_oauth::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const MCP: &str = "https://mcp.example.com/v1/mcp";
const AS: &str = "https://auth.example.com";
const REDIRECT_BASE: &str = "https://neo.example.ts.net";
const SECRET_TOKEN: &str = "tok-SECRET-access-0123456789";

type Handler = Arc<dyn Fn(&str, &str, Option<&str>) -> Result<(u16, Value), String> + Send + Sync>;

struct Fake {
    handler: Mutex<Handler>,
    log: Mutex<Vec<(String, String, String)>>,
    hosts: Mutex<Vec<Vec<String>>>,
}

impl Fake {
    fn new(h: Handler) -> Arc<Fake> {
        Arc::new(Fake {
            handler: Mutex::new(h),
            log: Mutex::default(),
            hosts: Mutex::default(),
        })
    }
    fn set(&self, h: Handler) {
        *self.handler.lock().unwrap() = h;
    }
    fn posts_to(&self, suffix: &str) -> Vec<String> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, u, _)| m == "POST" && u.ends_with(suffix))
            .map(|(_, _, b)| b.clone())
            .collect()
    }
}

#[async_trait]
impl OAuthHttp for Fake {
    async fn send(
        &self,
        method: &str,
        url: &str,
        body: Option<(String, Vec<u8>)>,
        allowed: &[String],
    ) -> Result<HttpOut, String> {
        let b = body.map(|(_, b)| String::from_utf8(b).unwrap());
        self.log
            .lock()
            .unwrap()
            .push((method.into(), url.into(), b.clone().unwrap_or_default()));
        self.hosts.lock().unwrap().push(allowed.to_vec());
        tokio::task::yield_now().await;
        let h = self.handler.lock().unwrap().clone();
        h(method, url, b.as_deref()).map(|(status, v)| HttpOut {
            status,
            body: v.to_string().into_bytes(),
        })
    }
}

fn good_meta() -> Handler {
    Arc::new(|m, u, body| match (m, u) {
        ("GET", u) if u.contains("oauth-protected-resource") => {
            Ok((200, json!({"resource": MCP, "authorization_servers": [AS]})))
        }
        ("GET", u) if u.contains("oauth-authorization-server") => Ok((
            200,
            json!({
                "issuer": AS,
                "authorization_endpoint": format!("{AS}/authorize"),
                "token_endpoint": format!("{AS}/token"),
                "registration_endpoint": format!("{AS}/register"),
                "revocation_endpoint": format!("{AS}/revoke"),
                "code_challenge_methods_supported": ["S256"],
            }),
        )),
        ("POST", u) if u.ends_with("/register") => {
            let v: Value = serde_json::from_str(body.unwrap()).unwrap();
            Ok((
                201,
                json!({"client_id": "cid-1", "redirect_uris": v["redirect_uris"]}),
            ))
        }
        ("POST", u) if u.ends_with("/token") => Ok((
            200,
            json!({"access_token": SECRET_TOKEN, "token_type": "Bearer",
                   "expires_in": 3600, "refresh_token": "ref-1"}),
        )),
        ("POST", u) if u.ends_with("/revoke") => Ok((200, json!({}))),
        _ => Ok((404, json!({}))),
    })
}

struct Rig {
    mgr: Arc<OAuthManager>,
    fake: Arc<Fake>,
    store: Arc<MemoryTokenStore>,
    now: Arc<AtomicI64>,
}

fn rig_with(cfg: OAuthConfig, h: Handler) -> Rig {
    let fake = Fake::new(h);
    let store = Arc::new(MemoryTokenStore::default());
    let now = Arc::new(AtomicI64::new(1_000_000));
    let n = now.clone();
    let mgr = Arc::new(
        OAuthManager::new(cfg, store.clone(), fake.clone())
            .for_tests(Arc::new(move || n.load(Ordering::SeqCst))),
    );
    Rig {
        mgr,
        fake,
        store,
        now,
    }
}

fn cfg() -> OAuthConfig {
    OAuthConfig {
        redirect_base: Some(REDIRECT_BASE.into()),
        allowed_hosts: vec!["auth.example.com".into()],
    }
}

fn rig() -> Rig {
    rig_with(cfg(), good_meta())
}

fn query(url: &str) -> std::collections::HashMap<String, String> {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

async fn authorized(r: &Rig) -> (AuthStart, String) {
    let a = r.mgr.begin("gh", MCP, "alice").await.unwrap();
    let state = query(&a.auth_url)["state"].clone();
    (a, state)
}

#[tokio::test]
async fn the_full_flow_discovers_registers_uses_pkce_and_stores_the_token() {
    let r = rig();
    let (a, state) = authorized(&r).await;
    let q = query(&a.auth_url);
    assert!(a.auth_url.starts_with(&format!("{AS}/authorize?")));
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], "cid-1");
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["resource"], MCP);
    assert_eq!(
        q["redirect_uri"],
        format!("{REDIRECT_BASE}/api/mcp/oauth/callback")
    );
    assert!(state.len() >= 40, "state de 256 bits");
    assert_eq!(a.expires_in, 600);
    // L'enregistrement dynamique est fait avec NOTRE adresse de retour et sans secret.
    let reg = r.fake.posts_to("/register");
    assert_eq!(reg.len(), 1);
    let reg: Value = serde_json::from_str(&reg[0]).unwrap();
    assert_eq!(reg["token_endpoint_auth_method"], "none");
    // Le retour : échange du code avec le vérificateur dont l'empreinte est le défi.
    assert!(!r.mgr.signed_in("gh"));
    let server = r
        .mgr
        .callback(&state, Some("the-code"), None, None)
        .await
        .unwrap();
    assert_eq!(server, "gh");
    let form = r.fake.posts_to("/token").pop().unwrap();
    let f: std::collections::HashMap<String, String> = url::form_urlencoded::parse(form.as_bytes())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    assert_eq!(f["grant_type"], "authorization_code");
    assert_eq!(f["code"], "the-code");
    assert_eq!(f["resource"], MCP);
    let want = URL_SAFE_NO_PAD.encode(Sha256::digest(f["code_verifier"].as_bytes()));
    assert_eq!(want, q["code_challenge"]);
    assert!(r.mgr.signed_in("gh"));
    assert_eq!(
        r.mgr.bearer("gh", false).await.as_deref(),
        Some(&*format!("Bearer {SECRET_TOKEN}"))
    );
    let v = r.mgr.flow(&a.flow_id, "alice").unwrap();
    assert_eq!(v.status, FlowStatus::Approved);
    // Les hôtes permis : celui du serveur MCP et celui que l'humain a déclaré, rien d'autre.
    for h in r.fake.hosts.lock().unwrap().iter() {
        assert_eq!(h, &["mcp.example.com", "auth.example.com"]);
    }
}

#[tokio::test]
async fn the_redirect_base_is_required_and_never_read_from_a_request() {
    let r = rig_with(OAuthConfig::default(), good_meta());
    let e = r.mgr.begin("gh", MCP, "alice").await.unwrap_err();
    assert!(e.contains("redirect_base"), "{e}");
    assert!(
        r.fake.log.lock().unwrap().is_empty(),
        "aucune requête sortante"
    );
}

#[tokio::test]
async fn http_servers_are_refused_in_production_mode() {
    let fake = Fake::new(good_meta());
    let mgr = OAuthManager::new(cfg(), Arc::new(MemoryTokenStore::default()), fake.clone());
    let e = mgr
        .begin("gh", "http://mcp.example.com/mcp", "a")
        .await
        .unwrap_err();
    assert!(e.contains("https"), "{e}");
    assert!(fake.log.lock().unwrap().is_empty());
}

fn with_override(
    over: impl Fn(&str, &str) -> Option<(u16, Value)> + Send + Sync + 'static,
) -> Handler {
    let base = good_meta();
    Arc::new(move |m, u, b| match over(m, u) {
        Some(x) => Ok(x),
        None => base(m, u, b),
    })
}

#[tokio::test]
async fn hostile_or_inconsistent_metadata_is_refused() {
    let cases: Vec<(&str, Handler)> = vec![
        (
            "resource of another server",
            with_override(|m, u| {
                (m == "GET" && u.contains("protected-resource"))
                    .then(|| (200, json!({"resource": "https://evil.example/x", "authorization_servers": [AS]})))
            }),
        ),
        (
            "issuer mismatch",
            with_override(|m, u| {
                (m == "GET" && u.contains("authorization-server")).then(|| {
                    (
                        200,
                        json!({"issuer": "https://other.example.com",
                        "authorization_endpoint": format!("{AS}/authorize"),
                        "token_endpoint": format!("{AS}/token")}),
                    )
                })
            }),
        ),
        (
            "no S256",
            with_override(|m, u| {
                (m == "GET" && u.contains("authorization-server")).then(|| {
                    (
                        200,
                        json!({"issuer": AS, "authorization_endpoint": format!("{AS}/authorize"),
                        "token_endpoint": format!("{AS}/token"),
                        "registration_endpoint": format!("{AS}/register"),
                        "code_challenge_methods_supported": ["plain"]}),
                    )
                })
            }),
        ),
        (
            "token endpoint on an undeclared host",
            with_override(|m, u| {
                (m == "GET" && u.contains("authorization-server")).then(|| {
                    (
                        200,
                        json!({"issuer": AS, "authorization_endpoint": format!("{AS}/authorize"),
                        "token_endpoint": "https://169.254.169.254/token",
                        "registration_endpoint": format!("{AS}/register")}),
                    )
                })
            }),
        ),
        (
            "authorization server on an undeclared host",
            with_override(|m, u| {
                (m == "GET" && u.contains("protected-resource"))
                    .then(|| (200, json!({"resource": MCP, "authorization_servers": ["https://rogue.example.org"]})))
            }),
        ),
        (
            "no registration endpoint",
            with_override(|m, u| {
                (m == "GET" && u.contains("authorization-server")).then(|| {
                    (
                        200,
                        json!({"issuer": AS, "authorization_endpoint": format!("{AS}/authorize"),
                        "token_endpoint": format!("{AS}/token")}),
                    )
                })
            }),
        ),
        (
            "registration without client_id",
            with_override(|m, u| {
                (m == "POST" && u.ends_with("/register")).then(|| (201, json!({})))
            }),
        ),
        (
            "registration with a fabricated redirect",
            with_override(|m, u| {
                (m == "POST" && u.ends_with("/register")).then(|| {
                    (
                        201,
                        json!({"client_id": "x", "redirect_uris": ["https://evil.example/cb"]}),
                    )
                })
            }),
        ),
        (
            "registration refused",
            with_override(|m, u| {
                (m == "POST" && u.ends_with("/register")).then(|| (403, json!({})))
            }),
        ),
        (
            "no metadata at all",
            with_override(|m, u| {
                (m == "GET" && u.contains("authorization-server")).then(|| (404, json!({})))
            }),
        ),
    ];
    for (name, h) in cases {
        let r = rig_with(cfg(), h);
        let e = r.mgr.begin("gh", MCP, "alice").await;
        // « no metadata at all » : les chemins openid sont essayés aussi, puis refus.
        assert!(e.is_err(), "{name} must be refused");
        assert!(!r.mgr.signed_in("gh"), "{name}");
    }
}

#[tokio::test]
async fn a_missing_protected_resource_document_falls_back_to_the_mcp_origin() {
    let h: Handler = Arc::new(|m, u, b| {
        if m == "GET" && u.contains("protected-resource") {
            return Ok((404, json!({})));
        }
        let base = good_meta();
        // Le serveur MCP est son propre serveur d'autorisation.
        if m == "GET" && u.contains("authorization-server") {
            return Ok((
                200,
                json!({"issuer": "https://mcp.example.com",
                    "authorization_endpoint": "https://mcp.example.com/authorize",
                    "token_endpoint": "https://mcp.example.com/token",
                    "registration_endpoint": "https://mcp.example.com/register"}),
            ));
        }
        base(m, u, b)
    });
    let r = rig_with(cfg(), h);
    let a = r.mgr.begin("gh", MCP, "alice").await.unwrap();
    assert!(a.auth_url.starts_with("https://mcp.example.com/authorize?"));
}

#[tokio::test]
async fn the_state_is_single_use_and_a_replay_is_refused() {
    let r = rig();
    let (_, state) = authorized(&r).await;
    r.mgr.callback(&state, Some("c"), None, None).await.unwrap();
    let again = r.mgr.callback(&state, Some("c"), None, None).await;
    assert!(again.is_err());
    assert_eq!(r.fake.posts_to("/token").len(), 1, "un seul échange");
    assert!(r
        .mgr
        .callback("not-a-state", Some("c"), None, None)
        .await
        .is_err());
    assert!(r.mgr.callback("", Some("c"), None, None).await.is_err());
}

#[tokio::test]
async fn the_first_terminal_callback_wins_and_a_later_error_cannot_clobber_it() {
    let r = rig();
    let (a, state) = authorized(&r).await;
    r.mgr.callback(&state, Some("c"), None, None).await.unwrap();
    assert!(r
        .mgr
        .callback(&state, None, Some("access_denied"), None)
        .await
        .is_err());
    assert_eq!(
        r.mgr.flow(&a.flow_id, "alice").unwrap().status,
        FlowStatus::Approved
    );
}

#[tokio::test]
async fn a_denied_or_codeless_callback_fails_the_flow_without_a_token() {
    let r = rig();
    let (a, state) = authorized(&r).await;
    assert!(r
        .mgr
        .callback(&state, None, Some("access_denied"), None)
        .await
        .is_err());
    assert!(matches!(
        r.mgr.flow(&a.flow_id, "alice").unwrap().status,
        FlowStatus::Error(_)
    ));
    assert!(!r.mgr.signed_in("gh"));
    // L'état est consommé : même un bon code ne passe plus.
    assert!(r.mgr.callback(&state, Some("c"), None, None).await.is_err());
    let (_, s2) = authorized(&r).await;
    assert!(
        r.mgr.callback(&s2, None, None, None).await.is_err(),
        "sans code"
    );
}

#[tokio::test]
async fn an_expired_flow_is_refused() {
    let r = rig();
    let (a, state) = authorized(&r).await;
    r.now.fetch_add(601, Ordering::SeqCst);
    assert!(r.mgr.callback(&state, Some("c"), None, None).await.is_err());
    assert!(matches!(
        r.mgr.flow(&a.flow_id, "alice").unwrap().status,
        FlowStatus::Error(_)
    ));
    // Un nouveau flux est possible pour ce serveur.
    r.mgr.begin("gh", MCP, "alice").await.unwrap();
}

#[tokio::test]
async fn the_issuer_of_the_callback_is_checked() {
    let r = rig();
    let (_, state) = authorized(&r).await;
    let e = r
        .mgr
        .callback(&state, Some("c"), None, Some("https://evil.example"))
        .await;
    assert!(e.is_err());
    assert!(!r.mgr.signed_in("gh"));
    // Même émetteur, barre finale en plus : accepté (RFC 9207 : comparaison simple).
    let (_, s2) = authorized(&r).await;
    r.mgr
        .callback(&s2, Some("c"), None, Some(&format!("{AS}/")))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_missing_iss_is_refused_only_when_the_server_announces_it() {
    let h = with_override(|m, u| {
        (m == "GET" && u.contains("authorization-server")).then(|| {
            (
                200,
                json!({"issuer": AS, "authorization_endpoint": format!("{AS}/authorize"),
                "token_endpoint": format!("{AS}/token"),
                "registration_endpoint": format!("{AS}/register"),
                "authorization_response_iss_parameter_supported": true}),
            )
        })
    });
    let r = rig_with(cfg(), h);
    let (_, state) = authorized(&r).await;
    assert!(r.mgr.callback(&state, Some("c"), None, None).await.is_err());
    // Sans l'annonce, l'absence d'`iss` est tolérée.
    let r = rig();
    let (_, state) = authorized(&r).await;
    r.mgr.callback(&state, Some("c"), None, None).await.unwrap();
}

#[tokio::test]
async fn one_flow_per_server_a_bounded_number_in_all_and_owner_binding() {
    let r = rig();
    let (a, _) = authorized(&r).await;
    assert!(r
        .mgr
        .begin("gh", MCP, "alice")
        .await
        .unwrap_err()
        .contains("already"));
    // Un autre utilisateur de l'app ne voit ni n'annule ce flux.
    assert!(r.mgr.flow(&a.flow_id, "mallory").is_none());
    assert!(!r.mgr.cancel(&a.flow_id, "mallory"));
    assert_eq!(
        r.mgr.flow(&a.flow_id, "alice").unwrap().status,
        FlowStatus::AuthorizationRequired
    );
    for n in 0..3 {
        r.mgr.begin(&format!("s{n}"), MCP, "alice").await.unwrap();
    }
    assert!(r
        .mgr
        .begin("s9", MCP, "alice")
        .await
        .unwrap_err()
        .contains("your limit of 4"));
    // One person at their limit stops nobody else.
    r.mgr.begin("s8", MCP, "bob").await.unwrap();
    // Annuler libère la place ; un état annulé ne passe plus.
    assert!(r.mgr.cancel(&a.flow_id, "alice"));
    r.mgr.begin("s9", MCP, "alice").await.unwrap();
}

#[tokio::test]
async fn token_responses_201_missing_fields_and_bad_types() {
    // 201 accepté (upstream `test_token_response_accepts_201_created`).
    let h201 = with_override(|m, u| {
        (m == "POST" && u.ends_with("/token"))
            .then(|| (201, json!({"access_token": "a", "token_type": "bearer"})))
    });
    let r = rig_with(cfg(), h201);
    let (_, s) = authorized(&r).await;
    r.mgr.callback(&s, Some("c"), None, None).await.unwrap();
    // Réponses inutilisables : le flux échoue, rien n'est gardé.
    for bad in [
        json!({}),
        json!({"access_token": "", "token_type": "bearer"}),
        json!({"access_token": "a\r\nb", "token_type": "bearer"}),
        json!({"access_token": "a", "token_type": "mac"}),
        json!({"access_token": "x".repeat(9000), "token_type": "bearer"}),
    ] {
        let b = bad.clone();
        let r = rig_with(
            cfg(),
            with_override(move |m, u| {
                (m == "POST" && u.ends_with("/token")).then(|| (200, b.clone()))
            }),
        );
        let (_, s) = authorized(&r).await;
        assert!(
            r.mgr.callback(&s, Some("c"), None, None).await.is_err(),
            "{bad}"
        );
        assert!(!r.mgr.signed_in("gh"));
    }
}

#[tokio::test]
async fn errors_never_carry_a_token_or_a_server_body() {
    let r = rig_with(
        cfg(),
        with_override(|m, u| {
            (m == "POST" && u.ends_with("/token"))
                .then(|| (400, json!({"error_description": "leaked tok-SECRET-xyz"})))
        }),
    );
    let (a, s) = authorized(&r).await;
    let e = r.mgr.callback(&s, Some("c"), None, None).await.unwrap_err();
    assert!(!e.contains("SECRET"), "{e}");
    let st = format!("{:?}", r.mgr.flow(&a.flow_id, "alice").unwrap());
    assert!(!st.contains("SECRET"), "{st}");
}

async fn signed_in_rig() -> Rig {
    let r = rig();
    let (_, s) = authorized(&r).await;
    r.mgr.callback(&s, Some("c"), None, None).await.unwrap();
    r
}

#[tokio::test]
async fn an_expired_token_is_refreshed_with_rotation() {
    let r = signed_in_rig().await;
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| {
            (
                200,
                json!({"access_token": "new-access", "token_type": "Bearer",
                "expires_in": 100, "refresh_token": "ref-2"}),
            )
        })
    }));
    r.now.fetch_add(3600, Ordering::SeqCst);
    assert_eq!(
        r.mgr.bearer("gh", false).await.as_deref(),
        Some("Bearer new-access")
    );
    let form = r.fake.posts_to("/token").pop().unwrap();
    assert!(form.contains("grant_type=refresh_token") && form.contains("refresh_token=ref-1"));
    assert_eq!(
        r.store.get("gh").unwrap().refresh_token.as_deref(),
        Some("ref-2")
    );
    // Encore frais : aucun nouvel échange.
    let n = r.fake.posts_to("/token").len();
    r.mgr.bearer("gh", false).await.unwrap();
    assert_eq!(r.fake.posts_to("/token").len(), n);
}

#[tokio::test]
async fn a_refresh_without_a_new_refresh_token_keeps_the_old_one() {
    let r = signed_in_rig().await;
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| {
            (
                200,
                json!({"access_token": "n2", "token_type": "Bearer", "expires_in": 100}),
            )
        })
    }));
    r.now.fetch_add(3600, Ordering::SeqCst);
    r.mgr.bearer("gh", false).await.unwrap();
    assert_eq!(
        r.store.get("gh").unwrap().refresh_token.as_deref(),
        Some("ref-1")
    );
}

#[tokio::test]
async fn concurrent_refreshes_present_the_refresh_token_exactly_once() {
    let r = signed_in_rig().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    r.fake.set(Arc::new(move |m, u, _| {
        if m == "POST" && u.ends_with("/token") {
            c.fetch_add(1, Ordering::SeqCst);
            return Ok((
                200,
                json!({"access_token": "once", "token_type": "Bearer",
                "expires_in": 100, "refresh_token": "ref-2"}),
            ));
        }
        Ok((404, json!({})))
    }));
    r.now.fetch_add(3600, Ordering::SeqCst);
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let m = r.mgr.clone();
        set.spawn(async move { m.bearer("gh", false).await });
    }
    while let Some(x) = set.join_next().await {
        assert_eq!(x.unwrap().as_deref(), Some("Bearer once"));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_rejected_refresh_clears_the_tokens_and_a_transient_failure_keeps_them() {
    let r = signed_in_rig().await;
    r.now.fetch_add(3600, Ordering::SeqCst);
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| (503, json!({})))
    }));
    assert!(r.mgr.bearer("gh", false).await.is_none());
    assert!(
        r.store.get("gh").is_some(),
        "panne passagère : jetons gardés"
    );
    assert!(r.mgr.signed_in("gh"), "rafraîchissable");
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| (400, json!({"error": "invalid_grant"})))
    }));
    assert!(r.mgr.bearer("gh", false).await.is_none());
    assert!(
        r.store.get("gh").is_none(),
        "invalid_grant : il faut s'autoriser de nouveau"
    );
    assert!(!r.mgr.signed_in("gh"));
}

#[tokio::test]
async fn a_cold_loaded_expired_token_without_refresh_is_not_offered() {
    let r = rig();
    r.store
        .put(
            "gh",
            &OAuthRecord {
                access_token: "old".into(),
                refresh_token: None,
                expires_at: Some(r.now.load(Ordering::SeqCst) - 5),
                token_endpoint: format!("{AS}/token"),
                revocation_endpoint: None,
                issuer: AS.into(),
                client_id: "c".into(),
                client_secret: None,
                resource: MCP.into(),
            },
        )
        .unwrap();
    assert!(!r.mgr.signed_in("gh"));
    assert!(r.mgr.bearer("gh", false).await.is_none());
    assert!(r.fake.log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_401_forces_one_refresh_and_a_missing_token_means_not_signed_in() {
    let r = signed_in_rig().await;
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| {
            (
                200,
                json!({"access_token": "after-401", "token_type": "Bearer", "expires_in": 100}),
            )
        })
    }));
    let auth = r.mgr.auth_for("gh");
    assert_eq!(
        auth.authorization().await.as_deref(),
        Some(&*format!("Bearer {SECRET_TOKEN}"))
    );
    assert!(auth.unauthorized().await);
    assert_eq!(
        auth.authorization().await.as_deref(),
        Some("Bearer after-401")
    );
    assert!(r.mgr.auth_for("nobody").authorization().await.is_none());
}

#[tokio::test]
async fn sign_out_revokes_and_deletes() {
    let r = signed_in_rig().await;
    r.mgr.revoke("gh").await;
    assert!(r.store.get("gh").is_none());
    let rev = r.fake.posts_to("/revoke");
    assert_eq!(rev.len(), 1);
    assert!(rev[0].contains("token=ref-1") && rev[0].contains("client_id=cid-1"));
    // Idempotent.
    r.mgr.revoke("gh").await;
    assert_eq!(r.fake.posts_to("/revoke").len(), 1);
    // Révocation des serveurs disparus seulement.
    let r = signed_in_rig().await;
    r.mgr
        .revoke_missing(&["gh".into(), "other".into()], &["gh".into()])
        .await;
    assert!(r.store.get("gh").is_some());
    r.mgr.revoke_missing(&["gh".into()], &[]).await;
    assert!(r.store.get("gh").is_none());
}

#[test]
fn the_file_store_is_0600_atomic_tolerant_and_safe_from_traversal() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let s = FileTokenStore::new(dir.path());
    let rec = OAuthRecord {
        access_token: SECRET_TOKEN.into(),
        refresh_token: Some("r".into()),
        expires_at: Some(5),
        token_endpoint: "https://a/t".into(),
        revocation_endpoint: None,
        issuer: "https://a".into(),
        client_id: "c".into(),
        client_secret: None,
        resource: "https://m".into(),
    };
    s.put("gh", &rec).unwrap();
    let path = dir.path().join("mcp-tokens/gh.json");
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(dir.path().join("mcp-tokens"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(s.get("gh").unwrap(), rec);
    // Aucun fichier temporaire ne reste.
    let names: Vec<_> = std::fs::read_dir(dir.path().join("mcp-tokens"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1);
    // Fichier corrompu : pas de jeton, et rien du contenu dans le Debug.
    std::fs::write(&path, b"{not json SECRET").unwrap();
    assert!(s.get("gh").is_none());
    assert!(!format!("{rec:?}").contains(SECRET_TOKEN));
    // Noms hostiles : jamais un chemin.
    for bad in ["../x", "a/b", "", "A", "a.b", &"x".repeat(40)] {
        assert!(s.put(bad, &rec).is_err(), "{bad}");
        assert!(s.get(bad).is_none());
        s.delete(bad).unwrap();
    }
    s.put("gh", &rec).unwrap();
    s.delete("gh").unwrap();
    s.delete("gh").unwrap();
    assert!(s.get("gh").is_none());
}

#[tokio::test]
async fn a_plain_http_endpoint_is_refused_in_production_mode() {
    let h = with_override(|m, u| {
        (m == "GET" && u.contains("authorization-server")).then(|| {
            (
                200,
                json!({"issuer": AS, "authorization_endpoint": format!("{AS}/authorize"),
                "token_endpoint": "http://auth.example.com/token",
                "registration_endpoint": format!("{AS}/register")}),
            )
        })
    });
    let fake = Fake::new(h);
    let mgr = OAuthManager::new(cfg(), Arc::new(MemoryTokenStore::default()), fake);
    let e = mgr.begin("gh", MCP, "a").await.unwrap_err();
    assert!(e.contains("https"), "{e}");
}

// ------------------------------------------------ client propre au serveur

fn setting(grant: ClientGrant) -> ClientSetting {
    ClientSetting {
        grant,
        client_id: "static-id".into(),
        client_secret: Some("STATIC-SECRET".into()),
        scope: Some("gmail.readonly gmail.compose".into()),
        offline: true,
        token_url: None,
        send_resource: false,
    }
}

fn form_of(body: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[tokio::test]
async fn a_static_client_skips_registration_and_asks_for_scope_and_offline_access() {
    let r = rig();
    r.mgr
        .set_clients([("gh".to_string(), setting(ClientGrant::AuthorizationCode))].into());
    let (a, state) = authorized(&r).await;
    let q = query(&a.auth_url);
    assert_eq!(q["client_id"], "static-id");
    assert_eq!(q["scope"], "gmail.readonly gmail.compose");
    assert_eq!(q["access_type"], "offline");
    assert_eq!(q["prompt"], "consent");
    assert!(!q.contains_key("resource"), "resource coupé");
    assert!(r.fake.posts_to("/register").is_empty());
    r.mgr.callback(&state, Some("c"), None, None).await.unwrap();
    let f = form_of(&r.fake.posts_to("/token").pop().unwrap());
    assert_eq!(f["client_id"], "static-id");
    assert_eq!(f["client_secret"], "STATIC-SECRET");
    assert!(!f.contains_key("resource"));
    // Le secret de l'humain n'est pas recopié avec les jetons.
    assert!(r.store.get("gh").unwrap().client_secret.is_none());
}

#[tokio::test]
async fn a_static_client_refreshes_with_its_own_secret() {
    let r = rig();
    r.mgr
        .set_clients([("gh".to_string(), setting(ClientGrant::AuthorizationCode))].into());
    let (_, s) = authorized(&r).await;
    r.mgr.callback(&s, Some("c"), None, None).await.unwrap();
    r.now.fetch_add(3600, Ordering::SeqCst);
    r.mgr.bearer("gh", false).await.unwrap();
    let f = form_of(&r.fake.posts_to("/token").pop().unwrap());
    assert_eq!(f["grant_type"], "refresh_token");
    assert_eq!(f["client_secret"], "STATIC-SECRET");
}

#[tokio::test]
async fn client_credentials_needs_no_browser_and_renews_itself() {
    let r = rig();
    let mut c = setting(ClientGrant::ClientCredentials);
    c.offline = false;
    c.send_resource = true;
    r.mgr.set_clients([("gh".to_string(), c)].into());
    assert!(r.mgr.is_client_credentials("gh"));
    assert!(r.mgr.begin("gh", MCP, "alice").await.is_err());
    assert!(!r.mgr.signed_in("gh"));
    r.mgr.connect_client("gh", MCP).await.unwrap();
    assert!(r.mgr.signed_in("gh"));
    let f = form_of(&r.fake.posts_to("/token").pop().unwrap());
    assert_eq!(f["grant_type"], "client_credentials");
    assert_eq!(f["client_secret"], "STATIC-SECRET");
    assert_eq!(f["scope"], "gmail.readonly gmail.compose");
    assert_eq!(f["resource"], MCP);
    assert!(r.fake.posts_to("/register").is_empty());
    assert!(r.store.get("gh").unwrap().refresh_token.is_none());
    // Expiré : nouvelle demande, sans refresh_token.
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| {
            (
                200,
                json!({"access_token": "cc-2", "token_type": "Bearer", "expires_in": 100}),
            )
        })
    }));
    r.now.fetch_add(3600, Ordering::SeqCst);
    assert_eq!(
        r.mgr.bearer("gh", false).await.as_deref(),
        Some("Bearer cc-2")
    );
    let f = form_of(&r.fake.posts_to("/token").pop().unwrap());
    assert_eq!(f["grant_type"], "client_credentials");
}

#[tokio::test]
async fn client_credentials_rejected_clears_the_token_and_token_url_must_be_allowed() {
    let r = rig();
    r.mgr
        .set_clients([("gh".to_string(), setting(ClientGrant::ClientCredentials))].into());
    r.mgr.connect_client("gh", MCP).await.unwrap();
    r.fake.set(with_override(|m, u| {
        (m == "POST" && u.ends_with("/token")).then(|| (401, json!({"error": "invalid_client"})))
    }));
    r.now.fetch_add(3600, Ordering::SeqCst);
    assert!(r.mgr.bearer("gh", false).await.is_none());
    assert!(r.store.get("gh").is_none());
    let mut c = setting(ClientGrant::ClientCredentials);
    c.token_url = Some("https://evil.example.org/token".into());
    r.mgr.set_clients([("gh".to_string(), c)].into());
    assert!(r.mgr.connect_client("gh", MCP).await.is_err());
}
