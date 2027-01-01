//! Le client face aux requêtes d'un serveur : capacités annoncées seulement si
//! déclarées, requête routée vers l'appel en cours, refus propre quand l'appel est ambigu,
//! délai suspendu pendant l'attente humaine, définition de plugin restreinte.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_extensions::mcp::{
    config_hash, ClientCaps, McpClient, McpError, McpServerDef, McpTransport, McpTransportKind,
    ServerCall, ServerRequests,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const T: Duration = Duration::from_secs(5);

/// Serveur factice : `tools/call` envoie d'abord une requête `method` au client, puis répond
/// quand il a reçu la réponse.
struct Fake {
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    tx: mpsc::UnboundedSender<Value>,
    sent: Arc<Mutex<Vec<Value>>>,
    ask: &'static str,
    pending: Mutex<Option<Value>>,
}

#[async_trait]
impl McpTransport for Fake {
    async fn send(&self, msg: Value) -> Result<(), McpError> {
        self.sent.lock().unwrap().push(msg.clone());
        let id = msg.get("id").cloned();
        match (msg["method"].as_str(), id) {
            (Some("initialize"), Some(id)) => {
                let _ = self.tx.send(json!({"jsonrpc":"2.0","id":id,
                    "result":{"protocolVersion":"2025-06-18","capabilities":{}}}));
            }
            (Some("tools/call"), Some(id)) => {
                let name = msg["params"]["name"].as_str().unwrap_or("");
                if name == "plain" {
                    let _ = self.tx.send(json!({"jsonrpc":"2.0","id":id,
                        "result":{"content":[{"type":"text","text":"ok"}]}}));
                } else {
                    // Requête du serveur ; l'appel finit à la réception de la réponse.
                    let _ = self
                        .tx
                        .send(json!({"jsonrpc":"2.0","id":"s1","method":self.ask,
                        "params":{"message":"m"}}));
                    *self.pending.lock().unwrap() = Some(id);
                }
            }
            (None, Some(sid)) if sid == "s1" => {
                let id = self.pending.lock().unwrap().take().unwrap();
                let _ = self.tx.send(json!({"jsonrpc":"2.0","id":id,
                    "result":{"content":[{"type":"text","text":msg.to_string()}]}}));
            }
            _ => {}
        }
        Ok(())
    }
    async fn recv(&self) -> Result<Value, McpError> {
        self.rx.lock().await.recv().await.ok_or(McpError::Closed)
    }
    async fn close(&self) {}
}

fn fake(ask: &'static str) -> (Box<dyn McpTransport>, Arc<Mutex<Vec<Value>>>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let sent = Arc::new(Mutex::new(Vec::new()));
    (
        Box::new(Fake {
            rx: tokio::sync::Mutex::new(rx),
            tx,
            sent: sent.clone(),
            ask,
            pending: Mutex::new(None),
        }),
        sent,
    )
}

struct Handler {
    delay: Duration,
    seen: Mutex<Vec<String>>,
}

#[async_trait]
impl ServerRequests for Handler {
    async fn elicit(&self, _p: Value, _c: CancellationToken) -> Value {
        self.seen.lock().unwrap().push("elicit".into());
        tokio::time::sleep(self.delay).await;
        json!({"action": "accept", "content": {"a": "b"}})
    }
    async fn sample(&self, _p: Value, _c: CancellationToken) -> Result<Value, (i64, String)> {
        self.seen.lock().unwrap().push("sample".into());
        Ok(json!({"role": "assistant", "content": {"type": "text", "text": "r"}, "model": "m"}))
    }
}

fn handler(delay: Duration) -> Arc<Handler> {
    Arc::new(Handler {
        delay,
        seen: Mutex::default(),
    })
}

#[tokio::test]
async fn capabilities_are_announced_only_when_declared() {
    for (caps, want) in [
        (ClientCaps::default(), json!({})),
        (
            ClientCaps {
                elicitation: true,
                sampling: false,
            },
            json!({"elicitation": {}}),
        ),
        (
            ClientCaps {
                elicitation: true,
                sampling: true,
            },
            json!({"elicitation": {}, "sampling": {}}),
        ),
    ] {
        let (t, sent) = fake("elicitation/create");
        McpClient::connect_with(t, T, caps).await.unwrap();
        let init = sent.lock().unwrap()[0].clone();
        assert_eq!(init["params"]["capabilities"], want);
    }
}

#[tokio::test]
async fn a_server_request_is_answered_by_the_handler_of_the_running_call() {
    let (t, sent) = fake("elicitation/create");
    let c = McpClient::connect_with(
        t,
        T,
        ClientCaps {
            elicitation: true,
            sampling: false,
        },
    )
    .await
    .unwrap();
    let h = handler(Duration::ZERO);
    let r = c
        .call_tool_with(
            "ask",
            json!({}),
            T,
            &CancellationToken::new(),
            Some(ServerCall { handler: h.clone() }),
        )
        .await
        .unwrap();
    assert_eq!(h.seen.lock().unwrap().as_slice(), ["elicit"]);
    let reply = r.content[0]["text"].as_str().unwrap();
    assert!(reply.contains("accept"), "{reply}");
    // La réponse est partie avec l'id du serveur.
    assert!(sent.lock().unwrap().iter().any(|m| m["id"] == "s1"));
}

#[tokio::test]
async fn without_a_handler_or_without_the_capability_the_request_gets_method_not_found() {
    // Capacité déclarée mais appel sans gestionnaire : refus (decline).
    let (t, _) = fake("elicitation/create");
    let c = McpClient::connect_with(
        t,
        T,
        ClientCaps {
            elicitation: true,
            sampling: false,
        },
    )
    .await
    .unwrap();
    let r = c
        .call_tool("ask", json!({}), T, &CancellationToken::new())
        .await
        .unwrap();
    assert!(r.content[0]["text"].as_str().unwrap().contains("decline"));
    // Capacité non déclarée : -32601, comme avant ce lot.
    let (t, _) = fake("elicitation/create");
    let c = McpClient::connect(t, T).await.unwrap();
    let r = c
        .call_tool("ask", json!({}), T, &CancellationToken::new())
        .await
        .unwrap();
    assert!(r.content[0]["text"].as_str().unwrap().contains("-32601"));
}

#[tokio::test]
async fn a_sampling_request_without_a_handler_is_rejected_with_minus_one() {
    let (t, _) = fake("sampling/createMessage");
    let c = McpClient::connect_with(
        t,
        T,
        ClientCaps {
            elicitation: false,
            sampling: true,
        },
    )
    .await
    .unwrap();
    let r = c
        .call_tool("ask", json!({}), T, &CancellationToken::new())
        .await
        .unwrap();
    assert!(r.content[0]["text"].as_str().unwrap().contains("-1"));
}

#[tokio::test(start_paused = true)]
async fn the_call_timeout_is_suspended_while_the_human_answers() {
    let (t, _) = fake("elicitation/create");
    let c = McpClient::connect_with(
        t,
        T,
        ClientCaps {
            elicitation: true,
            sampling: false,
        },
    )
    .await
    .unwrap();
    // Le gestionnaire met 30 s ; l'appel n'a que 5 s : il n'expire pas pendant l'attente.
    let h = handler(Duration::from_secs(30));
    let r = c
        .call_tool_with(
            "ask",
            json!({}),
            Duration::from_secs(5),
            &CancellationToken::new(),
            Some(ServerCall { handler: h }),
        )
        .await;
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn a_plugin_definition_cannot_enable_oauth_elicitation_or_sampling() {
    let d = McpServerDef {
        name: "p_x".into(),
        transport: McpTransportKind::Http {
            url: "https://x/mcp".into(),
            headers: Default::default(),
        },
        enabled_default: true,
        require_approval: false,
        timeout: Duration::from_secs(10),
        include: vec![],
        exclude: vec![],
        ask: vec![],
        allow: vec![],
        network: true,
        files_read: None,
        files_write: Vec::new(),
        config_hash: config_hash(&json!({})),
        secrets: vec![],
        error: None,
        oauth: true,
        personal: true,
        elicitation: true,
        sampling: true,
    }
    .restricted_to_plugin();
    assert!(d.require_approval && !d.oauth && !d.personal && !d.elicitation && !d.sampling);
}
