//! Security tests of the pure authentication logic (no HTTP).

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use http::{HeaderMap, HeaderValue};
use neo_server::auth::{
    os_random, tailscale_identity, validate_loopback_redirect, verify_s256, AuthError, CodeStore,
    Identity, TokenService, ACCESS_TOKEN_TTL_SECS, CODE_TTL_SECS, MAX_ENTRIES,
    MAX_LIVE_CODES_PER_LOGIN, MAX_PENDING_PER_IP, PENDING_TTL_SECS, TICKET_TTL_SECS,
};
use neo_store::Store;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const T0: i64 = 1_794_411_832;
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-chars";
const OTHER_VERIFIER: &str = "another-verifier-that-is-long-enough-to-be-valid-0123456789";
const REDIRECT: &str = "http://127.0.0.1:53682/callback";

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn ip(n: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(100, 64, 0, n))
}

fn alice() -> Identity {
    Identity {
        login: "alice@example.com".into(),
    }
}

/// Registers + completes an authorization for `verifier`, returning the code string.
fn code_for(cs: &CodeStore, verifier: &str, now: i64) -> String {
    let bs = cs
        .register_pending(&challenge(verifier), REDIRECT, "st4te", ip(1), now)
        .unwrap();
    let code = cs.complete(bs.as_str(), "alice@example.com", now).unwrap();
    code.as_str().to_string()
}

fn db(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("neo.db")
}

fn service(dir: &tempfile::TempDir) -> TokenService {
    TokenService::new(Store::open(&db(dir)).unwrap())
}

// ---------------------------------------------------------------- PKCE / codes

#[test]
fn verify_s256_matches_rfc7636_appendix_b() {
    assert!(verify_s256(
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    ));
    assert!(!verify_s256(
        "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cN"
    ));
    // Verifier too short (RFC 7636: 43..=128 unreserved chars).
    assert!(!verify_s256("short", &challenge("short")));
    // Illegal character.
    let bad = format!("{VERIFIER}!");
    assert!(!verify_s256(&bad, &challenge(&bad)));
}

#[test]
fn pkce_mismatch_is_rejected() {
    let cs = CodeStore::new();
    let code = code_for(&cs, VERIFIER, T0);
    assert_eq!(
        cs.redeem(&code, OTHER_VERIFIER, T0 + 1).unwrap_err(),
        AuthError::InvalidCode
    );
    // A failed attempt burns the code: no retry with the right verifier.
    assert_eq!(
        cs.redeem(&code, VERIFIER, T0 + 1).unwrap_err(),
        AuthError::InvalidCode
    );
}

#[test]
fn code_is_bound_to_its_challenge_not_just_any_verifier() {
    let cs = CodeStore::new();
    let code_a = code_for(&cs, VERIFIER, T0);
    let code_b = code_for(&cs, OTHER_VERIFIER, T0);
    // Each verifier is valid for its own code only.
    assert!(cs.redeem(&code_a, OTHER_VERIFIER, T0).is_err());
    let id = cs.redeem(&code_b, OTHER_VERIFIER, T0).unwrap();
    assert_eq!(id, alice());
}

#[test]
fn code_is_single_use() {
    let cs = CodeStore::new();
    let code = code_for(&cs, VERIFIER, T0);
    assert_eq!(cs.redeem(&code, VERIFIER, T0 + 1).unwrap(), alice());
    assert_eq!(
        cs.redeem(&code, VERIFIER, T0 + 1).unwrap_err(),
        AuthError::InvalidCode
    );
}

#[test]
fn code_is_single_use_under_concurrency() {
    let cs = std::sync::Arc::new(CodeStore::new());
    let code = code_for(&cs, VERIFIER, T0);
    let handles: Vec<_> = (0..16)
        .map(|_| {
            let cs = cs.clone();
            let code = code.clone();
            std::thread::spawn(move || cs.redeem(&code, VERIFIER, T0).is_ok())
        })
        .collect();
    let ok = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(ok, 1);
}

#[test]
fn code_expires_after_120s() {
    assert_eq!(CODE_TTL_SECS, 120);
    let cs = CodeStore::new();
    let fresh = code_for(&cs, VERIFIER, T0);
    assert!(cs.redeem(&fresh, VERIFIER, T0 + 119).is_ok());
    let stale = code_for(&cs, VERIFIER, T0);
    assert_eq!(
        cs.redeem(&stale, VERIFIER, T0 + 120).unwrap_err(),
        AuthError::InvalidCode
    );
}

#[test]
fn redeem_unknown_code_fails() {
    let cs = CodeStore::new();
    assert_eq!(
        cs.redeem("nope", VERIFIER, T0).unwrap_err(),
        AuthError::InvalidCode
    );
    let forged = URL_SAFE_NO_PAD.encode([7u8; 32]);
    assert_eq!(
        cs.redeem(&forged, VERIFIER, T0).unwrap_err(),
        AuthError::InvalidCode
    );
}

#[test]
fn code_complete_returns_redirect_and_client_state() {
    let cs = CodeStore::new();
    let bs = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "st4te", ip(1), T0)
        .unwrap();
    let code = cs.complete(bs.as_str(), "alice@example.com", T0).unwrap();
    assert_eq!(code.redirect_uri(), REDIRECT);
    assert_eq!(code.client_state(), "st4te");
    // 256-bit, base64url without padding.
    assert_eq!(code.as_str().len(), 43);
    assert_eq!(bs.as_str().len(), 43);
    // A broker state is single use.
    assert_eq!(
        cs.complete(bs.as_str(), "alice@example.com", T0)
            .unwrap_err(),
        AuthError::UnknownAuthorization
    );
}

#[test]
fn register_rejects_bad_challenge_and_state() {
    let cs = CodeStore::new();
    assert_eq!(
        cs.register_pending("short", REDIRECT, "s", ip(1), T0)
            .unwrap_err(),
        AuthError::InvalidChallenge
    );
    assert_eq!(
        cs.register_pending(&challenge(VERIFIER), REDIRECT, "", ip(1), T0)
            .unwrap_err(),
        AuthError::InvalidClientState
    );
    assert_eq!(
        cs.register_pending(&challenge(VERIFIER), REDIRECT, &"s".repeat(513), ip(1), T0)
            .unwrap_err(),
        AuthError::InvalidClientState
    );
    assert_eq!(
        cs.register_pending(&challenge(VERIFIER), "https://evil.test/", "s", ip(1), T0)
            .unwrap_err(),
        AuthError::InvalidRedirect
    );
}

#[test]
fn pending_authorization_expires_after_600s() {
    assert_eq!(PENDING_TTL_SECS, 600);
    let cs = CodeStore::new();
    let ok = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(1), T0)
        .unwrap();
    assert!(cs
        .complete(ok.as_str(), "alice@example.com", T0 + 599)
        .is_ok());
    let late = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(1), T0)
        .unwrap();
    assert_eq!(
        cs.complete(late.as_str(), "alice@example.com", T0 + 600)
            .unwrap_err(),
        AuthError::UnknownAuthorization
    );
}

#[test]
fn pending_cap_per_ip_is_8() {
    assert_eq!(MAX_PENDING_PER_IP, 8);
    let cs = CodeStore::new();
    for _ in 0..8 {
        cs.register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(1), T0)
            .unwrap();
    }
    assert_eq!(
        cs.register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(1), T0)
            .unwrap_err(),
        AuthError::TooManyPending
    );
    // Another address is unaffected.
    assert!(cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(2), T0)
        .is_ok());
    // Expired entries are collected on access, freeing the slots.
    assert!(cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(1), T0 + 600)
        .is_ok());
}

#[test]
fn capacity_limit_fails_closed() {
    assert_eq!(MAX_ENTRIES, 256);
    let cs = CodeStore::new();
    for i in 0..MAX_ENTRIES {
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, (i / 8) as u8, 1));
        cs.register_pending(&challenge(VERIFIER), REDIRECT, "s", ip, T0)
            .unwrap();
    }
    assert_eq!(
        cs.register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(200), T0)
            .unwrap_err(),
        AuthError::Capacity
    );
    // Once they expire, capacity is available again.
    assert!(cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "s", ip(200), T0 + 600)
        .is_ok());
}

#[tokio::test]
async fn ticket_capacity_limit_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    for _ in 0..MAX_ENTRIES {
        svc.mint_ticket(&alice(), T0).unwrap();
    }
    assert_eq!(
        svc.mint_ticket(&alice(), T0).unwrap_err(),
        AuthError::Capacity
    );
    assert!(svc.mint_ticket(&alice(), T0 + TICKET_TTL_SECS).is_ok());
}

// ---------------------------------------------------------------- redirect

#[test]
fn redirect_must_be_loopback() {
    for ok in [
        "http://127.0.0.1:53682/callback",
        "http://127.0.0.1:1/",
        "http://127.0.0.1:65535/cb?x=1",
        "http://localhost:8080/callback",
        "http://localhost:8080/a/b%20c",
    ] {
        assert_eq!(validate_loopback_redirect(ok), Ok(()), "{ok} should pass");
    }
    for bad in [
        "https://evil.test",
        "https://127.0.0.1:1234/cb",
        "http://127.0.0.1.evil.test/",
        "http://127.0.0.1.evil.test:1234/",
        "http://127.0.0.1@evil.test/",
        "http://127.0.0.1:1234@evil.test/",
        "http://user:pw@127.0.0.1:1234/cb",
        "http://localhost.evil.test",
        "http://localhost.evil.test:1234/cb",
        "http://evil.test:1234/cb",
        "http://127.0.0.1/cb",
        "http://127.0.0.1:/cb",
        "http://127.0.0.1:0/cb",
        "http://127.0.0.1:65536/cb",
        "http://127.0.0.1:01234/cb",
        "http://127.0.0.1:+123/cb",
        "http://127.0.0.1:1234",
        "http://127.0.0.1:1234?x=/",
        "http://127.0.0.1:1234#/",
        "http://127.0.0.1:1234/cb#frag",
        "HTTP://127.0.0.1:1234/cb",
        "Http://127.0.0.1:1234/cb",
        "http://LOCALHOST:1234/cb",
        "http://127.0.0.1:1234\\@evil.test/",
        "http:\\\\127.0.0.1:1234/cb",
        "http:/127.0.0.1:1234/cb",
        "http:127.0.0.1:1234/cb",
        "//127.0.0.1:1234/cb",
        "ftp://127.0.0.1:1234/cb",
        "javascript://127.0.0.1:1234/%0aalert(1)",
        "file:///etc/passwd",
        "http://[::1]:1234/cb",
        "http://127.1:1234/cb",
        "http://2130706433:1234/cb",
        "http://0x7f.0.0.1:1234/cb",
        "http://127.0.0.2:1234/cb",
        "http://127.0.0.1:1234/c b",
        "http://127.0.0.1:1234/cb\r\nSet-Cookie: x=1",
        "http://127.0.0.1:1234/cb\t",
        "http://127.0.0.1:1234/caf\u{e9}",
        " http://127.0.0.1:1234/cb",
        "",
    ] {
        assert_eq!(
            validate_loopback_redirect(bad),
            Err(AuthError::InvalidRedirect),
            "{bad:?} should be rejected"
        );
    }
    let long = format!("http://127.0.0.1:1234/{}", "a".repeat(4096));
    assert!(validate_loopback_redirect(&long).is_err());
}

// ---------------------------------------------------------------- tokens

#[tokio::test]
async fn issued_tokens_verify_and_have_the_recorded_shape() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let pair = svc.issue("alice@example.com", T0).await.unwrap();
    assert_eq!(pair.expires_at, T0 + ACCESS_TOKEN_TTL_SECS);
    assert_eq!(ACCESS_TOKEN_TTL_SECS, 12 * 60 * 60);
    assert_eq!(pair.login, "alice@example.com");
    assert_eq!(pair.access.len(), 43);
    assert_eq!(pair.refresh.len(), 43);
    assert_ne!(pair.access, pair.refresh);
    assert_eq!(svc.verify_access(&pair.access, T0).await.unwrap(), alice());
}

#[tokio::test]
async fn refresh_rotates_and_reuse_revokes_family() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let first = svc.issue("alice@example.com", T0).await.unwrap();
    let second = svc.refresh(&first.refresh, T0 + 10).await.unwrap();
    assert_ne!(second.refresh, first.refresh);
    assert_ne!(second.access, first.access);
    assert_eq!(second.login, "alice@example.com");
    assert_eq!(second.expires_at, T0 + 10 + ACCESS_TOKEN_TTL_SECS);
    assert!(svc.verify_access(&second.access, T0 + 11).await.is_ok());

    // Replay of the rotated token: error, and the whole family dies.
    assert_eq!(
        svc.refresh(&first.refresh, T0 + 20).await.unwrap_err(),
        AuthError::RefreshTokenReused
    );
    assert_eq!(
        svc.verify_access(&second.access, T0 + 21)
            .await
            .unwrap_err(),
        AuthError::TokenRevoked
    );
    assert_eq!(
        svc.verify_access(&first.access, T0 + 21).await.unwrap_err(),
        AuthError::TokenRevoked
    );
    assert_eq!(
        svc.refresh(&second.refresh, T0 + 22).await.unwrap_err(),
        AuthError::TokenRevoked
    );

    // Another login's family is untouched.
    let bob = svc.issue("bob@example.com", T0).await.unwrap();
    assert!(svc.verify_access(&bob.access, T0 + 23).await.is_ok());
}

#[tokio::test]
async fn access_token_cannot_be_used_as_refresh_token_and_vice_versa() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let pair = svc.issue("alice@example.com", T0).await.unwrap();
    assert_eq!(
        svc.refresh(&pair.access, T0 + 1).await.unwrap_err(),
        AuthError::InvalidToken
    );
    assert_eq!(
        svc.verify_access(&pair.refresh, T0 + 1).await.unwrap_err(),
        AuthError::InvalidToken
    );
    // Neither attempt damaged the real pair.
    assert!(svc.verify_access(&pair.access, T0 + 1).await.is_ok());
    assert!(svc.refresh(&pair.refresh, T0 + 1).await.is_ok());
}

#[tokio::test]
async fn unknown_and_malformed_tokens_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    for t in ["", "x", &"a".repeat(43), &"a".repeat(4096), "../../etc"] {
        assert_eq!(
            svc.verify_access(t, T0).await.unwrap_err(),
            AuthError::InvalidToken
        );
        assert_eq!(
            svc.refresh(t, T0).await.unwrap_err(),
            AuthError::InvalidToken
        );
    }
}

#[tokio::test]
async fn expired_token_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let pair = svc.issue("alice@example.com", T0).await.unwrap();
    assert!(svc
        .verify_access(&pair.access, pair.expires_at - 1)
        .await
        .is_ok());
    assert_eq!(
        svc.verify_access(&pair.access, pair.expires_at)
            .await
            .unwrap_err(),
        AuthError::TokenExpired
    );
    // Refresh token: 30 days.
    let late = T0 + 30 * 24 * 60 * 60;
    assert_eq!(
        svc.refresh(&pair.refresh, late).await.unwrap_err(),
        AuthError::TokenExpired
    );
    assert!(svc.refresh(&pair.refresh, late - 1).await.is_ok());
}

#[tokio::test]
async fn token_issued_in_the_future_is_rejected_as_clock_skew() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let pair = svc.issue("alice@example.com", T0).await.unwrap();
    assert_eq!(
        svc.verify_access(&pair.access, T0 - 1).await.unwrap_err(),
        AuthError::ClockSkew
    );
    assert_eq!(
        svc.refresh(&pair.refresh, T0 - 1).await.unwrap_err(),
        AuthError::ClockSkew
    );
    // The skewed attempt did not consume the refresh token.
    assert!(svc.refresh(&pair.refresh, T0).await.is_ok());
}

#[tokio::test]
async fn tokens_are_stored_hashed_not_in_clear() {
    // Reads every cell of the SQLite file: SQLite only.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let first = svc.issue("alice@example.com", T0).await.unwrap();
    let second = svc.refresh(&first.refresh, T0 + 1).await.unwrap();
    let secrets = [
        &first.access,
        &first.refresh,
        &second.access,
        &second.refresh,
    ];
    drop(svc);

    let conn = rusqlite::Connection::open(db(&dir)).unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(tables.iter().any(|t| t == "auth_tokens"));
    let mut cells = 0usize;
    let mut found_hashes = 0usize;
    let hashes: Vec<String> = secrets
        .iter()
        .map(|s| {
            Sha256::digest(s.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect()
        })
        .collect();
    for table in &tables {
        let mut stmt = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let ncols = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for c in 0..ncols {
                let v: rusqlite::types::Value = row.get(c).unwrap();
                let text = match v {
                    rusqlite::types::Value::Text(s) => s,
                    rusqlite::types::Value::Blob(b) => String::from_utf8_lossy(&b).into_owned(),
                    other => format!("{other:?}"),
                };
                cells += 1;
                for s in &secrets {
                    assert!(!text.contains(s.as_str()), "raw token found in {table}");
                }
                if hashes.contains(&text) {
                    found_hashes += 1;
                }
            }
        }
    }
    assert!(cells > 0);
    assert_eq!(found_hashes, 4, "every token is stored as its SHA-256 hex");

    // Nor anywhere in the database files (WAL included).
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        let hay = String::from_utf8_lossy(&bytes);
        for s in &secrets {
            assert!(!hay.contains(s.as_str()));
        }
    }
}

#[tokio::test]
async fn ticket_is_single_use_and_short_lived() {
    assert_eq!(TICKET_TTL_SECS, 30);
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let t = svc.mint_ticket(&alice(), T0).unwrap();
    assert_eq!(t.ttl_seconds(), 30);
    assert_eq!(t.as_str().len(), 43);
    assert_eq!(svc.consume_ticket(t.as_str(), T0 + 29).unwrap(), alice());
    assert_eq!(
        svc.consume_ticket(t.as_str(), T0 + 29).unwrap_err(),
        AuthError::InvalidTicket
    );
    let late = svc.mint_ticket(&alice(), T0).unwrap();
    assert_eq!(
        svc.consume_ticket(late.as_str(), T0 + 30).unwrap_err(),
        AuthError::InvalidTicket
    );
    let skewed = svc.mint_ticket(&alice(), T0).unwrap();
    assert_eq!(
        svc.consume_ticket(skewed.as_str(), T0 - 1).unwrap_err(),
        AuthError::InvalidTicket
    );
    assert_eq!(
        svc.consume_ticket("unknown", T0).unwrap_err(),
        AuthError::InvalidTicket
    );
}

#[tokio::test]
async fn tickets_do_not_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let before = service(&dir);
    let t = before.mint_ticket(&alice(), T0).unwrap();
    let raw = t.as_str().to_string();
    drop(before);
    let after = service(&dir);
    assert_eq!(
        after.consume_ticket(&raw, T0 + 1).unwrap_err(),
        AuthError::InvalidTicket
    );
}

#[tokio::test]
async fn debug_output_never_contains_token_material() {
    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let pair = svc.issue("alice@example.com", T0).await.unwrap();
    let dbg = format!("{pair:?} {pair:#?}");
    assert!(!dbg.contains(&pair.access) && !dbg.contains(&pair.refresh));
    assert!(dbg.contains("redacted"));

    let ticket = svc.mint_ticket(&alice(), T0).unwrap();
    assert!(!format!("{ticket:?}").contains(ticket.as_str()));

    let cs = CodeStore::new();
    let bs = cs
        .register_pending(
            &challenge(VERIFIER),
            REDIRECT,
            "client-state-xyz",
            ip(1),
            T0,
        )
        .unwrap();
    assert!(!format!("{bs:?}").contains(bs.as_str()));
    let code = cs.complete(bs.as_str(), "alice@example.com", T0).unwrap();
    let dbg = format!("{code:?}");
    assert!(!dbg.contains(code.as_str()));
    assert!(!dbg.contains("client-state-xyz"));
    assert!(!format!("{cs:?}").contains(code.as_str()));
    assert!(!format!("{svc:?}").contains(ticket.as_str()));

    let id = alice();
    assert_eq!(
        format!("{id:?}"),
        "Identity { login: \"alice@example.com\" }"
    );

    // Error displays never echo inputs.
    let e = cs.redeem(code.as_str(), "x", T0).unwrap_err();
    assert!(!format!("{e} {e:?}").contains(code.as_str()));
}

// ---------------------------------------------------------------- Tailscale identity

fn loopback() -> SocketAddr {
    "127.0.0.1:40000".parse().unwrap()
}

fn headers(login: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        "Tailscale-User-Login",
        HeaderValue::from_str(login).unwrap(),
    );
    h
}

fn allowed() -> Vec<String> {
    vec!["alice@example.com".to_string()]
}

#[test]
fn tailscale_identity_accepts_allowed_login_from_loopback() {
    assert_eq!(
        tailscale_identity(&headers("alice@example.com"), loopback(), &allowed()),
        Ok("alice@example.com".to_string())
    );
    let v6: SocketAddr = "[::1]:40000".parse().unwrap();
    assert!(tailscale_identity(&headers("alice@example.com"), v6, &allowed()).is_ok());
    let mapped: SocketAddr = "[::ffff:127.0.0.1]:40000".parse().unwrap();
    assert!(tailscale_identity(&headers("alice@example.com"), mapped, &allowed()).is_ok());
}

#[test]
fn tailscale_header_from_non_loopback_peer_is_rejected() {
    for peer in [
        "100.64.0.7:40000",
        "192.168.1.10:1",
        "[fd7a:115c:a1e0::1]:2",
    ] {
        assert_eq!(
            tailscale_identity(
                &headers("alice@example.com"),
                peer.parse().unwrap(),
                &allowed()
            ),
            Err(AuthError::NonLoopbackPeer)
        );
    }
}

#[test]
fn tailscale_login_not_in_allowlist_is_rejected() {
    assert_eq!(
        tailscale_identity(&headers("mallory@example.com"), loopback(), &allowed()),
        Err(AuthError::LoginNotAllowed)
    );
    assert_eq!(
        tailscale_identity(&headers("alice@example.com.evil"), loopback(), &allowed()),
        Err(AuthError::LoginNotAllowed)
    );
}

#[test]
fn empty_allowlist_denies_everyone() {
    assert_eq!(
        tailscale_identity(&headers("alice@example.com"), loopback(), &[]),
        Err(AuthError::LoginNotAllowed)
    );
}

#[test]
fn tailscale_login_match_is_case_insensitive_and_trims_nothing_else() {
    assert_eq!(
        tailscale_identity(&headers("Alice@Example.COM"), loopback(), &allowed()),
        Ok("alice@example.com".to_string())
    );
    for padded in [
        " alice@example.com",
        "alice@example.com ",
        "alice@example.com\t",
    ] {
        assert!(
            tailscale_identity(&headers(padded), loopback(), &allowed()).is_err(),
            "{padded:?}"
        );
    }
}

#[test]
fn tailscale_header_missing_is_rejected() {
    assert_eq!(
        tailscale_identity(&HeaderMap::new(), loopback(), &allowed()),
        Err(AuthError::MissingIdentity)
    );
    assert_eq!(
        tailscale_identity(&headers(""), loopback(), &allowed()),
        Err(AuthError::MissingIdentity)
    );
}

#[test]
fn tailscale_header_with_multiple_values_is_rejected() {
    let mut h = headers("alice@example.com");
    h.append(
        "tailscale-user-login",
        HeaderValue::from_static("alice@example.com"),
    );
    assert_eq!(
        tailscale_identity(&h, loopback(), &allowed()),
        Err(AuthError::MultipleIdentities)
    );
    // A comma-joined value is ambiguous too.
    assert_eq!(
        tailscale_identity(
            &headers("alice@example.com,mallory@example.com"),
            loopback(),
            &allowed()
        ),
        Err(AuthError::MultipleIdentities)
    );
}

#[test]
fn tailscale_header_non_ascii_is_rejected() {
    let mut h = HeaderMap::new();
    h.insert(
        "tailscale-user-login",
        HeaderValue::from_bytes("al\u{ef}ce@example.com".as_bytes()).unwrap(),
    );
    assert_eq!(
        tailscale_identity(&h, loopback(), &allowed()),
        Err(AuthError::MalformedIdentity)
    );
}

#[test]
fn tailscale_funnel_request_is_rejected() {
    let mut h = headers("alice@example.com");
    h.insert("tailscale-funnel-request", HeaderValue::from_static("?1"));
    assert_eq!(
        tailscale_identity(&h, loopback(), &allowed()),
        Err(AuthError::FunnelRequest)
    );
}

// ------------------------------------------------- CSPRNG failure, TTL overflow

thread_local! {
    static RNG_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test seam: the real CSPRNG unless `RNG_FAILS` is set on this thread (the
/// tests below are single-threaded `#[tokio::test]`s and call it inline).
fn flaky_rng(buf: &mut [u8]) -> Result<(), AuthError> {
    if RNG_FAILS.with(std::cell::Cell::get) {
        Err(AuthError::Rng)
    } else {
        os_random(buf)
    }
}

fn rng_fails(on: bool) {
    RNG_FAILS.with(|f| f.set(on));
}

fn token_rows(dir: &tempfile::TempDir) -> i64 {
    neo_store::Store::open(&db(dir))
        .unwrap()
        .query_i64_for_tests("SELECT COUNT(*) FROM auth_tokens", &[])
        .unwrap()
}

#[test]
fn rng_error_display_is_safe() {
    assert_eq!(AuthError::Rng.to_string(), "random source unavailable");
}

#[test]
fn code_store_fails_closed_on_rng_failure_and_keeps_no_state() {
    let cs = CodeStore::new().with_rng(flaky_rng);
    rng_fails(true);
    let e = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "st4te", ip(1), T0)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e, AuthError::Rng);
    assert_eq!(cs.len(), 0, "nothing inserted");

    // A failing `complete` neither consumes nor corrupts the pending entry.
    rng_fails(false);
    let bs = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "st4te", ip(1), T0)
        .unwrap();
    rng_fails(true);
    let e = cs
        .complete(bs.as_str(), "alice@example.com", T0)
        .map(|_| ())
        .unwrap_err();
    assert_eq!(e, AuthError::Rng);
    assert_eq!(cs.len(), 1, "pending untouched, no code");
    rng_fails(false);
    // The lock is not poisoned and the flow still completes.
    let code = cs.complete(bs.as_str(), "alice@example.com", T0).unwrap();
    assert!(cs.redeem(code.as_str(), VERIFIER, T0).is_ok());
}

#[tokio::test]
async fn token_service_fails_closed_on_rng_failure_and_keeps_no_state() {
    let dir = tempfile::tempdir().unwrap();
    let svc = TokenService::new(Store::open(&db(&dir)).unwrap()).with_rng(flaky_rng);

    rng_fails(true);
    assert_eq!(
        svc.issue("alice@example.com", T0).await.unwrap_err(),
        AuthError::Rng
    );
    assert_eq!(token_rows(&dir), 0, "no row inserted");

    rng_fails(false);
    let first = svc.issue("alice@example.com", T0).await.unwrap();
    assert_eq!(token_rows(&dir), 2);

    // A failing refresh leaves the presented token usable (not rotated).
    rng_fails(true);
    assert_eq!(
        svc.refresh(&first.refresh, T0 + 1).await.unwrap_err(),
        AuthError::Rng
    );
    assert_eq!(token_rows(&dir), 2, "no row inserted by the failed refresh");
    rng_fails(false);
    assert!(svc.refresh(&first.refresh, T0 + 2).await.is_ok());

    // Tickets: nothing inserted, lock not poisoned.
    rng_fails(true);
    assert_eq!(svc.mint_ticket(&alice(), T0).unwrap_err(), AuthError::Rng);
    rng_fails(false);
    let t = svc.mint_ticket(&alice(), T0).unwrap();
    assert!(svc.consume_ticket(t.as_str(), T0).is_ok());
    assert!(format!("{svc:?}").contains("tickets: 0"));
}

#[tokio::test]
async fn ttl_arithmetic_saturates_instead_of_overflowing() {
    let now = i64::MAX - 5;

    let cs = CodeStore::new();
    let bs = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "st4te", ip(1), now)
        .unwrap();
    let code = cs.complete(bs.as_str(), "alice@example.com", now).unwrap();
    assert!(cs.redeem(code.as_str(), VERIFIER, now).is_ok());

    let dir = tempfile::tempdir().unwrap();
    let svc = service(&dir);
    let pair = svc.issue("alice@example.com", now).await.unwrap();
    assert_eq!(pair.expires_at, i64::MAX);
    let next = svc.refresh(&pair.refresh, now).await.unwrap();
    assert_eq!(next.expires_at, i64::MAX);
    assert!(svc.verify_access(&next.access, now).await.is_ok());

    let t = svc.mint_ticket(&alice(), now).unwrap();
    assert!(svc.consume_ticket(t.as_str(), now).is_ok());
}

// ------------------------------------------------ per-login cap of live codes

fn issue(cs: &CodeStore, login: &str, ipn: u8, now: i64) -> Result<String, AuthError> {
    let bs = cs.register_pending(&challenge(VERIFIER), REDIRECT, "st4te", ip(ipn), now)?;
    cs.complete(bs.as_str(), login, now)
        .map(|c| c.as_str().to_owned())
}

#[test]
fn ninth_live_code_for_a_login_is_refused_without_partial_state() {
    let cs = CodeStore::new();
    for _ in 0..MAX_LIVE_CODES_PER_LOGIN {
        issue(&cs, "alice@example.com", 1, T0).unwrap();
    }
    assert_eq!(cs.len(), MAX_LIVE_CODES_PER_LOGIN);
    let e = issue(&cs, "alice@example.com", 1, T0).unwrap_err();
    assert_eq!(e, AuthError::TooManyCodes);
    assert_eq!(
        cs.len(),
        MAX_LIVE_CODES_PER_LOGIN,
        "no pending, no code left"
    );
}

#[test]
fn too_many_codes_is_decided_before_minting_randomness() {
    let cs = CodeStore::new().with_rng(flaky_rng);
    for _ in 0..MAX_LIVE_CODES_PER_LOGIN {
        issue(&cs, "alice@example.com", 1, T0).unwrap();
    }
    let bs = cs
        .register_pending(&challenge(VERIFIER), REDIRECT, "st4te", ip(1), T0)
        .unwrap();
    // A failing RNG would answer `Rng`: the quota must answer first.
    rng_fails(true);
    let e = cs
        .complete(bs.as_str(), "alice@example.com", T0)
        .map(|_| ())
        .unwrap_err();
    rng_fails(false);
    assert_eq!(e, AuthError::TooManyCodes);
    assert_eq!(cs.len(), MAX_LIVE_CODES_PER_LOGIN);
}

#[test]
fn codes_expire_and_free_the_login_quota() {
    let cs = CodeStore::new();
    for _ in 0..MAX_LIVE_CODES_PER_LOGIN {
        issue(&cs, "alice@example.com", 1, T0).unwrap();
    }
    assert_eq!(
        issue(&cs, "alice@example.com", 1, T0 + CODE_TTL_SECS - 1).unwrap_err(),
        AuthError::TooManyCodes
    );
    assert!(issue(&cs, "alice@example.com", 1, T0 + CODE_TTL_SECS).is_ok());
}

#[test]
fn redeemed_codes_free_the_quota() {
    let cs = CodeStore::new();
    let mut first = String::new();
    for i in 0..MAX_LIVE_CODES_PER_LOGIN {
        let c = issue(&cs, "alice@example.com", 1, T0).unwrap();
        if i == 0 {
            first = c;
        }
    }
    assert_eq!(
        issue(&cs, "alice@example.com", 1, T0).unwrap_err(),
        AuthError::TooManyCodes
    );
    cs.redeem(&first, VERIFIER, T0).unwrap();
    assert!(issue(&cs, "alice@example.com", 1, T0).is_ok());
}

#[test]
fn quota_is_per_login_and_case_insensitive() {
    let cs = CodeStore::new();
    for i in 0..MAX_LIVE_CODES_PER_LOGIN {
        let l = if i % 2 == 0 {
            "alice@example.com"
        } else {
            "Alice@Example.COM"
        };
        issue(&cs, l, 1, T0).unwrap();
    }
    assert_eq!(
        issue(&cs, "ALICE@example.com", 1, T0).unwrap_err(),
        AuthError::TooManyCodes
    );
    // Another login is unaffected (within the global cap).
    assert!(issue(&cs, "bob@example.com", 1, T0).is_ok());
}
