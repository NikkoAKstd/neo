//! OAuth 2.0 client credentials (RFC 6749 §4.4) for a model provider that sits behind an identity
//! provider: LiteLLM proxy with its JWT auth, an API gateway of the company, any OpenAI-compatible
//! endpoint that wants `Authorization: Bearer <access token>` issued by Okta, Entra ID, Keycloak...
//!
//! The server asks the IdP's token endpoint for an access token with its own `client_id` and
//! `client_secret`, keeps it until shortly before it expires, and puts it in the `Authorization`
//! header of the provider's requests. Properties:
//! - one request at a time to the token endpoint (the cache lock is held while fetching), however many
//!   model calls start together; the cache is shared by every client that uses the same endpoint,
//!   client, scope and audience;
//! - the secret is read through a closure at each fetch (a secret saved in the vault applies without a
//!   restart) and never leaves the request to the token endpoint;
//! - no redirect is followed, the answer is capped, and no error message quotes the answer's body (it
//!   may echo the secret or an internal URL): at most the standard `error` code (`invalid_client`...).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How the access token is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Grant {
    /// RFC 6749 §4.4: `client_id` + secret (the usual IdP setup: Okta, Entra ID, Keycloak, Auth0).
    #[default]
    ClientCredentials,
    /// RFC 7523, Google service account: the secret is the JSON key; the server signs a JWT (RS256)
    /// and exchanges it for an access token.
    JwtBearer,
    /// The metadata server of a Google VM or GKE workload identity: no secret at all.
    GoogleMetadata,
    /// Client credentials with a JWT as the client's proof (`client_assertion`) read from a file, e.g.
    /// the projected service account token of Kubernetes (Entra ID workload identity, Keycloak
    /// federated client): no secret to store.
    ClientAssertion,
    /// RFC 8693 token exchange: a token read from a file (the Kubernetes projected token) is traded for
    /// an access token (Google workload identity federation STS, Keycloak, Okta).
    TokenExchange,
}

/// The settings of one token source.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OAuthParams {
    pub grant: Grant,
    /// Token endpoint (empty for `JwtBearer`: the key's `token_uri`; for `GoogleMetadata`: the metadata server).
    pub token_url: String,
    pub client_id: String,
    /// `scope` of the grant (Entra ID: `api://<id>/.default`; Google: `https://www.googleapis.com/auth/cloud-platform`).
    pub scope: Option<String>,
    /// `audience` of the grant (Auth0, token exchange).
    pub audience: Option<String>,
    /// `true`: the client authenticates with HTTP Basic (RFC 6749 §2.3.1, the usual choice);
    /// `false`: `client_id` and `client_secret` in the form body.
    pub basic: bool,
    /// File holding the JWT (`ClientAssertion`, `TokenExchange`), re-read at each fetch (it rotates).
    pub assertion_file: Option<String>,
    /// `subject_token_type` of a token exchange (default: a JWT).
    pub subject_token_type: Option<String>,
}

/// Why no token could be had.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    /// The IdP refused the client, or the secret is missing: retrying does not help until it is fixed.
    #[error("token endpoint refused the client credentials: {0}")]
    Refused(String),
    #[error("token endpoint unreachable: {0}")]
    Network(String),
    #[error("token endpoint timeout")]
    Timeout,
    /// The endpoint answered, but not with a usable token.
    #[error("token endpoint answered something unusable: {0}")]
    Unusable(String),
}

/// Gives the bearer token of a provider.
#[async_trait::async_trait]
pub trait TokenSource: Send + Sync {
    /// A token valid now (fetched and cached as needed).
    async fn token(&self) -> Result<String, TokenError>;
    /// Forgets the cached token (the provider answered 401 to it: revoked, or the clock is off).
    async fn invalidate(&self);
}

/// Reads the client secret now.
pub type SecretSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Answer of the token endpoint is read up to this many bytes.
const MAX_ANSWER: usize = 64 * 1024;
const MAX_TOKEN: usize = 8 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Lifetime assumed when the endpoint gives none, and the ceiling of any lifetime.
const DEFAULT_TTL: Duration = Duration::from_secs(300);
const MAX_TTL: Duration = Duration::from_secs(24 * 3600);

struct Cached {
    token: String,
    /// When to stop using it (a margin before its real expiry).
    use_until: Instant,
}

/// The cache of one (endpoint, client, scope, audience, method): shared, see [`ClientCredentials::new`].
#[derive(Default)]
struct Slot {
    cached: tokio::sync::Mutex<Option<Cached>>,
}

fn slots() -> &'static Mutex<HashMap<String, Arc<Slot>>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Arc<Slot>>>> = OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

/// The identity Azure gives a pod (workload identity): no secret, a token Kubernetes writes in a file
/// and renews. The variables are the ones Azure's own libraries read; the Helm chart sets them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AzureWorkload {
    pub client_id: String,
    pub tenant_id: String,
    pub token_file: String,
    /// `https://login.microsoftonline.com` unless the cloud is another.
    pub authority: String,
}

/// The variable that names the file: its presence says the pod has an identity.
pub const AZURE_TOKEN_FILE_ENV: &str = "AZURE_FEDERATED_TOKEN_FILE";

impl AzureWorkload {
    /// From the environment `get` reads; the error names the variable that is missing.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<AzureWorkload, String> {
        let need = |name: &str| {
            get(name)
                .filter(|v| !v.trim().is_empty())
                .ok_or_else(|| format!("{name} is not set"))
        };
        Ok(AzureWorkload {
            client_id: need("AZURE_CLIENT_ID")?,
            tenant_id: need("AZURE_TENANT_ID")?,
            token_file: need(AZURE_TOKEN_FILE_ENV)?,
            authority: need("AZURE_AUTHORITY_HOST")
                .unwrap_or_else(|_| "https://login.microsoftonline.com".into())
                .trim_end_matches('/')
                .to_owned(),
        })
    }

    /// How to ask for an access token of `scope` with this identity.
    pub fn oauth(&self, scope: &str) -> OAuthParams {
        OAuthParams {
            grant: Grant::ClientAssertion,
            token_url: format!("{}/{}/oauth2/v2.0/token", self.authority, self.tenant_id),
            client_id: self.client_id.clone(),
            scope: Some(scope.to_owned()),
            assertion_file: Some(self.token_file.clone()),
            ..OAuthParams::default()
        }
    }
}

/// A [`TokenSource`] speaking to a token endpoint.
pub struct ClientCredentials {
    params: OAuthParams,
    secret: SecretSource,
    slot: Arc<Slot>,
    http: reqwest::Client,
}

impl ClientCredentials {
    pub fn new(params: OAuthParams, secret: SecretSource) -> ClientCredentials {
        let key = format!(
            "{:?}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
            params.grant,
            params.token_url,
            params.client_id,
            params.scope.as_deref().unwrap_or(""),
            params.audience.as_deref().unwrap_or(""),
            params.basic,
            params.assertion_file.as_deref().unwrap_or("")
        );
        let slot = slots()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(key)
            .or_default()
            .clone();
        let http = crate::outbound::client_builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(FETCH_TIMEOUT)
            .build()
            .expect("reqwest client (rustls) must build");
        ClientCredentials {
            params,
            secret,
            slot,
            http,
        }
    }

    /// The request that asks for a token, by grant.
    fn request(&self) -> Result<reqwest::RequestBuilder, TokenError> {
        let p = &self.params;
        let secret = (self.secret)().filter(|s| !s.trim().is_empty());
        let need_secret = || {
            secret
                .clone()
                .ok_or_else(|| TokenError::Refused("the client secret is not set".into()))
        };
        let read_file = || -> Result<String, TokenError> {
            let path = p
                .assertion_file
                .as_deref()
                .ok_or_else(|| TokenError::Refused("no assertion file is configured".into()))?;
            std::fs::read_to_string(path)
                .map(|t| t.trim().to_owned())
                .ok()
                .filter(|t| !t.is_empty() && t.len() <= MAX_TOKEN * 4)
                .ok_or_else(|| TokenError::Refused("the assertion file cannot be read".into()))
        };
        let mut form = String::new();
        let mut field = |k: &str, v: &str| {
            if !form.is_empty() {
                form.push('&');
            }
            form.push_str(k);
            form.push('=');
            form.push_str(&form_encode(v));
        };
        let scope = p.scope.as_deref().filter(|s| !s.is_empty());
        let audience = p.audience.as_deref().filter(|s| !s.is_empty());
        let mut basic_auth = None;
        let url = match p.grant {
            Grant::GoogleMetadata => {
                let url = if p.token_url.is_empty() {
                    "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token"
                } else {
                    &p.token_url
                };
                return Ok(self
                    .http
                    .get(url)
                    .header("metadata-flavor", "Google")
                    .header("accept", "application/json"));
            }
            Grant::ClientCredentials => {
                let secret = need_secret()?;
                field("grant_type", "client_credentials");
                if let Some(s) = scope {
                    field("scope", s);
                }
                if let Some(a) = audience {
                    field("audience", a);
                }
                if p.basic {
                    basic_auth = Some(format!(
                        "{}:{}",
                        form_encode(&p.client_id),
                        form_encode(&secret)
                    ));
                } else {
                    field("client_id", &p.client_id);
                    field("client_secret", &secret);
                }
                p.token_url.clone()
            }
            Grant::JwtBearer => {
                let key: serde_json::Value =
                    serde_json::from_str(&need_secret()?).map_err(|_| {
                        TokenError::Refused("the service account key is not JSON".into())
                    })?;
                let get = |k: &str| key.get(k).and_then(|v| v.as_str()).unwrap_or("");
                let token_uri = if p.token_url.is_empty() {
                    get("token_uri")
                } else {
                    &p.token_url
                };
                let token_uri = if token_uri.is_empty() {
                    "https://oauth2.googleapis.com/token"
                } else {
                    token_uri
                };
                let scope = scope.unwrap_or("https://www.googleapis.com/auth/cloud-platform");
                let jwt =
                    sign_rs256_jwt(get("private_key"), get("client_email"), scope, token_uri)?;
                field("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer");
                field("assertion", &jwt);
                token_uri.to_owned()
            }
            Grant::ClientAssertion => {
                field("grant_type", "client_credentials");
                field("client_id", &p.client_id);
                field(
                    "client_assertion_type",
                    "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
                );
                field("client_assertion", &read_file()?);
                if let Some(s) = scope {
                    field("scope", s);
                }
                p.token_url.clone()
            }
            Grant::TokenExchange => {
                field(
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:token-exchange",
                );
                field("subject_token", &read_file()?);
                field(
                    "subject_token_type",
                    p.subject_token_type
                        .as_deref()
                        .filter(|t| !t.is_empty())
                        .unwrap_or("urn:ietf:params:oauth:token-type:jwt"),
                );
                field(
                    "requested_token_type",
                    "urn:ietf:params:oauth:token-type:access_token",
                );
                if let Some(s) = scope {
                    field("scope", s);
                }
                if let Some(a) = audience {
                    field("audience", a);
                }
                if let (false, Some(secret)) = (p.client_id.is_empty(), secret.as_ref()) {
                    basic_auth = Some(format!(
                        "{}:{}",
                        form_encode(&p.client_id),
                        form_encode(secret)
                    ));
                }
                p.token_url.clone()
            }
        };
        let mut rb = self
            .http
            .post(url)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("accept", "application/json")
            .body(form);
        if let Some(cred) = basic_auth {
            rb = rb.header(
                "authorization",
                format!("Basic {}", base64(cred.as_bytes())),
            );
        }
        Ok(rb)
    }

    async fn fetch(&self) -> Result<(String, Duration), TokenError> {
        let rb = self.request()?;
        let resp = match tokio::time::timeout(FETCH_TIMEOUT, rb.send()).await {
            Err(_) => return Err(TokenError::Timeout),
            Ok(Err(e)) if e.is_timeout() => return Err(TokenError::Timeout),
            Ok(Err(e)) => return Err(TokenError::Network(e.without_url().to_string())),
            Ok(Ok(r)) => r,
        };
        let status = resp.status();
        let body = match tokio::time::timeout(FETCH_TIMEOUT, read_capped(resp)).await {
            Err(_) => return Err(TokenError::Timeout),
            Ok(b) => b,
        };
        let doc: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        if !status.is_success() {
            // The standard `error` code only (`invalid_client`, `invalid_scope`...), never the rest.
            let code = doc
                .get("error")
                .and_then(|e| e.as_str())
                .filter(|e| {
                    !e.is_empty()
                        && e.len() <= 40
                        && e.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                })
                .map(|e| format!(" ({e})"))
                .unwrap_or_default();
            let what = format!("HTTP {}{code}", status.as_u16());
            return Err(if status.is_client_error() {
                TokenError::Refused(what)
            } else {
                TokenError::Unusable(what)
            });
        }
        let token = doc
            .get("access_token")
            .and_then(|t| t.as_str())
            .filter(|t| {
                !t.is_empty() && t.len() <= MAX_TOKEN && t.bytes().all(|b| b.is_ascii_graphic())
            })
            .ok_or_else(|| TokenError::Unusable("no usable access_token".into()))?;
        if let Some(t) = doc.get("token_type").and_then(|t| t.as_str()) {
            if !t.eq_ignore_ascii_case("bearer") {
                return Err(TokenError::Unusable(format!(
                    "token_type is not bearer ({})",
                    t.chars().take(16).collect::<String>()
                )));
            }
        }
        let ttl = doc
            .get("expires_in")
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_TTL)
            .min(MAX_TTL);
        Ok((token.to_owned(), ttl))
    }
}

#[async_trait::async_trait]
impl TokenSource for ClientCredentials {
    async fn token(&self) -> Result<String, TokenError> {
        // The lock is held while fetching: concurrent callers wait for the one fetch and reuse it.
        let mut cached = self.slot.cached.lock().await;
        if let Some(c) = cached.as_ref() {
            if Instant::now() < c.use_until {
                return Ok(c.token.clone());
            }
        }
        let (token, ttl) = self.fetch().await?;
        // Refresh a little before the real expiry: a quarter of the lifetime, at most a minute.
        let margin = (ttl / 4).min(Duration::from_secs(60));
        *cached = Some(Cached {
            token: token.clone(),
            use_until: Instant::now() + ttl.saturating_sub(margin),
        });
        Ok(token)
    }

    async fn invalidate(&self) {
        *self.slot.cached.lock().await = None;
    }
}

async fn read_capped(mut resp: reqwest::Response) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        if out.len() + chunk.len() > MAX_ANSWER {
            return Vec::new();
        }
        out.extend_from_slice(&chunk);
    }
    out
}

/// `application/x-www-form-urlencoded` encoding of one value.
fn form_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// A JWT signed with RS256 by a PEM (PKCS#8) private key: the assertion of a Google service account.
fn sign_rs256_jwt(pem: &str, iss: &str, scope: &str, aud: &str) -> Result<String, TokenError> {
    let refused = |m: &str| TokenError::Refused(m.to_owned());
    if pem.is_empty() || iss.is_empty() {
        return Err(refused(
            "the service account key has no private_key or client_email",
        ));
    }
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    let der = base64_decode(&body)
        .ok_or_else(|| refused("the service account private key is not PEM"))?;
    let key = ring::signature::RsaKeyPair::from_pkcs8(&der)
        .map_err(|_| refused("the service account private key is not a PKCS#8 RSA key"))?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let header = base64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims =
        serde_json::json!({"iss": iss, "scope": scope, "aud": aud, "iat": now, "exp": now + 3600});
    let signing_input = format!("{header}.{}", base64url(claims.to_string().as_bytes()));
    let mut sig = vec![0u8; key.public().modulus_len()];
    key.sign(
        &ring::signature::RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        signing_input.as_bytes(),
        &mut sig,
    )
    .map_err(|_| refused("the service account key cannot sign"))?;
    Ok(format!("{signing_input}.{}", base64url(&sig)))
}

fn base64url(data: &[u8]) -> String {
    base64(data)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_form_encoding_follow_the_rfcs() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(form_encode("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
        assert_eq!(form_encode("AZaz09-._~"), "AZaz09-._~");
    }
}
