//! Faux monde MCP pour les tests du pool : un lanceur qui compte les processus
//! « vivants », des transports en mémoire, un cache et une activation en mémoire.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_extensions::mcp::{
    config_hash, McpEnablement, McpError, McpLauncher, McpPool, McpServerDef, McpToolCache,
    McpToolInfo, McpTransport, McpTransportKind, PoolSettings,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;

#[derive(Default)]
pub struct World {
    /// Ouvertures par serveur.
    pub opens: Mutex<HashMap<String, usize>>,
    /// Processus stdio vivants, et leur maximum observé.
    pub live: AtomicUsize,
    pub max_live: AtomicUsize,
    conns: Mutex<HashMap<String, Vec<Arc<Conn>>>>,
    /// Ouverture refusée avec ce message.
    pub fail_open: Mutex<HashMap<String, String>>,
    /// Délai d'ouverture (lancement lent).
    pub open_delay: Mutex<Duration>,
    /// Délai de fermeture (arrêt lent : SIGTERM puis attente).
    pub close_delay: Mutex<Duration>,
    /// Outils annoncés par serveur (`tools/list`).
    pub tools: Mutex<HashMap<String, Vec<Value>>>,
    /// Serveurs qui meurent pendant `initialize`.
    pub die_on_init: Mutex<HashSet<String>>,
    /// Appels `tools/call` reçus.
    pub calls: AtomicUsize,
    /// Serveurs qui ne répondent plus aux `ping` (ni à rien d'autre que `tools/call`).
    pub silent_ping: Mutex<HashSet<String>>,
    /// `ping` reçus.
    pub pings: AtomicUsize,
    /// Instants (tokio) des ouvertures, par serveur.
    pub open_times: Mutex<HashMap<String, Vec<tokio::time::Instant>>>,
}

impl World {
    pub fn opens(&self, server: &str) -> usize {
        self.opens.lock().unwrap().get(server).copied().unwrap_or(0)
    }
    pub fn live(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }
    pub fn max_live(&self) -> usize {
        self.max_live.load(Ordering::SeqCst)
    }
    /// Tue le dernier processus du serveur (fin de flux : le client le voit mort).
    pub fn kill(&self, server: &str) {
        let conns = self.conns.lock().unwrap();
        if let Some(c) = conns.get(server).and_then(|v| v.last()) {
            c.tx.lock().unwrap().take();
            c.gone();
        }
    }
}

pub struct Conn {
    server: String,
    stdio: bool,
    world: Arc<World>,
    tx: Mutex<Option<mpsc::UnboundedSender<Value>>>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    dead: AtomicBool,
}

impl Conn {
    fn gone(&self) {
        if !self.dead.swap(true, Ordering::SeqCst) && self.stdio {
            self.world.live.fetch_sub(1, Ordering::SeqCst);
        }
    }
    fn push(&self, v: Value) {
        if let Some(tx) = self.tx.lock().unwrap().as_ref() {
            let _ = tx.send(v);
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.gone();
    }
}

struct FakeTransport(Arc<Conn>);

// Pas de `Drop` qui tue : un transport lâché sans `close()` laisse son processus vivre
// (comme le démon MCP tant qu'aucun `McpStop` n'arrive).

fn text(id: &Value, t: &str, is_error: bool) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":t}],"isError":is_error}})
}

#[async_trait]
impl McpTransport for FakeTransport {
    async fn send(&self, msg: Value) -> Result<(), McpError> {
        let c = &self.0;
        if c.dead.load(Ordering::SeqCst) {
            return Err(McpError::Closed);
        }
        let Some(id) = msg.get("id").cloned() else {
            return Ok(());
        };
        match msg["method"].as_str().unwrap_or("") {
            "initialize" if c.world.die_on_init.lock().unwrap().contains(&c.server) => {
                c.tx.lock().unwrap().take();
                c.gone();
            }
            "initialize" => c.push(json!({"jsonrpc":"2.0","id":id,
                "result":{"protocolVersion":"2025-06-18","capabilities":{}}})),
            "tools/list" => {
                let tools = c
                    .world
                    .tools
                    .lock()
                    .unwrap()
                    .get(&c.server)
                    .cloned()
                    .unwrap_or_default();
                c.push(json!({"jsonrpc":"2.0","id":id,"result":{"tools":tools}}));
            }
            "ping" => {
                c.world.pings.fetch_add(1, Ordering::SeqCst);
                if !c.world.silent_ping.lock().unwrap().contains(&c.server) {
                    c.push(json!({"jsonrpc":"2.0","id":id,"result":{}}));
                }
            }
            "tools/call" => {
                c.world.calls.fetch_add(1, Ordering::SeqCst);
                let name = msg["params"]["name"].as_str().unwrap_or("").to_string();
                let args = msg["params"]["arguments"].clone();
                match name.as_str() {
                    "sleep" => {
                        let secs = args["secs"].as_u64().unwrap_or(0);
                        let conn = c.clone();
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(secs)).await;
                            conn.push(text(&id, "slept", false));
                        });
                    }
                    "fail" => c.push(text(&id, args["text"].as_str().unwrap_or(""), true)),
                    "remote" => c.push(json!({"jsonrpc":"2.0","id":id,
                        "error":{"code":-32000,"message":args["text"]}})),
                    "unauthorized" => c.push(json!({"jsonrpc":"2.0","id":id,
                        "error":{"code":401,"message":"unauthorized"}})),
                    "raw" => c.push(json!({"jsonrpc":"2.0","id":id,"result":args["result"]})),
                    "die" => {
                        c.tx.lock().unwrap().take();
                        c.gone();
                    }
                    _ => c.push(text(&id, args["text"].as_str().unwrap_or("ok"), false)),
                }
            }
            _ => c.push(json!({"jsonrpc":"2.0","id":id,"result":{}})),
        }
        Ok(())
    }
    async fn recv(&self) -> Result<Value, McpError> {
        self.0.rx.lock().await.recv().await.ok_or(McpError::Closed)
    }
    async fn close(&self) {
        let delay = *self.0.world.close_delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        self.0.tx.lock().unwrap().take();
        self.0.gone();
    }
    fn is_stdio(&self) -> bool {
        self.0.stdio
    }
}

pub struct Launcher(pub Arc<World>);

#[async_trait]
impl McpLauncher for Launcher {
    async fn open(&self, def: &McpServerDef) -> Result<Box<dyn McpTransport>, McpError> {
        let w = &self.0;
        *w.opens.lock().unwrap().entry(def.name.clone()).or_default() += 1;
        w.open_times
            .lock()
            .unwrap()
            .entry(def.name.clone())
            .or_default()
            .push(tokio::time::Instant::now());
        let delay = *w.open_delay.lock().unwrap();
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        if let Some(msg) = w.fail_open.lock().unwrap().get(&def.name) {
            return Err(McpError::Unavailable(msg.clone()));
        }
        let stdio = matches!(def.transport, McpTransportKind::Stdio { .. });
        if stdio {
            let n = w.live.fetch_add(1, Ordering::SeqCst) + 1;
            w.max_live.fetch_max(n, Ordering::SeqCst);
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let conn = Arc::new(Conn {
            server: def.name.clone(),
            stdio,
            world: w.clone(),
            tx: Mutex::new(Some(tx)),
            rx: tokio::sync::Mutex::new(rx),
            dead: AtomicBool::new(false),
        });
        w.conns
            .lock()
            .unwrap()
            .entry(def.name.clone())
            .or_default()
            .push(conn.clone());
        Ok(Box::new(FakeTransport(conn)))
    }
}

#[derive(Default)]
pub struct Cache(
    pub Mutex<HashMap<String, (String, Vec<McpToolInfo>)>>,
    pub Mutex<HashMap<String, neo_extensions::mcp::ToolPins>>,
);

#[async_trait]
impl McpToolCache for Cache {
    async fn get(&self, server: &str) -> Option<(String, Vec<McpToolInfo>)> {
        self.0.lock().unwrap().get(server).cloned()
    }
    async fn put(&self, server: &str, hash: &str, tools: &[McpToolInfo]) {
        self.0
            .lock()
            .unwrap()
            .insert(server.to_string(), (hash.to_string(), tools.to_vec()));
    }
    async fn get_pins(&self, server: &str) -> Option<neo_extensions::mcp::ToolPins> {
        self.1.lock().unwrap().get(server).cloned()
    }
    async fn put_pins(&self, server: &str, pins: &neo_extensions::mcp::ToolPins) {
        self.1
            .lock()
            .unwrap()
            .insert(server.to_string(), pins.clone());
    }
}

#[derive(Default)]
pub struct Enabled(pub Mutex<HashSet<String>>);

impl Enabled {
    pub fn disable(&self, s: &str) {
        self.0.lock().unwrap().insert(s.to_string());
    }
}

impl McpEnablement for Enabled {
    fn is_enabled(&self, server: &str) -> bool {
        !self.0.lock().unwrap().contains(server)
    }
}

pub fn stdio(name: &str) -> McpServerDef {
    def(
        name,
        McpTransportKind::Stdio {
            command: format!("/usr/local/bin/{name}"),
            args: vec![],
            env: BTreeMap::new(),
        },
    )
}

pub fn http(name: &str) -> McpServerDef {
    def(
        name,
        McpTransportKind::Http {
            url: format!("https://{name}.example/mcp"),
            headers: BTreeMap::new(),
        },
    )
}

fn def(name: &str, transport: McpTransportKind) -> McpServerDef {
    McpServerDef {
        name: name.to_string(),
        transport,
        enabled_default: true,
        require_approval: true,
        timeout: Duration::from_secs(600),
        include: vec![],
        exclude: vec![],
        ask: vec![],
        allow: vec![],
        network: true,
        files_read: None,
        files_write: Vec::new(),
        config_hash: config_hash(&json!({"name": name})),
        secrets: vec![],
        error: None,
        oauth: false,
        personal: false,
        elicitation: false,
        sampling: false,
    }
}

pub fn settings() -> PoolSettings {
    PoolSettings {
        max_live: 2,
        idle_timeout: Duration::from_secs(300),
        acquire_timeout: Duration::from_secs(30),
        init_timeout: Duration::from_secs(30),
        call_timeout: Duration::from_secs(120),
        max_schema_bytes_per_session: 24_576,
        ..PoolSettings::default()
    }
}

pub struct Fixture {
    pub pool: Arc<McpPool>,
    pub world: Arc<World>,
    pub cache: Arc<Cache>,
    pub enabled: Arc<Enabled>,
}

pub fn fixture(defs: Vec<McpServerDef>) -> Fixture {
    fixture_with(settings(), defs)
}

pub fn fixture_with(s: PoolSettings, defs: Vec<McpServerDef>) -> Fixture {
    let world = Arc::new(World::default());
    let cache = Arc::new(Cache::default());
    let enabled = Arc::new(Enabled::default());
    let pool = McpPool::new(
        s,
        defs,
        Arc::new(Launcher(world.clone())),
        cache.clone(),
        enabled.clone(),
    );
    Fixture {
        pool,
        world,
        cache,
        enabled,
    }
}

pub fn tool(name: &str, desc: &str, schema: Value) -> McpToolInfo {
    McpToolInfo {
        name: name.to_string(),
        description: desc.to_string(),
        input_schema: schema,
    }
}
