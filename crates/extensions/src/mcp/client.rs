//! Le client : une tâche lectrice répartit les réponses par id, répond `-32601` à toute
//! requête du serveur et note `notifications/tools/list_changed`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::sync::{oneshot, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::content::McpCallResult;
use super::transport::{serialized_len, McpTransport};
use super::{
    clip, McpError, MCP_MAX_MESSAGE_BYTES, MCP_MAX_SCHEMA_BYTES_PER_TOOL, MCP_MAX_TOOLS_PER_SERVER,
    MCP_MAX_TOOL_PAGES, MCP_PROTOCOL_VERSION,
};

/// Délai d'envoi d'un message accessoire (réponse `-32601`, `notifications/cancelled`).
const AUX_SEND_TIMEOUT: Duration = Duration::from_secs(5);
/// Message d'erreur du serveur gardé, au plus.
const REMOTE_MESSAGE_MAX: usize = 1024;
/// Description d'outil gardée, au plus.
const DESCRIPTION_MAX: usize = 2048;
/// Nom d'outil accepté, au plus (au-delà l'outil est écarté).
const TOOL_NAME_MAX: usize = 256;
/// Curseur de pagination accepté, au plus (au-delà la pagination s'arrête).
const CURSOR_MAX: usize = 4096;
/// Id d'une requête du serveur auquel on répond, au plus (sérialisé).
const SERVER_ID_MAX: usize = 256;
/// Réponses `-32601` en cours d'envoi, au plus ; au-delà, la requête du serveur est
/// laissée sans réponse (la lecture n'attend jamais un envoi).
const SERVER_REPLIES_IN_FLIGHT: usize = 4;

/// Un outil découvert ; forme de `mcp_tool_cache.tools_json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

impl McpToolInfo {
    /// Un élément de `tools/list` ; `None` s'il est inutilisable ou trop gros.
    fn from_wire(t: &Value) -> Option<Self> {
        let name = t.get("name")?.as_str()?;
        if name.is_empty() || name.len() > TOOL_NAME_MAX || name.chars().any(char::is_control) {
            return None;
        }
        let description = t
            .get("description")
            .and_then(Value::as_str)
            .map(|d| clip(d, DESCRIPTION_MAX))
            .unwrap_or_default();
        let input_schema = match t.get("inputSchema") {
            Some(s @ Value::Object(_)) => s.clone(),
            _ => json!({"type": "object", "properties": {}}),
        };
        if serialized_len(&input_schema) > MCP_MAX_SCHEMA_BYTES_PER_TOOL {
            return None;
        }
        Some(McpToolInfo {
            name: name.to_string(),
            description,
            input_schema,
        })
    }
}

type Reply = Result<Value, McpError>;

/// Ce que le client annonce à `initialize` (`capabilities`) : rien par défaut ; une capacité
/// n'est annoncée que si l'humain l'a déclarée pour ce serveur.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClientCaps {
    pub elicitation: bool,
    pub sampling: bool,
}

/// Répond aux requêtes qu'un serveur envoie PENDANT un appel d'outil (`elicitation/create`,
/// `sampling/createMessage`). Fournie par le serveur hôte, qui connaît la session.
#[async_trait]
pub trait ServerRequests: Send + Sync {
    /// Le `result` de `elicitation/create` (`{action: accept|decline|cancel, content?}`).
    /// `cancel` tombe quand l'appel d'outil finit ou est interrompu.
    async fn elicit(&self, params: Value, cancel: CancellationToken) -> Value;
    /// Le `result` de `sampling/createMessage`, ou `(code, message)` d'erreur JSON-RPC.
    async fn sample(
        &self,
        params: Value,
        cancel: CancellationToken,
    ) -> Result<Value, (i64, String)>;
}

/// L'appel d'outil en cours, côté serveur hôte : qui répond aux requêtes du serveur MCP.
#[derive(Clone)]
pub struct ServerCall {
    pub handler: Arc<dyn ServerRequests>,
}

struct Active {
    id: i64,
    handler: Arc<dyn ServerRequests>,
    cancel: CancellationToken,
}

/// Retire l'appel de la liste des appels actifs (et annule ce qui l'attendait) à sa chute.
struct ActiveGuard {
    inner: Arc<Inner>,
    id: i64,
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        let mut a = self.inner.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = a.iter().position(|x| x.id == self.id) {
            a.remove(i).cancel.cancel();
        }
    }
}

/// Décompte des requêtes serveur en cours de traitement (un appel attend l'humain : son délai
/// est suspendu).
struct Interactive(Arc<Inner>);

impl Interactive {
    fn enter(inner: &Arc<Inner>) -> Self {
        inner.interactive.fetch_add(1, Ordering::SeqCst);
        Interactive(inner.clone())
    }
}

impl Drop for Interactive {
    fn drop(&mut self) {
        self.0.interactive.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Inner {
    transport: Arc<dyn McpTransport>,
    /// `None` : la connexion est finie, toute requête échoue en `Closed`.
    pending: Mutex<Option<HashMap<i64, oneshot::Sender<Reply>>>>,
    next_id: AtomicI64,
    tools_changed: AtomicBool,
    replies: Arc<Semaphore>,
    caps: ClientCaps,
    /// Appels d'outil en cours (le traitement d'une requête du serveur exige qu'il n'y en
    /// ait qu'un : sinon on ne sait pas à quelle session elle appartient).
    active: Mutex<Vec<Active>>,
    next_active: AtomicI64,
    /// Une seule requête interactive à la fois.
    interactive_slot: Arc<Semaphore>,
    interactive: AtomicUsize,
}

impl Inner {
    fn take_pending(&self, id: i64) -> Option<oneshot::Sender<Reply>> {
        self.pending.lock().unwrap().as_mut()?.remove(&id)
    }

    /// Envoie un message accessoire dans une tâche détachée, bornée par
    /// `AUX_SEND_TIMEOUT` : ni la lecture ni l'appelant ne l'attendent.
    fn send_aux(&self, msg: Value, permit: Option<OwnedSemaphorePermit>) {
        let transport = self.transport.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(AUX_SEND_TIMEOUT, transport.send(msg)).await;
            drop(permit);
        });
    }

    fn dispatch(self: &Arc<Self>, v: Value) {
        let size = serialized_len(&v);
        let Value::Object(mut obj) = v else {
            return;
        };
        if let Some(method) = obj.get("method").and_then(Value::as_str) {
            match obj.get("id") {
                Some(id @ (Value::String(_) | Value::Number(_))) => {
                    if size <= MCP_MAX_MESSAGE_BYTES
                        && serialized_len(id) <= SERVER_ID_MAX
                        && self.try_server_request(method, id, obj.get("params"))
                    {
                        return;
                    }
                    let permit = self.replies.clone().try_acquire_owned().ok();
                    if size <= MCP_MAX_MESSAGE_BYTES
                        && serialized_len(id) <= SERVER_ID_MAX
                        && permit.is_some()
                    {
                        // aucune capacité cliente ; l'appel en cours continue.
                        let reply = json!({"jsonrpc": "2.0", "id": id, "error": {
                            "code": -32601, "message": "method not supported by this client"}});
                        self.send_aux(reply, permit);
                    }
                }
                _ => {
                    if method == "notifications/tools/list_changed" {
                        self.tools_changed.store(true, Ordering::SeqCst);
                    }
                }
            }
            return;
        }
        let Some(id) = obj.get("id").and_then(Value::as_i64) else {
            return;
        };
        let Some(tx) = self.take_pending(id) else {
            return;
        };
        let reply = if size > MCP_MAX_MESSAGE_BYTES {
            Err(McpError::TooLarge)
        } else if let Some(err) = obj.get("error") {
            Err(remote_error(err))
        } else if let Some(result) = obj.remove("result") {
            Ok(result)
        } else {
            Err(McpError::Protocol("response without result".into()))
        };
        let _ = tx.send(reply);
    }

    /// `elicitation/create` ou `sampling/createMessage` d'un serveur dont la capacité est
    /// déclarée : traité par le gestionnaire de l'appel en cours, dans une tâche détachée.
    /// Vrai s'il a pris la requête en charge (la réponse part de la tâche). Sans appel actif
    /// unique, sans gestionnaire ou avec une requête déjà en cours : refus propre (`decline`,
    /// ou l'erreur -1 pour le sampling), jamais une réponse automatique positive.
    fn try_server_request(
        self: &Arc<Self>,
        method: &str,
        id: &Value,
        params: Option<&Value>,
    ) -> bool {
        let elicit = match method {
            "elicitation/create" if self.caps.elicitation => true,
            "sampling/createMessage" if self.caps.sampling => false,
            _ => return false,
        };
        let params = params.cloned().unwrap_or(Value::Null);
        let id = id.clone();
        let refuse = |elicit: bool, id: &Value| {
            if elicit {
                json!({"jsonrpc": "2.0", "id": id, "result": {"action": "decline"}})
            } else {
                json!({"jsonrpc": "2.0", "id": id, "error": {
                    "code": -1, "message": "sampling request rejected"}})
            }
        };
        let chosen = {
            let a = self.active.lock().unwrap_or_else(|e| e.into_inner());
            (a.len() == 1).then(|| (a[0].handler.clone(), a[0].cancel.clone()))
        };
        let permit = self.interactive_slot.clone().try_acquire_owned().ok();
        let (Some((handler, cancel)), Some(permit)) = (chosen, permit) else {
            self.send_aux(refuse(elicit, &id), None);
            return true;
        };
        let inner = self.clone();
        let busy = Interactive::enter(self);
        tokio::spawn(async move {
            let reply = if elicit {
                let r = handler.elicit(params, cancel).await;
                json!({"jsonrpc": "2.0", "id": id, "result": r})
            } else {
                match handler.sample(params, cancel).await {
                    Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
                    Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {
                        "code": code, "message": clip(&message, REMOTE_MESSAGE_MAX)}}),
                }
            };
            drop(permit);
            drop(busy);
            if serialized_len(&reply) <= MCP_MAX_MESSAGE_BYTES {
                inner.send_aux(reply, None);
            }
        });
        true
    }

    fn close_pending(&self) {
        if let Some(map) = self.pending.lock().unwrap().take() {
            for (_, tx) in map {
                let _ = tx.send(Err(McpError::Closed));
            }
        }
    }
}

fn remote_error(err: &Value) -> McpError {
    let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32603);
    let message = err
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    McpError::Remote {
        code,
        message: clip(&message, REMOTE_MESSAGE_MAX),
    }
}

async fn read_loop(inner: Arc<Inner>) {
    while let Ok(v) = inner.transport.recv().await {
        inner.dispatch(v);
    }
    inner.close_pending();
}

/// Un client MCP connecté (initialisé).
pub struct McpClient {
    inner: Arc<Inner>,
    reader: JoinHandle<()>,
    protocol_version: String,
}

impl Drop for McpClient {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl McpClient {
    /// `initialize` puis `notifications/initialized`, chaque étape dans `init_timeout`.
    /// En cas d'échec, le transport est fermé.
    pub async fn connect(
        transport: Box<dyn McpTransport>,
        init_timeout: Duration,
    ) -> Result<McpClient, McpError> {
        Self::connect_with(transport, init_timeout, ClientCaps::default()).await
    }

    /// [`McpClient::connect`] avec des capacités cliente annoncées (`caps`).
    pub async fn connect_with(
        transport: Box<dyn McpTransport>,
        init_timeout: Duration,
        caps: ClientCaps,
    ) -> Result<McpClient, McpError> {
        let transport: Arc<dyn McpTransport> = Arc::from(transport);
        let inner = Arc::new(Inner {
            transport: transport.clone(),
            pending: Mutex::new(Some(HashMap::new())),
            next_id: AtomicI64::new(1),
            tools_changed: AtomicBool::new(false),
            replies: Arc::new(Semaphore::new(SERVER_REPLIES_IN_FLIGHT)),
            caps,
            active: Mutex::new(Vec::new()),
            next_active: AtomicI64::new(1),
            interactive_slot: Arc::new(Semaphore::new(1)),
            interactive: AtomicUsize::new(0),
        });
        let reader = tokio::spawn(read_loop(inner.clone()));
        let mut client = McpClient {
            inner,
            reader,
            protocol_version: String::new(),
        };
        match client.initialize(init_timeout).await {
            Ok(v) => {
                client.protocol_version = v;
                Ok(client)
            }
            Err(e) => {
                transport.close().await;
                Err(e)
            }
        }
    }

    async fn initialize(&self, init_timeout: Duration) -> Result<String, McpError> {
        let mut capabilities = Map::new();
        if self.inner.caps.elicitation {
            capabilities.insert("elicitation".into(), json!({}));
        }
        if self.inner.caps.sampling {
            capabilities.insert("sampling".into(), json!({}));
        }
        let params = json!({
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": capabilities,
            "clientInfo": {"name": "neo", "version": env!("CARGO_PKG_VERSION")},
        });
        let r = self
            .request("initialize", Some(params), init_timeout, "initialize", None)
            .await?;
        let v = r
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("");
        let ok = matches!(v, "2025-06-18" | "2025-03-26")
            || (v == "2024-11-05" && self.inner.transport.is_stdio());
        if !ok {
            let shown: String = v
                .chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect();
            return Err(McpError::Protocol(format!(
                "unsupported MCP protocol version {}",
                clip(&shown, 64)
            )));
        }
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        tokio::time::timeout(init_timeout, self.inner.transport.send(note))
            .await
            .map_err(|_| McpError::Timeout("initialize"))??;
        Ok(v.to_string())
    }

    /// Version négociée.
    pub fn protocol_version(&self) -> &str {
        &self.protocol_version
    }

    async fn request(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
        step: &'static str,
        cancel: Option<&CancellationToken>,
    ) -> Result<Value, McpError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::SeqCst);
        let rx = {
            let mut g = self.inner.pending.lock().unwrap();
            let map = g.as_mut().ok_or(McpError::Closed)?;
            let (tx, rx) = oneshot::channel();
            map.insert(id, tx);
            rx
        };
        let mut msg = Map::new();
        msg.insert("jsonrpc".into(), json!("2.0"));
        msg.insert("id".into(), json!(id));
        msg.insert("method".into(), json!(method));
        if let Some(p) = params {
            msg.insert("params".into(), p);
        }
        let transport = self.inner.transport.clone();
        let exchange = async move {
            transport.send(Value::Object(msg)).await?;
            rx.await.unwrap_or(Err(McpError::Closed))
        };
        let never = CancellationToken::new();
        let cancel = cancel.unwrap_or(&never);
        // Le délai est suspendu tant que le serveur attend une réponse humaine (carte
        // d'élicitation ou d'approbation) : ces attentes ont leur propre délai.
        let mut exchange = std::pin::pin!(exchange);
        let mut deadline = Instant::now() + timeout;
        let outcome = loop {
            tokio::select! {
                r = &mut exchange => break Ok(r),
                _ = tokio::time::sleep_until(deadline) => {
                    if self.inner.interactive.load(Ordering::SeqCst) > 0 {
                        deadline = Instant::now() + Duration::from_secs(1);
                    } else {
                        break Err("timeout");
                    }
                }
                _ = cancel.cancelled() => break Err("interrupted"),
            }
        };
        // Une réponse tardive ne trouve plus personne.
        self.inner.take_pending(id);
        match outcome {
            Ok(r) => r,
            Err(reason) => {
                if method == "tools/call" {
                    let note = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                                      "params": {"requestId": id, "reason": reason}});
                    self.inner.send_aux(note, None);
                }
                Err(if reason == "timeout" {
                    McpError::Timeout(step)
                } else {
                    McpError::Cancelled
                })
            }
        }
    }

    /// `tools/list` en suivant `nextCursor` ([`MCP_MAX_TOOL_PAGES`] pages au plus), dans
    /// `timeout` au total. Garde les [`MCP_MAX_TOOLS_PER_SERVER`] premiers outils valides ;
    /// écarte les doublons et les schémas trop gros. Remet `tools_changed` à faux.
    pub async fn list_tools(&self, timeout: Duration) -> Result<Vec<McpToolInfo>, McpError> {
        self.inner.tools_changed.store(false, Ordering::SeqCst);
        let deadline = Instant::now() + timeout;
        let mut out: Vec<McpToolInfo> = Vec::new();
        let mut names = HashSet::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MCP_MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(c) => json!({"cursor": c}),
                None => json!({}),
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(McpError::Timeout("tools/list"));
            }
            let r = self
                .request("tools/list", Some(params), left, "tools/list", None)
                .await?;
            let tools = r
                .get("tools")
                .and_then(Value::as_array)
                .ok_or_else(|| McpError::Protocol("invalid tools/list result".into()))?;
            for t in tools {
                if out.len() >= MCP_MAX_TOOLS_PER_SERVER {
                    break;
                }
                if let Some(info) = McpToolInfo::from_wire(t) {
                    if names.insert(info.name.clone()) {
                        out.push(info);
                    }
                }
            }
            if out.len() >= MCP_MAX_TOOLS_PER_SERVER {
                break;
            }
            match r.get("nextCursor").and_then(Value::as_str) {
                Some(c) if !c.is_empty() && c.len() <= CURSOR_MAX => cursor = Some(c.to_string()),
                _ => break,
            }
        }
        Ok(out)
    }

    /// `tools/call` ; sur annulation ou délai : `notifications/cancelled`.
    pub async fn call_tool(
        &self,
        name: &str,
        args: Value,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<McpCallResult, McpError> {
        self.call_tool_with(name, args, timeout, cancel, None).await
    }

    /// [`McpClient::call_tool`] avec le gestionnaire des requêtes que le serveur peut envoyer
    /// pendant l'appel (élicitation, sampling) ; sans lui, elles reçoivent un refus.
    pub async fn call_tool_with(
        &self,
        name: &str,
        args: Value,
        timeout: Duration,
        cancel: &CancellationToken,
        server: Option<ServerCall>,
    ) -> Result<McpCallResult, McpError> {
        let _active = server.map(|s| {
            let id = self.inner.next_active.fetch_add(1, Ordering::SeqCst);
            self.inner
                .active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Active {
                    id,
                    handler: s.handler,
                    cancel: cancel.child_token(),
                });
            ActiveGuard {
                inner: self.inner.clone(),
                id,
            }
        });
        let params = json!({"name": name, "arguments": args});
        let r = self
            .request(
                "tools/call",
                Some(params),
                timeout,
                "tools/call",
                Some(cancel),
            )
            .await?;
        McpCallResult::from_result(&r)
    }

    pub async fn ping(&self, timeout: Duration) -> Result<(), McpError> {
        self.request("ping", None, timeout, "ping", None)
            .await
            .map(|_| ())
    }

    /// Vrai si le serveur a signalé `notifications/tools/list_changed` depuis le dernier
    /// `list_tools`.
    pub fn tools_changed(&self) -> bool {
        self.inner.tools_changed.load(Ordering::SeqCst)
    }

    /// Vrai quand la connexion est finie (flux fermé, processus mort, ou `close`).
    pub fn is_closed(&self) -> bool {
        self.inner.pending.lock().unwrap().is_none()
    }

    /// Ferme le transport (HTTP : `DELETE` de la session, au mieux).
    pub async fn close(&self) {
        self.inner.transport.close().await;
        self.reader.abort();
        self.inner.close_pending();
    }
}
