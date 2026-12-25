//! OAuth client credentials in front of a provider: token fetched once and cached, sent as the bearer,
//! refetched after a 401, errors that never quote the endpoint's answer.

use std::sync::{Arc, Mutex};

use futures::StreamExt;
use neo_core::llm::{
    ChatMessage, ChatRequest, ClientCredentials, ErrorClass, Grant, LlmChunk, LlmClient, LlmConfig,
    LlmError, OAuthParams, TokenError, TokenSource,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    flavor: Option<String>,
    path: String,
    authorization: Option<String>,
    extra: std::collections::BTreeMap<String, String>,
    body: String,
}

type Handler = Arc<dyn Fn(&Seen, usize) -> (u16, String) + Send + Sync>;

/// A one-shot-per-connection HTTP server: `handler(request, nth request on that path)` answers.
async fn serve(handler: Handler) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let l2 = log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let (handler, log) = (handler.clone(), l2.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let (head_end, len) = loop {
                    let n = s.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        break (i + 4, len);
                    }
                };
                while buf.len() < head_end + len {
                    let n = s.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                }
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let method = head.split(' ').next().unwrap_or("").to_owned();
                let flavor = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("metadata-flavor")
                        .then(|| v.trim().to_owned())
                });
                let path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("")
                    .to_owned();
                let authorization = head.lines().find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("authorization")
                        .then(|| v.trim().to_owned())
                });
                let seen = Seen {
                    method,
                    flavor,
                    path: path.clone(),
                    authorization,
                    extra: head
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                        .collect(),
                    body: String::from_utf8_lossy(&buf[head_end..]).into_owned(),
                };
                let nth = {
                    let mut g = log.lock().unwrap();
                    let n = g.iter().filter(|x| x.path == path).count();
                    g.push(seen.clone());
                    n
                };
                let (code, body) = handler(&seen, nth);
                let ctype = if path.ends_with("/chat/completions") {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let resp = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            });
        }
    });
    (base, log)
}

const SSE_OK: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn params(base: &str, unique: &str, basic: bool) -> OAuthParams {
    OAuthParams {
        token_url: format!("{base}/token"),
        client_id: format!("client-{unique}"),
        scope: Some("api://litellm/.default".into()),
        audience: None,
        basic,
        ..Default::default()
    }
}

fn client(base: &str, creds: ClientCredentials) -> LlmClient {
    LlmClient::new(LlmConfig {
        base_url: format!("{base}/v1"),
        api_key: Some("never-used".into()),
        model: "m".into(),
        request_timeout: std::time::Duration::from_secs(5),
    })
    .with_token_source(Arc::new(creds))
}

fn req() -> ChatRequest {
    ChatRequest {
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "hi".into(),
            tool_calls: None,
            tool_call_id: None,
        }],
        model: "m".into(),
        ..Default::default()
    }
}

async fn run(c: &LlmClient) -> Result<Vec<LlmChunk>, LlmError> {
    let s = c.stream(req()).await?;
    s.collect::<Vec<_>>().await.into_iter().collect()
}

fn token_json(tok: &str, ttl: u64) -> String {
    format!("{{\"access_token\":\"{tok}\",\"token_type\":\"Bearer\",\"expires_in\":{ttl}}}")
}

fn secret(s: &'static str) -> neo_core::llm::SecretSource {
    Arc::new(move || Some(s.to_owned()))
}

#[tokio::test]
async fn the_token_is_fetched_once_with_basic_auth_cached_and_sent_as_the_bearer() {
    let (base, log) = serve(Arc::new(|r, _| {
        if r.path == "/token" {
            (200, token_json("tok-1", 3600))
        } else {
            (200, SSE_OK.to_owned())
        }
    }))
    .await;
    let c = client(
        &base,
        ClientCredentials::new(params(&base, "a", true), secret("s e&cret")),
    );
    run(&c).await.unwrap();
    run(&c).await.unwrap();
    let log = log.lock().unwrap();
    let tokens: Vec<_> = log.iter().filter(|s| s.path == "/token").collect();
    assert_eq!(tokens.len(), 1, "cached after the first fetch");
    // Basic base64("client-a:s+e%26cret") (form-encoded parts, RFC 6749 §2.3.1).
    assert_eq!(
        tokens[0].authorization.as_deref(),
        Some("Basic Y2xpZW50LWE6cytlJTI2Y3JldA==")
    );
    assert_eq!(
        tokens[0].body,
        "grant_type=client_credentials&scope=api%3A%2F%2Flitellm%2F.default"
    );
    let chats: Vec<_> = log
        .iter()
        .filter(|s| s.path.ends_with("/chat/completions"))
        .collect();
    assert_eq!(chats.len(), 2);
    assert!(chats
        .iter()
        .all(|c| c.authorization.as_deref() == Some("Bearer tok-1")));
}

#[tokio::test]
async fn post_style_puts_the_client_in_the_body_and_no_basic_header() {
    let (base, log) = serve(Arc::new(|r, _| {
        if r.path == "/token" {
            (200, token_json("tok-p", 3600))
        } else {
            (200, SSE_OK.to_owned())
        }
    }))
    .await;
    let c = client(
        &base,
        ClientCredentials::new(params(&base, "b", false), secret("sec")),
    );
    run(&c).await.unwrap();
    let log = log.lock().unwrap();
    let t = log.iter().find(|s| s.path == "/token").unwrap();
    assert_eq!(t.authorization, None);
    assert!(
        t.body.contains("client_id=client-b&client_secret=sec"),
        "{}",
        t.body
    );
}

#[tokio::test]
async fn a_401_from_the_provider_drops_the_token_and_retries_once_with_a_fresh_one() {
    let (base, log) = serve(Arc::new(|r, nth| {
        if r.path == "/token" {
            (200, token_json(if nth == 0 { "old" } else { "new" }, 3600))
        } else if r.authorization.as_deref() == Some("Bearer new") {
            (200, SSE_OK.to_owned())
        } else {
            (401, "{}".to_owned())
        }
    }))
    .await;
    let c = client(
        &base,
        ClientCredentials::new(params(&base, "c", true), secret("sec")),
    );
    run(&c).await.unwrap();
    let log = log.lock().unwrap();
    assert_eq!(log.iter().filter(|s| s.path == "/token").count(), 2);
}

#[tokio::test]
async fn a_still_401_after_the_retry_is_an_auth_error() {
    let (base, log) = serve(Arc::new(|r, nth| {
        if r.path == "/token" {
            (200, token_json(&format!("t{nth}"), 3600))
        } else {
            (401, "{}".to_owned())
        }
    }))
    .await;
    let c = client(
        &base,
        ClientCredentials::new(params(&base, "d", true), secret("sec")),
    );
    let e = run(&c).await.unwrap_err();
    assert_eq!(
        e,
        LlmError::Status {
            code: 401,
            class: ErrorClass::Auth,
            detail: Default::default(),
        }
    );
    // One fetch, one retry with a second fetch: no loop.
    assert_eq!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|s| s.path == "/token")
            .count(),
        2
    );
}

#[tokio::test]
async fn a_refused_client_is_an_auth_failure_that_never_quotes_the_answer() {
    let (base, _log) = serve(Arc::new(|r, _| {
        if r.path == "/token" {
            (
                401,
                "{\"error\":\"invalid_client\",\"error_description\":\"secret hunter2 at http://idp.internal\"}"
                    .to_owned(),
            )
        } else {
            (200, SSE_OK.to_owned())
        }
    }))
    .await;
    let creds = ClientCredentials::new(params(&base, "e", true), secret("hunter2"));
    let err = creds.token().await.unwrap_err();
    assert_eq!(err, TokenError::Refused("HTTP 401 (invalid_client)".into()));
    assert!(!format!("{err}{err:?}").contains("hunter2"));
    let c = client(
        &base,
        ClientCredentials::new(params(&base, "e", true), secret("hunter2")),
    );
    assert_eq!(
        run(&c).await.unwrap_err(),
        LlmError::Status {
            code: 401,
            class: ErrorClass::Auth,
            detail: Default::default(),
        }
    );
}

#[tokio::test]
async fn a_missing_secret_and_an_unusable_answer_are_reported_without_a_request_or_a_body() {
    let (base, log) = serve(Arc::new(|_, _| (200, "{\"access_token\":\"\"}".to_owned()))).await;
    let none: neo_core::llm::SecretSource = Arc::new(|| None);
    let e = ClientCredentials::new(params(&base, "f", true), none)
        .token()
        .await
        .unwrap_err();
    assert!(matches!(e, TokenError::Refused(_)));
    assert!(
        log.lock().unwrap().is_empty(),
        "no request without a secret"
    );
    let e = ClientCredentials::new(params(&base, "g", true), secret("x"))
        .token()
        .await
        .unwrap_err();
    assert!(matches!(e, TokenError::Unusable(_)));
}

#[tokio::test]
async fn a_short_lived_token_is_fetched_again_once_it_has_expired() {
    let (base, log) = serve(Arc::new(|r, nth| {
        if r.path == "/token" {
            (200, token_json(&format!("t{nth}"), 1))
        } else {
            (200, SSE_OK.to_owned())
        }
    }))
    .await;
    let creds = ClientCredentials::new(params(&base, "h", true), secret("sec"));
    assert_eq!(creds.token().await.unwrap(), "t0");
    assert_eq!(creds.token().await.unwrap(), "t0", "still valid");
    // expires_in 1 s with a quarter-lifetime margin: unusable after 0.75 s.
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert_eq!(creds.token().await.unwrap(), "t1");
    assert_eq!(
        log.lock()
            .unwrap()
            .iter()
            .filter(|s| s.path == "/token")
            .count(),
        2
    );
}

#[tokio::test]
async fn concurrent_callers_share_one_fetch() {
    let (base, log) = serve(Arc::new(|_, _| (200, token_json("shared", 3600)))).await;
    let creds = Arc::new(ClientCredentials::new(
        params(&base, "i", true),
        secret("sec"),
    ));
    let all = futures::future::join_all((0..8).map(|_| {
        let c = creds.clone();
        async move { c.token().await.unwrap() }
    }))
    .await;
    assert!(all.iter().all(|t| t == "shared"));
    assert_eq!(log.lock().unwrap().len(), 1);
}

// ---- Other grants -------------------------------------------------------------------------------

fn creds(p: OAuthParams, secret: Option<&'static str>) -> ClientCredentials {
    let s: neo_core::llm::SecretSource = Arc::new(move || secret.map(str::to_owned));
    ClientCredentials::new(p, s)
}

#[tokio::test]
async fn the_google_metadata_server_is_asked_with_its_header_and_no_secret() {
    let (base, log) = serve(Arc::new(|_, _| (200, token_json("meta-tok", 3600)))).await;
    let c = creds(
        OAuthParams {
            grant: Grant::GoogleMetadata,
            token_url: format!("{base}/computeMetadata/v1/instance/service-accounts/default/token"),
            ..Default::default()
        },
        None,
    );
    assert_eq!(c.token().await.unwrap(), "meta-tok");
    let log = log.lock().unwrap();
    assert_eq!(log[0].method, "GET");
    assert_eq!(log[0].flavor.as_deref(), Some("Google"));
}

#[tokio::test]
async fn a_client_assertion_and_a_token_exchange_send_the_file_token_and_no_secret_in_the_url() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("token");
    std::fs::write(&f, "k8s-projected.jwt\n").unwrap();
    let file = f.to_string_lossy().into_owned();
    let (base, log) = serve(Arc::new(|_, _| (200, token_json("fed", 3600)))).await;
    let ca = creds(
        OAuthParams {
            grant: Grant::ClientAssertion,
            token_url: format!("{base}/token"),
            client_id: "app-1".into(),
            scope: Some("api://x/.default".into()),
            assertion_file: Some(file.clone()),
            ..Default::default()
        },
        None,
    );
    assert_eq!(ca.token().await.unwrap(), "fed");
    let te = creds(
        OAuthParams {
            grant: Grant::TokenExchange,
            token_url: format!("{base}/sts"),
            audience: Some("//iam/pool".into()),
            assertion_file: Some(file),
            ..Default::default()
        },
        None,
    );
    assert_eq!(te.token().await.unwrap(), "fed");
    let log = log.lock().unwrap().clone();
    let a = &log[0].body;
    assert!(a.contains("client_assertion=k8s-projected.jwt") && a.contains("client_assertion_type=urn%3Aietf%3Aparams%3Aoauth%3Aclient-assertion-type%3Ajwt-bearer"), "{a}");
    assert!(log[0].authorization.is_none());
    let t = &log[1].body;
    assert!(
        t.contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Atoken-exchange")
            && t.contains("subject_token=k8s-projected.jwt")
            && t.contains("audience=%2F%2Fiam%2Fpool"),
        "{t}"
    );
    // A file that is gone is a refusal, not a request.
    let gone = creds(
        OAuthParams {
            grant: Grant::TokenExchange,
            token_url: format!("{base}/sts"),
            assertion_file: Some("/nonexistent/token".into()),
            ..Default::default()
        },
        None,
    );
    assert!(matches!(gone.token().await, Err(TokenError::Refused(_))));
}

const SA_PRIVATE_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDAt5EmTBjzENQv\nxYRBXaPqAQVk1+H4ygAgD8JKwCBEshG1E8fKk/QQZ1SFnZC2JqNQA2rhnR06SYx1\nIOPVjA5AoSu4/DRQ654AEBI3i4PMxntg2K1xJaRL2uFqNMY3CHGGBFhOHtdkf90N\nCZ2Los+7+FiaCjv/UDIdLGoml4Ob0a+Ilu/WuQrhCBFbAkKmzsBbH1W+0dza1VPp\nMMBpyM1aXiX1AoaWBnb4pQvwqn/Y/3JsK1uks2kER4X9ipC5N+oYk/pnyYKFhCZq\n+Sc4x0PlRBvxFJgPp+OEyCPomdTU2jcjJ7r94G4V5XJusbH6F70ovvfy+1KO1jJX\nzxhF/3BNAgMBAAECggEAAaxO68meL4ZWTPDy7N+8NCRLb2yS/es2acITHMdn1nb+\nEHBraFk/BGFJRZpOApY0v3MLORPR/o+95p5DmGgNhZ+URaINC+oHvxZ4UqH48JuF\nSf79uY/ImPFgGOsP1aA+8oW2v+3zTtZ5zRSZGPiDdKOAWbljj2rCeO02SQQtfnBM\nwTFRWX0makWcZGHbXBEIW5wCJfmGfOXsJNfbNV2hd0NDKVQWxACqRUyQ3UNlxCox\nFqdL8b3Lx8BSsthtIEpzvH87YxS5NhoWwoxQ3zX77bLxrBjLiJwv3EactSinvqB/\nghmqvVejwZX3eWFLWpARXl025JcPnJGZZLYqNh5uVwKBgQDzYooNno9NVGilR6vy\n2b/x+EOJB3y70B1BTbaDSllRewk29Ol2BFt+tcRtXH6mQhvCEqPqwJqe3I2LetmO\nAsyfsLrwXbgLwUhbzpKfseHazwLTOFyOf5O6GjY7OIcfD8+gIhB91zYrUqy+pzMv\nD1TEieKiGoBJ/zBSfWsRRFYkgwKBgQDKtLf/o6FY4kGAMAV9eFOllcwBQ2B7Ik/o\nzIVpg+oMP3/eNTMaC7y9nJxT5V83df5G+h+q/FZnnSHeXX9omJnmP0Nu/0WT4jox\nOQP+TLpcZ/oYZ0+yIFMUmORKW/GPwtIl1YX2UMWPIlGT79nUv+5jC5aZh1+MUZCb\nD/oVT8Qe7wKBgGVhX4YqzSB2D50BTNO89mJxephCwSdumjEQkP0BZFE3gfAddn4N\ndJtEVc0EIVFZ6jweDZ+EmSOhVWiLRMIN0nSWZlgngbmLyntLgfH5Y84EOvYG3S8S\nX1O/BWYHtukuadsXNW1lzw+ewYwtE3n/1dyEXx4NEfFA1j0WNxobMBLHAoGADgrO\n5Eq1lq610ueAudxoDwR9iWjdeio6Vuo0I8cbo5WSihYtYBSIEqqSuc0d932ZC9mv\n7+xjH/JmsjzP4rMPlj+zsDDG5SO63EYS3L77+gLJ9H7TqodKuhaNWglchpT8cdqE\n2TdnOC8sb48iC/bv0LSwzhnuqI3N8q/8pxVLhMkCgYEAr+loQ5uHP9T2NY/nsFrW\nafVpL5G/WRCmqZxyAJGfzuwuxPUaVpkCqZIlBb99UZzdj8EwJsE5vkE0Nh/IT26n\nbF2L88/330m3X9GQsBBG7ywLNqFrnYnTH+1HIqHTt1nhoWoe6+bmKjMMBJ7XnZ3O\nKvxY5L+SVOaTOAUSA/dJF0U=\n-----END PRIVATE KEY-----\n";
const SA_PUBLIC_DER_B64: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwLeRJkwY8xDUL8WEQV2j6gEFZNfh+MoAIA/CSsAgRLIRtRPHypP0EGdUhZ2QtiajUANq4Z0dOkmMdSDj1YwOQKEruPw0UOueABASN4uDzMZ7YNitcSWkS9rhajTGNwhxhgRYTh7XZH/dDQmdi6LPu/hYmgo7/1AyHSxqJpeDm9GviJbv1rkK4QgRWwJCps7AWx9VvtHc2tVT6TDAacjNWl4l9QKGlgZ2+KUL8Kp/2P9ybCtbpLNpBEeF/YqQuTfqGJP6Z8mChYQmavknOMdD5UQb8RSYD6fjhMgj6JnU1No3Iye6/eBuFeVybrGx+he9KL738vtSjtYyV88YRf9wTQIDAQAB";

#[tokio::test]
async fn a_service_account_key_is_signed_into_a_jwt_the_public_key_verifies() {
    let (base, log) = serve(Arc::new(|_, _| (200, token_json("google-tok", 3600)))).await;
    let key = serde_json::json!({
        "type": "service_account",
        "client_email": "neo@proj.iam.gserviceaccount.com",
        "private_key": SA_PRIVATE_KEY,
        "token_uri": format!("{base}/token"),
    })
    .to_string();
    let key: &'static str = Box::leak(key.into_boxed_str());
    let c = creds(
        OAuthParams {
            grant: Grant::JwtBearer,
            ..Default::default()
        },
        Some(key),
    );
    assert_eq!(c.token().await.unwrap(), "google-tok");
    let body = log.lock().unwrap()[0].body.clone();
    assert!(
        body.starts_with(
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer&assertion="
        ),
        "{body}"
    );
    let jwt = body.split("assertion=").nth(1).unwrap();
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3);
    let b64 = |s: &str| {
        // base64url without padding.
        let mut t = s.replace('-', "+").replace('_', "/");
        while !t.len().is_multiple_of(4) {
            t.push('=');
        }
        let t = t.into_bytes();
        let mut out = Vec::new();
        for c in t.chunks(4) {
            let v: Vec<u32> = c
                .iter()
                .map(|b| match b {
                    b'A'..=b'Z' => (b - b'A') as u32,
                    b'a'..=b'z' => (b - b'a' + 26) as u32,
                    b'0'..=b'9' => (b - b'0' + 52) as u32,
                    b'+' => 62,
                    b'/' => 63,
                    _ => 0,
                })
                .collect();
            let n = v[0] << 18 | v[1] << 12 | v[2] << 6 | v[3];
            out.push((n >> 16) as u8);
            if c[2] != b'=' {
                out.push((n >> 8) as u8);
            }
            if c[3] != b'=' {
                out.push(n as u8);
            }
        }
        out
    };
    let claims: serde_json::Value = serde_json::from_slice(&b64(parts[1])).unwrap();
    assert_eq!(claims["iss"], "neo@proj.iam.gserviceaccount.com");
    assert_eq!(
        claims["scope"],
        "https://www.googleapis.com/auth/cloud-platform"
    );
    assert_eq!(claims["aud"], format!("{base}/token"));
    // The signature verifies with the public half of the key.
    let der = b64(SA_PUBLIC_DER_B64);
    let signed = format!("{}.{}", parts[0], parts[1]);
    ring::signature::UnparsedPublicKey::new(
        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        spki_key(&der),
    )
    .verify(signed.as_bytes(), &b64(parts[2]))
    .expect("the JWT signature verifies");
}

/// The RSAPublicKey (270 bytes for a 2048-bit key) at the end of a SubjectPublicKeyInfo DER.
fn spki_key(spki: &[u8]) -> Vec<u8> {
    assert_eq!(spki.len(), 294, "a 2048-bit RSA SubjectPublicKeyInfo");
    spki[spki.len() - 270..].to_vec()
}

// ---- Gateways (headers, query) and Claude on Vertex -----------------------------------------------

#[tokio::test]
async fn gateway_headers_and_query_are_sent_with_secrets_expanded_and_a_missing_one_sends_nothing()
{
    let (base, log) = serve(Arc::new(|_, _| (200, SSE_OK.to_owned()))).await;
    let mk = |vars: neo_core::llm::VarSource| {
        LlmClient::new(LlmConfig {
            base_url: format!("{base}/v1"),
            api_key: Some("k".into()),
            model: "m".into(),
            request_timeout: std::time::Duration::from_secs(5),
        })
        .with_extras(
            vec![("x-portkey-api-key".into(), "pk-${PORTKEY}".into())],
            vec![("api-version".into(), "2024-10-21".into())],
            vars,
        )
    };
    run(&mk(Arc::new(|n| {
        (n == "PORTKEY").then(|| "abc".to_owned())
    })))
    .await
    .unwrap();
    let e = run(&mk(Arc::new(|_| None))).await.unwrap_err();
    assert_eq!(
        e,
        LlmError::Status {
            code: 401,
            class: ErrorClass::Auth,
            detail: Default::default(),
        }
    );
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 1, "the second request was never sent");
    assert!(
        log[0].path.contains("api-version=2024-10-21"),
        "{}",
        log[0].path
    );
    assert_eq!(
        log[0].extra.get("x-portkey-api-key").map(String::as_str),
        Some("pk-abc")
    );
}

#[tokio::test]
async fn claude_on_vertex_puts_the_model_in_the_url_and_the_version_in_the_body_with_a_bearer_token(
) {
    let (base, log) = serve(Arc::new(|r, _| {
        if r.path == "/token" {
            (200, token_json("g-tok", 3600))
        } else {
            // Anthropic Messages stream: one text delta, then the end.
            (
                200,
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
                    .to_owned(),
            )
        }
    }))
    .await;
    let c = LlmClient::new(LlmConfig {
        base_url: format!("{base}/v1/projects/p/locations/us-east5/publishers/anthropic/models"),
        api_key: None,
        model: "claude-sonnet-4@20250514".into(),
        request_timeout: std::time::Duration::from_secs(5),
    })
    .with_anthropic_vertex()
    .with_token_source(Arc::new(ClientCredentials::new(
        params(&base, "v", true),
        secret("s"),
    )));
    let mut r = req();
    r.model = "claude-sonnet-4@20250514".into();
    let chunks: Vec<_> = c.stream(r).await.unwrap().collect::<Vec<_>>().await;
    assert!(
        chunks
            .iter()
            .any(|c| matches!(c, Ok(LlmChunk::ContentDelta(t)) if t == "hi")),
        "{chunks:?}"
    );
    let log = log.lock().unwrap();
    let call = log.iter().find(|s| s.path.contains("RawPredict")).unwrap();
    assert!(
        call.path
            .ends_with("/claude-sonnet-4@20250514:streamRawPredict"),
        "{}",
        call.path
    );
    assert_eq!(call.authorization.as_deref(), Some("Bearer g-tok"));
    let body: serde_json::Value = serde_json::from_str(&call.body).unwrap();
    assert!(body.get("model").is_none());
    assert_eq!(body["anthropic_version"], "vertex-2023-10-16");
}
