//! Banc des tests MCP du serveur : vrai démon MCP (`serve_mcp`, sans cgroup) sur une socket
//! temporaire, `scripts/contract/fake_mcp.py --stdio` comme serveur, démon d'outils factice
//! (pour les enfants), faux LLM, `config.yaml` écrit sur disque (relu par `reload.mcp`) et
//! `.env` qui porte les secrets.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::log::Logger;
use neo_server::{router, serve, AppState};
use neo_store::config::{Config, McpServerEntry};
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::daemon::mcp::{serve_mcp, Confinement, McpDaemon, McpOptions};
use neo_tools::mcp_client::{McpClientCaps, McpDaemonClient};
use serde_json::Value;
use tokio::net::UnixListener;
use tower::ServiceExt;

use crate::support::{Daemon, LOGIN};

/// Valeurs résolues des secrets (`.env`) : ne doivent apparaître dans aucun octet sorti.
pub const GH_TOKEN: &str = "ghp_SecretTokenValue_0123456789abcdef";
pub const API_KEY: &str = "sk-live-ApiKeyValue-9876543210zyxw";

pub fn python() -> String {
    neo_tools::daemon::code::find_python()
        .expect("python3 is required by these tests")
        .to_string_lossy()
        .into_owned()
}

pub fn fake_mcp() -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/contract/fake_mcp.py");
    std::fs::canonicalize(p)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

/// Un serveur stdio `fake_mcp.py` dont l'`env` porte `${API_KEY}`.
pub fn stdio() -> McpServerEntry {
    McpServerEntry {
        command: Some(python()),
        args: vec![fake_mcp(), "--stdio".into()],
        env: BTreeMap::from([("API_KEY".to_string(), "${API_KEY}".to_string())]),
        ..McpServerEntry::default()
    }
}

/// Un port local fermé.
pub fn closed_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

/// Un serveur HTTP injoignable dont l'en-tête porte `${GH_TOKEN}`.
pub fn dead_http() -> McpServerEntry {
    McpServerEntry {
        url: Some(format!(
            "https://user:pw@127.0.0.1:{}/mcp?x=1#frag",
            closed_port()
        )),
        headers: BTreeMap::from([(
            "Authorization".to_string(),
            "Bearer ${GH_TOKEN}".to_string(),
        )]),
        ..McpServerEntry::default()
    }
}

pub fn broken() -> McpServerEntry {
    McpServerEntry {
        command: Some("/nonexistent/mcp-server".into()),
        ..McpServerEntry::default()
    }
}

/// `fake` (stdio), `gh` (HTTP injoignable), `broken` (commande absente).
pub fn default_servers(cfg: &mut Config) {
    cfg.mcp_servers.insert("fake".into(), stdio());
    cfg.mcp_servers.insert("gh".into(), dead_http());
    cfg.mcp_servers.insert("broken".into(), broken());
}

pub struct McpSrv {
    pub addr: SocketAddr,
    pub state: AppState,
    pub fake: FakeLlm,
    pub tools: Daemon,
    pub mcp: Arc<McpDaemon>,
    pub token: String,
    pub logs: Arc<Mutex<Vec<String>>>,
    pub config_bytes: Vec<u8>,
    pub dir: tempfile::TempDir,
}

pub async fn start(routes: Vec<(&str, Vec<Scripted>)>, tune: impl FnOnce(&mut Config)) -> McpSrv {
    let dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
    let home = dir.path().to_path_buf();
    std::fs::write(
        home.join(".env"),
        format!("GH_TOKEN={GH_TOKEN}\nAPI_KEY={API_KEY}\n"),
    )
    .unwrap();

    // Démon MCP réel, sans cgroup ; sa limite propre est au-dessus de celle du pool : c'est
    // le pool qui doit tenir `max_live`.
    let sock = home.join("m.sock");
    let mut opts = McpOptions::new(home.join("mcp-state"));
    opts.max_live = 3;
    opts.stop_grace = Duration::from_secs(1);
    let mcp = Arc::new(McpDaemon::new(opts, Confinement::UnconfinedForTests).unwrap());
    let listener = UnixListener::bind(&sock).unwrap();
    tokio::spawn(serve_mcp(listener, mcp.clone()));
    let mcp_client = Arc::new(McpDaemonClient::connect_with(
        &sock,
        McpClientCaps {
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(100),
            ..McpClientCaps::default()
        },
    ));
    assert!(mcp_client.wait_ready(Duration::from_secs(5)).await);

    let fake = FakeLlm::start_routed(routes);
    let tools = Daemon::start();
    let mut cfg = Config::default_for(&home);
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    cfg.mcp.enabled = true;
    cfg.mcp.socket = sock.clone();
    default_servers(&mut cfg);
    tune(&mut cfg);
    cfg.save_atomic(&home).unwrap();
    let config_bytes = std::fs::read(home.join("config.yaml")).unwrap();
    let cfg = Config::load(&home).unwrap();

    let client = Arc::new(ToolClient::connect(
        &tools.path,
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

    let store = Store::open(&home.join("neo.db")).unwrap();
    let state =
        AppState::build_with_mcp(store, Arc::new(cfg), &home, Some(client), Some(mcp_client)).await;
    let logs = Arc::new(Mutex::new(Vec::new()));
    let sink = logs.clone();
    let log = Logger::with_sink(move |l| sink.lock().unwrap().push(l.to_owned()));
    state.mcp_service().expect("mcp service").set_logger(log);
    let token = state
        .auth
        .tokens
        .issue(LOGIN, crate::support::now())
        .await
        .unwrap()
        .access;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(state.cron.clone().run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    McpSrv {
        addr,
        state,
        fake,
        tools,
        mcp,
        token,
        logs,
        config_bytes,
        dir,
    }
}

/// Un second serveur sur la même base et le même `config.yaml` (un redémarrage), sans démon MCP
/// (un lancement échouerait en « daemon is not configured », jamais en « disabled »).
pub struct Restarted {
    pub addr: SocketAddr,
    pub state: AppState,
}

impl McpSrv {
    pub async fn restarted(&self) -> Restarted {
        let home = self.home();
        let cfg = Config::load(&home).unwrap();
        let store = Store::open(&home.join("neo.db")).unwrap();
        let state = AppState::build_with_mcp(store, Arc::new(cfg), &home, None, None).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router(state.clone());
        tokio::spawn(state.take_supervisor_loop().expect("loop").run());
        tokio::spawn(async move {
            let _ = serve(listener, app).await;
        });
        Restarted { addr, state }
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// Le corps brut d'une requête REST (jeton du test, ou `token`).
    pub async fn bytes(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        token: Option<&str>,
    ) -> (StatusCode, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        let body = match body {
            Some(b) => {
                req = req.header(header::CONTENT_TYPE, "application/json");
                Body::from(b.to_string())
            }
            None => Body::empty(),
        };
        let resp = router(self.state.clone())
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (status, bytes.to_vec())
    }

    pub async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (s, b) = self.bytes(method, uri, body, Some(&self.token)).await;
        (
            s,
            serde_json::from_slice(&b)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&b).into_owned())),
        )
    }

    pub fn logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().clone()
    }

    /// `config.yaml` n'a pas changé depuis le démarrage.
    pub fn assert_config_unchanged(&self) {
        let now = std::fs::read(self.home().join("config.yaml")).unwrap();
        assert_eq!(now, self.config_bytes, "config.yaml was rewritten");
    }
}

/// Aucun secret résolu dans ces octets.
pub fn assert_no_secret(what: &str, bytes: &[u8]) {
    let text = String::from_utf8_lossy(bytes);
    for s in [GH_TOKEN, API_KEY] {
        assert!(!text.contains(s), "{what} leaks a secret: {text}");
    }
}

/// Attend (10 s au plus) que `pred` soit vrai.
pub async fn eventually(what: &str, mut pred: impl FnMut() -> bool) {
    let ok = tokio::time::timeout(Duration::from_secs(10), async {
        while !pred() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(ok.is_ok(), "timed out waiting for: {what}");
}

/// Une connexion WebSocket authentifiée, capacités annoncées.
pub async fn ws(srv: &McpSrv) -> crate::support::Client {
    ws_to(&srv.state, srv.addr).await
}

pub async fn ws_to(state: &AppState, addr: SocketAddr) -> crate::support::Client {
    let srv = (state, addr);
    let id = neo_server::auth::Identity {
        login: LOGIN.into(),
    };
    let ticket = srv
        .0
        .auth
        .tokens
        .mint_ticket(&id, crate::support::now())
        .unwrap()
        .as_str()
        .to_owned();
    let url = format!("ws://{}/api/ws?ticket={}", srv.1, ticket);
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    let ready = crate::support::next_json(&mut c).await;
    assert_eq!(ready["params"]["type"], "gateway.ready");
    crate::support::call(
        &mut c,
        9000,
        "client.capabilities",
        serde_json::json!({"server_requests": true}),
    )
    .await;
    c
}
