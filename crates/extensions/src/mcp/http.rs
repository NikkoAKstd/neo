//! Transport HTTP « streamable » : `POST <url>` par message, réponse JSON ou flux SSE lu
//! jusqu'à la réponse de l'id demandé ; aucune redirection suivie ; corps bornés ;
//! `Mcp-Session-Id` mémorisé et renvoyé ; `MCP-Protocol-Version` après l'initialisation.
//!
//! Les erreurs ne portent ni l'URL (sa requête peut porter un secret) ni les en-têtes.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use reqwest::{redirect, StatusCode};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::transport::{parse_message, McpTransport};
use super::{McpError, MCP_HTTP_MAX_BODY, MCP_MAX_MESSAGE_BYTES};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DELETE_TIMEOUT: Duration = Duration::from_secs(5);
/// Messages reçus en attente de la tâche lectrice du client.
const QUEUE: usize = 64;
const SESSION_ID_MAX: usize = 1024;
const SESSION_HEADER: &str = "mcp-session-id";
const VERSION_HEADER: &str = "mcp-protocol-version";
const EXPIRED: &str = "MCP session expired";

/// Le client `reqwest` attendu par [`HttpTransport`] : aucune redirection suivie, délai
/// de connexion de 10 s. Pas de repli sur un client par défaut : il suivrait les
/// redirections.
pub fn http_client() -> Result<reqwest::Client, McpError> {
    neo_core::outbound::client_builder()
        .redirect(redirect::Policy::none())
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .map_err(|_| McpError::Unavailable("cannot build the HTTP client".into()))
}

/// Fournit l'en-tête `Authorization` d'un serveur `auth: oauth` à chaque requête HTTP.
/// La valeur ne passe ni par le modèle ni par le démon d'outils : elle est posée ici,
/// marquée sensible, et ne figure dans aucune erreur.
#[async_trait]
pub trait McpAuth: Send + Sync {
    /// La valeur de `Authorization` (`Bearer …`), rafraîchie si besoin ; `None` : pas de
    /// jeton valide (le serveur n'est pas connecté).
    async fn authorization(&self) -> Option<String>;
    /// Le serveur a répondu 401 avec ce jeton : l'invalide (et le rafraîchit si possible) ;
    /// vrai s'il vaut la peine de réessayer une fois.
    async fn unauthorized(&self) -> bool;
}

#[derive(Default)]
struct Session {
    id: Option<HeaderValue>,
    version: Option<HeaderValue>,
    /// La requête `initialize`, rejouée une fois si la session expire.
    init: Option<Value>,
}

enum Outcome {
    Done,
    /// 404 sur une session envoyée : l'id de cette session.
    Expired(HeaderValue),
}

pub struct HttpTransport {
    url: reqwest::Url,
    headers: HeaderMap,
    client: reqwest::Client,
    tx: mpsc::Sender<Value>,
    rx: tokio::sync::Mutex<mpsc::Receiver<Value>>,
    session: Mutex<Session>,
    /// Sérialise les ré-initialisations : des requêtes concurrentes qui trouvent la même
    /// session expirée n'en font qu'une.
    reinit_lock: tokio::sync::Mutex<()>,
    closed: CancellationToken,
    auth: Option<Arc<dyn McpAuth>>,
}

impl HttpTransport {
    /// `headers_resolved` : en-têtes déjà résolus (secrets compris), marqués sensibles.
    /// `client` : celui de [`http_client`] (une redirection suivie serait invisible ici).
    pub fn new(
        url: &str,
        headers_resolved: Vec<(String, String)>,
        client: reqwest::Client,
    ) -> Result<HttpTransport, McpError> {
        Self::new_with_auth(url, headers_resolved, client, None)
    }

    /// [`HttpTransport::new`] avec un fournisseur d'`Authorization` (OAuth).
    pub fn new_with_auth(
        url: &str,
        headers_resolved: Vec<(String, String)>,
        client: reqwest::Client,
        auth: Option<Arc<dyn McpAuth>>,
    ) -> Result<HttpTransport, McpError> {
        let url = reqwest::Url::parse(url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .ok_or_else(|| McpError::Protocol("invalid MCP server URL".into()))?;
        let mut headers = HeaderMap::new();
        for (name, value) in headers_resolved {
            let bad = || McpError::Protocol(format!("invalid header {}", super::clip(&name, 64)));
            let n = HeaderName::from_bytes(name.as_bytes()).map_err(|_| bad())?;
            let mut v = HeaderValue::from_str(&value).map_err(|_| bad())?;
            v.set_sensitive(true);
            headers.insert(n, v);
        }
        let (tx, rx) = mpsc::channel(QUEUE);
        Ok(HttpTransport {
            url,
            headers,
            client,
            tx,
            rx: tokio::sync::Mutex::new(rx),
            session: Mutex::new(Session::default()),
            reinit_lock: tokio::sync::Mutex::new(()),
            closed: CancellationToken::new(),
            auth,
        })
    }

    /// Rejoue `initialize` et `notifications/initialized` sans livrer leurs réponses, sauf
    /// si une autre requête a déjà remplacé la session `expired`. La version renvoyée est
    /// revérifiée (HTTP : `2025-06-18` ou `2025-03-26`).
    async fn reinit(&self, expired: &HeaderValue) -> Result<(), McpError> {
        let _one = self.reinit_lock.lock().await;
        let init = {
            let mut s = self.session.lock().unwrap();
            if s.id.as_ref().is_some_and(|id| id != expired) {
                return Ok(());
            }
            s.id = None;
            s.version = None;
            s.init.clone()
        }
        .ok_or_else(|| McpError::Protocol(EXPIRED.into()))?;
        if let Outcome::Expired(_) = self.post(&init, false).await? {
            return Err(McpError::Protocol(EXPIRED.into()));
        }
        let version = self.session.lock().unwrap().version.clone();
        let v = version.as_ref().and_then(|v| v.to_str().ok()).unwrap_or("");
        if !matches!(v, "2025-06-18" | "2025-03-26") {
            return Err(McpError::Protocol(format!(
                "unsupported MCP protocol version {v}"
            )));
        }
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        match self.post(&note, false).await? {
            Outcome::Done => Ok(()),
            Outcome::Expired(_) => Err(McpError::Protocol(EXPIRED.into())),
        }
    }

    /// [`HttpTransport::post_once`] ; avec OAuth, le jeton courant est posé, et un 401 le
    /// fait invalider puis réessayer UNE fois.
    async fn post(&self, msg: &Value, deliver: bool) -> Result<Outcome, McpError> {
        let Some(auth) = self.auth.clone() else {
            return self.post_once(msg, deliver, None).await;
        };
        let unauthorized = || McpError::Remote {
            code: 401,
            message: "unauthorized".into(),
        };
        let token = auth.authorization().await.ok_or_else(unauthorized)?;
        match self.post_once(msg, deliver, Some(&token)).await {
            Err(McpError::Remote { code: 401, .. }) if auth.unauthorized().await => {
                let again = auth.authorization().await.ok_or_else(unauthorized)?;
                self.post_once(msg, deliver, Some(&again)).await
            }
            other => other,
        }
    }

    async fn post_once(
        &self,
        msg: &Value,
        deliver: bool,
        bearer: Option<&str>,
    ) -> Result<Outcome, McpError> {
        let method = msg.get("method").and_then(Value::as_str);
        let is_init = method == Some("initialize");
        // Seule une requête (méthode + id) attend une réponse.
        let req_id = method.and(msg.get("id")).filter(|i| !i.is_null()).cloned();
        let (sid, version) = {
            let s = self.session.lock().unwrap();
            (s.id.clone(), s.version.clone())
        };
        let body = serde_json::to_vec(msg)
            .map_err(|_| McpError::Protocol("unserializable message".into()))?;
        let mut rb = self
            .client
            .post(self.url.clone())
            .headers(self.headers.clone())
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        if let Some(token) = bearer {
            let mut v = HeaderValue::from_str(token)
                .map_err(|_| McpError::Protocol("invalid authorization value".into()))?;
            v.set_sensitive(true);
            rb = rb.header(AUTHORIZATION, v);
        }
        if let Some(s) = &sid {
            rb = rb.header(SESSION_HEADER, s.clone());
        }
        if !is_init {
            if let Some(v) = version {
                rb = rb.header(VERSION_HEADER, v);
            }
        }
        let resp = tokio::select! {
            r = rb.send() => r.map_err(net_error)?,
            _ = self.closed.cancelled() => return Err(McpError::Closed),
        };
        let status = resp.status();
        if status.is_redirection() {
            return Err(McpError::Protocol("redirects are not followed".into()));
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(McpError::Remote {
                code: i64::from(status.as_u16()),
                message: "unauthorized".into(),
            });
        }
        if status == StatusCode::NOT_FOUND {
            if let Some(sid) = sid {
                return Ok(Outcome::Expired(sid));
            }
        }
        if !status.is_success() {
            return Err(McpError::Unavailable(format!(
                "HTTP status {}",
                status.as_u16()
            )));
        }
        if let Some(v) = resp.headers().get(SESSION_HEADER) {
            let b = v.as_bytes();
            if b.is_empty()
                || b.len() > SESSION_ID_MAX
                || !b.iter().all(|c| (0x21..=0x7e).contains(c))
            {
                return Err(McpError::Protocol("invalid Mcp-Session-Id".into()));
            }
            self.session.lock().unwrap().id = Some(v.clone());
        }
        let Some(req_id) = req_id else {
            return Ok(Outcome::Done);
        };
        if resp
            .content_length()
            .is_some_and(|n| n > MCP_HTTP_MAX_BODY as u64)
        {
            return Err(McpError::TooLarge);
        }
        let ctype = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(|v| v.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let found = match ctype.as_str() {
            "application/json" => {
                let body = self.read_capped(resp).await?;
                let mut found = false;
                match parse_message(&body)? {
                    Value::Array(batch) => {
                        for m in batch {
                            found |= self.incoming(m, &req_id, is_init, deliver).await?;
                        }
                    }
                    m => found = self.incoming(m, &req_id, is_init, deliver).await?,
                }
                found
            }
            "text/event-stream" => self.read_sse(resp, &req_id, is_init, deliver).await?,
            _ => {
                return Err(McpError::Protocol(
                    "unexpected response content type".into(),
                ))
            }
        };
        if !found {
            return Err(McpError::Protocol("no response for the request".into()));
        }
        Ok(Outcome::Done)
    }

    async fn next_chunk(
        &self,
        resp: &mut reqwest::Response,
    ) -> Result<Option<bytes::Bytes>, McpError> {
        tokio::select! {
            c = resp.chunk() => c.map_err(net_error),
            _ = self.closed.cancelled() => Err(McpError::Closed),
        }
    }

    async fn read_capped(&self, mut resp: reqwest::Response) -> Result<Vec<u8>, McpError> {
        let mut body = Vec::new();
        while let Some(chunk) = self.next_chunk(&mut resp).await? {
            if body.len() + chunk.len() > MCP_HTTP_MAX_BODY {
                return Err(McpError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }

    /// Lit un flux SSE jusqu'à la réponse de `req_id` (vrai) ou sa fin (faux). Chaque
    /// octet n'est examiné qu'une fois pour trouver les fins de ligne (`\n`, `\r\n`, `\r`).
    async fn read_sse(
        &self,
        mut resp: reqwest::Response,
        req_id: &Value,
        is_init: bool,
        deliver: bool,
    ) -> Result<bool, McpError> {
        let mut total = 0usize;
        let mut buf: Vec<u8> = Vec::new();
        // `buf[..scan]` ne contient aucune fin de ligne pas encore traitée.
        let mut scan = 0usize;
        let mut sse = SseEvent::default();
        while let Some(chunk) = self.next_chunk(&mut resp).await? {
            total += chunk.len();
            if total > MCP_HTTP_MAX_BODY {
                return Err(McpError::TooLarge);
            }
            buf.extend_from_slice(&chunk);
            let mut start = 0usize;
            loop {
                let Some(off) = buf[scan..].iter().position(|&b| b == b'\n' || b == b'\r') else {
                    scan = buf.len();
                    break;
                };
                let pos = scan + off;
                let term = if buf[pos] == b'\r' {
                    match buf.get(pos + 1) {
                        // `\r` en fin de morceau : un `\n` peut suivre, attendre.
                        None => {
                            scan = pos;
                            break;
                        }
                        Some(b'\n') => 2,
                        Some(_) => 1,
                    }
                } else {
                    1
                };
                let line = &buf[start..pos];
                start = pos + term;
                scan = start;
                if let Some(data) = sse.line(line)? {
                    let m = parse_message(&data)?;
                    if self.incoming(m, req_id, is_init, deliver).await? {
                        return Ok(true);
                    }
                }
            }
            buf.drain(..start);
            scan -= start;
        }
        // Fin du flux juste après un `\r` : c'était une fin de ligne.
        if buf.get(scan) == Some(&b'\r') {
            if let Some(data) = sse.line(&buf[..scan])? {
                let m = parse_message(&data)?;
                return self.incoming(m, req_id, is_init, deliver).await;
            }
        }
        Ok(false)
    }

    /// Un message reçu : note la version négociée (réponse à `initialize`), le livre à
    /// `recv` si demandé ; vrai si c'est la réponse attendue.
    async fn incoming(
        &self,
        m: Value,
        req_id: &Value,
        is_init: bool,
        deliver: bool,
    ) -> Result<bool, McpError> {
        let is_resp = m.get("method").is_none() && m.get("id") == Some(req_id);
        if is_resp && is_init {
            let v = m
                .get("result")
                .and_then(|r| r.get("protocolVersion"))
                .and_then(Value::as_str)
                .filter(|v| v.len() <= 64)
                .and_then(|v| HeaderValue::from_str(v).ok());
            self.session.lock().unwrap().version = v;
        }
        if deliver {
            tokio::select! {
                r = self.tx.send(m) => r.map_err(|_| McpError::Closed)?,
                _ = self.closed.cancelled() => return Err(McpError::Closed),
            }
        }
        Ok(is_resp)
    }
}

/// L'événement SSE en cours de lecture.
struct SseEvent {
    data: Vec<u8>,
    has_data: bool,
    is_message: bool,
}

impl Default for SseEvent {
    fn default() -> Self {
        SseEvent {
            data: Vec::new(),
            has_data: false,
            is_message: true,
        }
    }
}

impl SseEvent {
    /// Une ligne (sans sa fin). Rend les données d'un événement `message` (type par
    /// défaut) terminé par une ligne vide ; les autres événements sont ignorés.
    fn line(&mut self, line: &[u8]) -> Result<Option<Vec<u8>>, McpError> {
        if line.is_empty() {
            let done = std::mem::take(self);
            return Ok((done.has_data && done.is_message).then_some(done.data));
        }
        if line[0] == b':' {
            return Ok(None);
        }
        let (field, value) = match line.iter().position(|&b| b == b':') {
            Some(i) => {
                let v = &line[i + 1..];
                (&line[..i], v.strip_prefix(b" ").unwrap_or(v))
            }
            None => (line, &b""[..]),
        };
        match field {
            b"data" => {
                if self.has_data {
                    self.data.push(b'\n');
                }
                if self.data.len() + value.len() > MCP_MAX_MESSAGE_BYTES {
                    return Err(McpError::TooLarge);
                }
                self.data.extend_from_slice(value);
                self.has_data = true;
            }
            b"event" => self.is_message = value == b"message",
            _ => {}
        }
        Ok(None)
    }
}

fn net_error(e: reqwest::Error) -> McpError {
    // Jamais `e` lui-même : son affichage porte l'URL.
    if e.is_timeout() {
        McpError::Timeout("HTTP request")
    } else if e.is_connect() {
        McpError::Unavailable("cannot connect to the MCP server".into())
    } else {
        McpError::Unavailable("HTTP request failed".into())
    }
}

#[async_trait]
impl McpTransport for HttpTransport {
    async fn send(&self, msg: Value) -> Result<(), McpError> {
        if self.closed.is_cancelled() {
            return Err(McpError::Closed);
        }
        let is_init = msg.get("method").and_then(Value::as_str) == Some("initialize");
        if is_init {
            let mut s = self.session.lock().unwrap();
            *s = Session {
                init: Some(msg.clone()),
                ..Session::default()
            };
        }
        // Seule une requête (hors `initialize`) ré-initialise : une réponse ou une
        // notification perdue n'en vaut pas une.
        let is_request = msg.get("method").is_some() && msg.get("id").is_some_and(|i| !i.is_null());
        match self.post(&msg, true).await? {
            Outcome::Done => Ok(()),
            Outcome::Expired(_) if is_init || !is_request => {
                Err(McpError::Protocol(EXPIRED.into()))
            }
            Outcome::Expired(sid) => {
                self.reinit(&sid).await?;
                match self.post(&msg, true).await? {
                    Outcome::Done => Ok(()),
                    Outcome::Expired(_) => Err(McpError::Protocol(EXPIRED.into())),
                }
            }
        }
    }

    async fn recv(&self) -> Result<Value, McpError> {
        let mut rx = self.rx.lock().await;
        tokio::select! {
            m = rx.recv() => m.ok_or(McpError::Closed),
            _ = self.closed.cancelled() => Err(McpError::Closed),
        }
    }

    async fn close(&self) {
        if self.closed.is_cancelled() {
            return;
        }
        self.closed.cancel();
        let (sid, version) = {
            let mut s = self.session.lock().unwrap();
            (s.id.take(), s.version.clone())
        };
        if let Some(sid) = sid {
            let mut req = self
                .client
                .delete(self.url.clone())
                .headers(self.headers.clone())
                .header(SESSION_HEADER, sid);
            if let Some(v) = version {
                req = req.header(VERSION_HEADER, v);
            }
            let req = req.send();
            let _ = tokio::time::timeout(DELETE_TIMEOUT, req).await;
        }
    }
}
