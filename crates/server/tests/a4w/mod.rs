//! Aides des tests (web_extract, vision_analyze, image_generate) : un démon factice qui
//! sait servir des pages, des fichiers d'octets (par tranches, comme le vrai) et recevoir des
//! écritures, et un serveur d'images HTTP local. Aucun accès réseau réel.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use neo_server::{router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::server::{serve as serve_daemon, CallCtx, ExecCall, ServerCaps, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixListener};

use crate::support::{Daemon, Srv, LOGIN};

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Un démon factice : pages par URL, fichiers par `(session, chemin)`, écritures gardées.
#[derive(Default)]
pub struct MediaRunner {
    /// `(session, outil, arguments)` de chaque appel.
    pub execs: Mutex<Vec<(String, String, Value)>>,
    /// URL -> `(ok, contenu, tronqué)` de `web_fetch` ; une URL inconnue donne une page par défaut.
    pub pages: Mutex<HashMap<String, (bool, String, bool)>>,
    /// `(session, chemin)` -> octets, lus par `read_bytes`.
    pub files: Mutex<HashMap<(String, String), Vec<u8>>>,
    /// Envois en cours de `write_bytes`.
    uploads: Mutex<HashMap<String, Vec<u8>>>,
    /// Chemins refusés par `read_bytes` / `write_bytes`, avec le message du démon.
    pub refuse: Mutex<HashMap<String, String>>,
}

impl MediaRunner {
    pub fn calls(&self, tool: &str) -> Vec<(String, Value)> {
        self.execs
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, t, _)| t == tool)
            .map(|(s, _, a)| (s.clone(), a.clone()))
            .collect()
    }

    pub fn put(&self, session: &str, path: &str, bytes: &[u8]) {
        self.files
            .lock()
            .unwrap()
            .insert((session.to_owned(), path.to_owned()), bytes.to_vec());
    }

    /// A file whatever the session (the tests do not need to know the stored id).
    pub fn put_any(&self, path: &str, bytes: &[u8]) {
        self.put("*", path, bytes);
    }

    /// The file written under `path` by any session.
    pub fn written(&self, path: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .iter()
            .find(|((_, p), _)| p == path)
            .map(|(_, v)| v.clone())
    }

    pub fn file(&self, session: &str, path: &str) -> Option<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(&(session.to_owned(), path.to_owned()))
            .cloned()
    }
}

fn out(ok: bool, content: impl Into<String>) -> Result<Output, String> {
    Ok(Output {
        ok,
        content: content.into(),
        truncated: false,
    })
}

#[async_trait]
impl ToolRunner for MediaRunner {
    async fn exec(&self, call: ExecCall, _ctx: CallCtx) -> Result<Output, String> {
        self.execs.lock().unwrap().push((
            call.session_id.clone(),
            call.tool.clone(),
            call.args.clone(),
        ));
        let path = call.args["path"].as_str().unwrap_or("").to_owned();
        if matches!(call.tool.as_str(), "read_bytes" | "write_bytes") {
            if let Some(m) = self.refuse.lock().unwrap().get(&path) {
                return out(false, m.clone());
            }
        }
        match call.tool.as_str() {
            "web_fetch" => {
                let url = call.args["url"].as_str().unwrap_or("").to_owned();
                match self.pages.lock().unwrap().get(&url).cloned() {
                    Some((ok, content, truncated)) => Ok(Output {
                        ok,
                        content,
                        truncated,
                    }),
                    None => out(true, format!("default page of {url}")),
                }
            }
            "read_bytes" => {
                let key = (call.session_id.clone(), path.clone());
                let any = ("*".to_owned(), path.clone());
                let found = {
                    let f = self.files.lock().unwrap();
                    f.get(&key).or_else(|| f.get(&any)).cloned()
                };
                let Some(bytes) = found else {
                    return out(false, "no such file or directory");
                };
                if bytes.len() as u64 > neo_tools::daemon::bytes::READ_MAX_BYTES {
                    return out(
                        false,
                        "invalid arguments: file too large (20971520 bytes at most)",
                    );
                }
                let offset = call.args["offset"].as_u64().unwrap_or(0) as usize;
                let len = (call.args["len"].as_u64().unwrap_or(262_144) as usize).min(262_144);
                let end = bytes.len().min(offset.saturating_add(len));
                let slice = if offset >= bytes.len() {
                    &[][..]
                } else {
                    &bytes[offset..end]
                };
                out(
                    true,
                    json!({"size": bytes.len(), "offset": offset, "eof": end >= bytes.len(),
                           "data": B64.encode(slice)})
                    .to_string(),
                )
            }
            "write_bytes" => {
                let data = B64
                    .decode(call.args["data"].as_str().unwrap_or("").as_bytes())
                    .map_err(|_| "bad base64".to_owned())?;
                let total = call.args["total"].as_u64().unwrap_or(0) as usize;
                let offset = call.args["offset"].as_u64().unwrap_or(0) as usize;
                let key = match call.args["upload"].as_str() {
                    Some(id) => format!("{}/{id}", call.session_id),
                    None => String::new(),
                };
                let mut done: Option<Vec<u8>> = None;
                if key.is_empty() {
                    done = Some(data);
                } else {
                    let mut up = self.uploads.lock().unwrap();
                    let buf = up.entry(key.clone()).or_default();
                    if buf.len() != offset {
                        return out(false, "invalid arguments: chunks out of order");
                    }
                    buf.extend_from_slice(&data);
                    if buf.len() >= total {
                        done = up.remove(&key);
                    }
                }
                match done {
                    Some(bytes) => {
                        self.files
                            .lock()
                            .unwrap()
                            .insert((call.session_id.clone(), path), bytes);
                        out(true, json!({"done": true}).to_string())
                    }
                    None => out(true, json!({"done": false}).to_string()),
                }
            }
            _ => Err("unknown_tool".into()),
        }
    }

    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Un serveur complet dont le démon est `runner`.
pub async fn start_with_runner(
    routes: Vec<(&str, Vec<Scripted>)>,
    tune: impl FnOnce(&mut Config),
    runner: Arc<dyn ToolRunner>,
) -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let sock_dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
    let sock = sock_dir.path().join("t.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(serve_daemon(listener, runner, ServerCaps::default()));
    // The `Srv` keeps its socket directory alive through the fake daemon's.
    let mut daemon = Daemon::start();
    daemon._dir = sock_dir;
    let fake = FakeLlm::start_routed(routes);
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    // No search key from the process environment.
    cfg.web.search.api_key_env = "NEO_TEST_A4W_NO_SEARCH_KEY".into();
    cfg.web.x_search.api_key_env = "NEO_TEST_A4W_NO_XAI_KEY".into();
    tune(&mut cfg);
    cfg.tools.socket = sock.clone();
    let client = Arc::new(ToolClient::connect(
        &sock,
        ClientCaps {
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(100),
            cancel_wait: Duration::from_secs(2),
            ..ClientCaps::default()
        },
    ));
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
    Srv {
        addr,
        state,
        daemon,
        fake,
        _dir: dir,
    }
}

// ------------------------------------------------------------------ serveur d'images HTTP

#[derive(Debug, Clone, Default)]
pub struct Captured {
    pub head: String,
    pub body: String,
}

impl Captured {
    pub fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case(name).then(|| v.trim().to_string())
        })
    }
    pub fn request_line(&self) -> &str {
        self.head.lines().next().unwrap_or("")
    }
}

pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub headers: String,
    pub body: Vec<u8>,
    pub delay_ms: u64,
}

impl Reply {
    pub fn json(v: Value) -> Reply {
        Reply {
            status: 200,
            content_type: "application/json".into(),
            headers: String::new(),
            body: v.to_string().into_bytes(),
            delay_ms: 0,
        }
    }
    pub fn bytes(ct: &str, body: Vec<u8>) -> Reply {
        Reply {
            status: 200,
            content_type: ct.into(),
            headers: String::new(),
            body,
            delay_ms: 0,
        }
    }
    pub fn status(code: u16, body: &str) -> Reply {
        Reply {
            status: code,
            content_type: "application/json".into(),
            headers: String::new(),
            body: body.as_bytes().to_vec(),
            delay_ms: 0,
        }
    }
}

pub struct Http {
    pub base: String,
    pub port: u16,
    pub seen: Arc<Mutex<Vec<Captured>>>,
}

impl Http {
    pub fn requests(&self) -> Vec<Captured> {
        self.seen.lock().unwrap().clone()
    }
}

/// Répond à chaque requête par `handler(requête)` ; garde les requêtes.
pub async fn http(handler: impl Fn(&Captured) -> Reply + Send + Sync + 'static) -> Http {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (seen2, handler) = (seen.clone(), Arc::new(handler));
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                return;
            };
            let (seen, handler) = (seen2.clone(), handler.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
                let (head, mut rest) = loop {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break (
                            String::from_utf8_lossy(&buf[..i]).to_string(),
                            buf[i + 4..].to_vec(),
                        );
                    }
                };
                let len = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while rest.len() < len {
                    let n = sock.read(&mut tmp).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    rest.extend_from_slice(&tmp[..n]);
                }
                let cap = Captured {
                    head,
                    body: String::from_utf8_lossy(&rest).to_string(),
                };
                let r = handler(&cap);
                seen.lock().unwrap().push(cap);
                tokio::time::sleep(Duration::from_millis(r.delay_ms)).await;
                let head = format!(
                    "HTTP/1.1 {} X\r\ncontent-type: {}\r\n{}content-length: {}\r\nconnection: close\r\n\r\n",
                    r.status,
                    r.content_type,
                    r.headers,
                    r.body.len()
                );
                let _ = sock.write_all(head.as_bytes()).await;
                let _ = sock.write_all(&r.body).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Http {
        base: format!("http://127.0.0.1:{port}"),
        port,
        seen,
    }
}

/// La ligne du registre du jour du modèle `alias` : `(entrée, sortie, nano-dollars)`.
#[allow(dead_code)]
pub async fn ledger_of(srv: &crate::support::Srv, alias: &str) -> Option<(u64, u64, u64)> {
    srv.state
        .store
        .ledger_today(None)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.0 == alias)
        .map(|r| (r.1.input, r.1.output, r.1.cost_nusd))
}
