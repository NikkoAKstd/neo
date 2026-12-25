//! Client MCP sur un faux transport en mémoire.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_extensions::mcp::{
    parse_message, redact, render_call_result, McpCallResult, McpClient, McpError, McpTransport,
    MCP_MAX_MESSAGE_BYTES, MCP_OUTPUT_MAX_BYTES,
};
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const T: Duration = Duration::from_secs(5);

/// Côté « serveur » du faux transport : pousse des messages vers le client.
#[derive(Clone)]
struct Sink(Arc<Mutex<Option<mpsc::UnboundedSender<Value>>>>);

impl Sink {
    fn push(&self, v: Value) {
        if let Some(tx) = self.0.lock().unwrap().as_ref() {
            let _ = tx.send(v);
        }
    }
    fn close(&self) {
        self.0.lock().unwrap().take();
    }
}

type Handler = Arc<dyn Fn(&Value, &Sink) + Send + Sync>;

struct Fake {
    sink: Sink,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    sent: Arc<Mutex<Vec<Value>>>,
    handler: Handler,
    stdio: bool,
    /// Messages dont l'envoi reste bloqué (transport lent).
    slow: fn(&Value) -> bool,
}

#[async_trait]
impl McpTransport for Fake {
    async fn send(&self, msg: Value) -> Result<(), McpError> {
        self.sent.lock().unwrap().push(msg.clone());
        if (self.slow)(&msg) {
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
        (self.handler)(&msg, &self.sink);
        Ok(())
    }
    async fn recv(&self) -> Result<Value, McpError> {
        self.rx.lock().await.recv().await.ok_or(McpError::Closed)
    }
    async fn close(&self) {
        self.sink.close();
    }
    fn is_stdio(&self) -> bool {
        self.stdio
    }
}

fn fake(stdio: bool, handler: Handler) -> (Box<dyn McpTransport>, Arc<Mutex<Vec<Value>>>, Sink) {
    fake_slow(stdio, handler, |_| false)
}

fn fake_slow(
    stdio: bool,
    handler: Handler,
    slow: fn(&Value) -> bool,
) -> (Box<dyn McpTransport>, Arc<Mutex<Vec<Value>>>, Sink) {
    let (tx, rx) = mpsc::unbounded_channel();
    let sink = Sink(Arc::new(Mutex::new(Some(tx))));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let t = Fake {
        sink: sink.clone(),
        rx: tokio::sync::Mutex::new(rx),
        sent: sent.clone(),
        handler,
        stdio,
        slow,
    };
    (Box::new(t), sent, sink)
}

fn ok(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// Répond à `initialize` avec `version`, puis délègue au reste.
fn server(
    version: &'static str,
    rest: impl Fn(&str, &Value, &Sink) + Send + Sync + 'static,
) -> Handler {
    Arc::new(move |msg: &Value, sink: &Sink| {
        let method = msg["method"].as_str().unwrap_or("");
        if method == "initialize" {
            sink.push(ok(
                &msg["id"],
                json!({"protocolVersion": version, "capabilities": {"tools": {}},
                       "serverInfo": {"name": "fake", "version": "1"}}),
            ));
        } else {
            rest(method, msg, sink);
        }
    })
}

fn tool(name: &str) -> Value {
    json!({"name": name, "description": format!("tool {name}"),
           "inputSchema": {"type": "object", "properties": {}}})
}

async fn connect(h: Handler) -> (McpClient, Arc<Mutex<Vec<Value>>>, Sink) {
    let (t, sent, sink) = fake(false, h);
    let c = McpClient::connect(t, T).await.expect("connect");
    (c, sent, sink)
}

#[tokio::test]
async fn initialise_et_annonce_rien() {
    let (_c, sent, _) = connect(server("2025-06-18", |_, _, _| {})).await;
    let sent = sent.lock().unwrap().clone();
    assert_eq!(sent[0]["method"], "initialize");
    assert_eq!(sent[0]["params"]["protocolVersion"], "2025-06-18");
    assert_eq!(sent[0]["params"]["capabilities"], json!({}));
    assert_eq!(sent[0]["params"]["clientInfo"]["name"], "neo");
    assert_eq!(
        sent[0]["params"]["clientInfo"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(sent[1]["method"], "notifications/initialized");
    assert!(sent[1].get("id").is_none());
}

#[tokio::test]
async fn versions_acceptees_et_refusees() {
    for v in ["2025-06-18", "2025-03-26"] {
        let (t, _, _) = fake(false, server(v, |_, _, _| {}));
        assert!(McpClient::connect(t, T).await.is_ok(), "{v}");
    }
    let (t, _, _) = fake(true, server("2024-11-05", |_, _, _| {}));
    assert!(McpClient::connect(t, T).await.is_ok());
    for (stdio, v) in [(false, "2024-11-05"), (true, "1999-01-01")] {
        let (t, _, _) = fake(stdio, server(v, |_, _, _| {}));
        let e = McpClient::connect(t, T).await.err().expect("refus");
        assert_eq!(
            e.to_string(),
            format!("MCP protocol error: unsupported MCP protocol version {v}")
        );
    }
}

#[tokio::test]
async fn delai_d_initialisation() {
    let (t, _, _) = fake(false, Arc::new(|_: &Value, _: &Sink| {}));
    let e = McpClient::connect(t, Duration::from_millis(100))
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::Timeout("initialize"));
    assert_eq!(e.to_string(), "MCP initialize timed out");
}

#[tokio::test]
async fn pagination_trois_pages() {
    let (c, sent, _) = connect(server("2025-06-18", |m, msg, sink| {
        if m == "tools/list" {
            let (tools, next) = match msg["params"]["cursor"].as_str() {
                None => (vec![tool("a"), tool("b")], json!("p2")),
                Some("p2") => (vec![tool("c")], json!("p3")),
                Some("p3") => (vec![tool("d")], Value::Null),
                Some(_) => panic!("curseur inconnu"),
            };
            let mut r = json!({"tools": tools});
            if !next.is_null() {
                r["nextCursor"] = next;
            }
            sink.push(ok(&msg["id"], r));
        }
    }))
    .await;
    let tools = c.list_tools(T).await.unwrap();
    let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c", "d"]);
    assert_eq!(tools[0].description, "tool a");
    assert_eq!(
        tools[0].input_schema,
        json!({"type": "object", "properties": {}})
    );
    let lists = sent
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["method"] == "tools/list")
        .count();
    assert_eq!(lists, 3);
}

#[tokio::test]
async fn pagination_bornee_a_dix_pages() {
    let (c, sent, _) = connect(server("2025-06-18", |m, msg, sink| {
        if m == "tools/list" {
            // Curseur sans fin.
            sink.push(ok(
                &msg["id"],
                json!({"tools": [tool("x")], "nextCursor": "again"}),
            ));
        }
    }))
    .await;
    let tools = c.list_tools(T).await.unwrap();
    assert_eq!(tools.len(), 1, "doublons écartés");
    let lists = sent
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["method"] == "tools/list")
        .count();
    assert_eq!(lists, 10);
}

#[tokio::test]
async fn soixante_dix_outils_donnent_64_et_gros_schema_ecarte() {
    let (c, _, _) = connect(server("2025-06-18", |m, msg, sink| {
        if m == "tools/list" {
            let mut tools: Vec<Value> = vec![json!({
                "name": "huge",
                "inputSchema": {"type": "object", "description": "x".repeat(20 * 1024)}
            })];
            tools.extend((0..70).map(|i| tool(&format!("t{i}"))));
            sink.push(ok(&msg["id"], json!({"tools": tools})));
        }
    }))
    .await;
    let tools = c.list_tools(T).await.unwrap();
    assert_eq!(tools.len(), 64);
    assert_eq!(tools[0].name, "t0");
    assert!(tools.iter().all(|t| t.name != "huge"));
    assert_eq!(tools[0].description, "tool t0");
}

fn call_server(result: Value) -> Handler {
    server("2025-06-18", move |m, msg, sink| {
        if m == "tools/call" {
            sink.push(ok(&msg["id"], result.clone()));
        }
    })
}

async fn call(result: Value) -> Result<String, String> {
    let (c, sent, _) = connect(call_server(result)).await;
    let r = c
        .call_tool("echo", json!({"text": "hi"}), T, &CancellationToken::new())
        .await
        .unwrap();
    let call = sent
        .lock()
        .unwrap()
        .iter()
        .find(|m| m["method"] == "tools/call")
        .cloned()
        .unwrap();
    assert_eq!(
        call["params"],
        json!({"name": "echo", "arguments": {"text": "hi"}})
    );
    render_call_result(&r)
}

#[tokio::test]
async fn resultats_texte_image_erreur_structure() {
    let r = call(
        json!({"content": [{"type": "text", "text": "un"}, {"type": "text", "text": "deux"}]}),
    )
    .await;
    assert_eq!(r, Ok("un\ndeux".into()));

    let r = call(json!({"content": [
        {"type": "text", "text": "voir"},
        {"type": "image", "mimeType": "image/png", "data": "aGVsbG8="}
    ]}))
    .await;
    assert_eq!(r, Ok("voir\n[image omis : image/png, 5 octets]".into()));

    let r = call(json!({"content": [{"type": "text", "text": "boom"}], "isError": true})).await;
    assert_eq!(r, Err("boom".into()));

    let r = call(json!({"content": [], "structuredContent": {"n": 1}})).await;
    assert_eq!(r, Ok(r#"{"n":1}"#.into()));

    // Avec du texte, structuredContent n'est pas ajouté.
    let r =
        call(json!({"content": [{"type": "text", "text": "t"}], "structuredContent": {"n": 1}}))
            .await;
    assert_eq!(r, Ok("t".into()));
}

#[test]
fn sortie_de_200_kio_coupee_a_50_kio() {
    let mut big = "D".repeat(1000);
    big.push_str(&"m".repeat(200 * 1024));
    big.push_str(&"F".repeat(1000));
    let r: McpCallResult =
        serde_json::from_value(json!({"content": [{"type": "text", "text": big}]})).unwrap();
    let out = render_call_result(&r).unwrap();
    assert!(out.len() <= MCP_OUTPUT_MAX_BYTES);
    assert!(out.len() > MCP_OUTPUT_MAX_BYTES - 100);
    assert!(out.starts_with(&"D".repeat(1000)));
    assert!(out.ends_with(&"F".repeat(1000)));
    assert!(out.contains("bytes omitted"));
}

#[tokio::test]
async fn requete_sampling_refusee_et_appel_continue() {
    let call_id: Arc<Mutex<Option<Value>>> = Arc::default();
    let cid = call_id.clone();
    let (c, sent, _) = connect(server("2025-06-18", move |m, msg, sink| {
        if m == "tools/call" {
            *cid.lock().unwrap() = Some(msg["id"].clone());
            sink.push(
                json!({"jsonrpc": "2.0", "id": "srv-1", "method": "sampling/createMessage",
                             "params": {"messages": [], "maxTokens": 8}}),
            );
            sink.push(json!({"jsonrpc": "2.0", "id": 77, "method": "roots/list"}));
        } else if msg["id"] == "srv-1" {
            // La réponse du client arrive : l'appel se termine.
            let id = cid.lock().unwrap().clone().unwrap();
            sink.push(ok(
                &id,
                json!({"content": [{"type": "text", "text": "fini"}]}),
            ));
        }
    }))
    .await;
    let r = c
        .call_tool("ask_sampling", json!({}), T, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(render_call_result(&r), Ok("fini".into()));
    let sent = sent.lock().unwrap().clone();
    let reply = sent.iter().find(|m| m["id"] == "srv-1").unwrap();
    assert_eq!(
        reply,
        &json!({"jsonrpc": "2.0", "id": "srv-1",
                "error": {"code": -32601, "message": "method not supported by this client"}})
    );
    assert!(sent
        .iter()
        .any(|m| m["id"] == 77 && m["error"]["code"] == -32601));
}

#[tokio::test]
async fn list_changed_et_ping() {
    let (c, _, sink) = connect(server("2025-06-18", |m, msg, sink| {
        if m == "ping" {
            sink.push(ok(&msg["id"], json!({})));
        }
    }))
    .await;
    assert!(!c.tools_changed());
    sink.push(json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"}));
    // Le ping passe après la notification (même file) : elle est traitée.
    c.ping(T).await.unwrap();
    assert!(c.tools_changed());
}

#[tokio::test]
async fn annulation_envoie_cancelled() {
    let (c, sent, _) = connect(server("2025-06-18", |_, _, _| {})).await;
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        c2.cancel();
    });
    let e = c
        .call_tool("sleep", json!({"s": 60}), T, &cancel)
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::Cancelled);
    // La notification part dans une tâche détachée.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let sent = sent.lock().unwrap().clone();
    let call = sent.iter().find(|m| m["method"] == "tools/call").unwrap();
    let n = sent
        .iter()
        .find(|m| m["method"] == "notifications/cancelled")
        .expect("notifications/cancelled");
    assert_eq!(
        n["params"],
        json!({"requestId": call["id"], "reason": "interrupted"})
    );
}

#[tokio::test]
async fn delai_d_appel() {
    let (c, _, _) = connect(server("2025-06-18", |_, _, _| {})).await;
    let e = c
        .call_tool(
            "sleep",
            json!({}),
            Duration::from_millis(80),
            &CancellationToken::new(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e.to_string(), "MCP tools/call timed out");
}

#[tokio::test]
async fn message_trop_gros() {
    let (c, _, _) = connect(call_server(json!({"content": [
        {"type": "text", "text": "x".repeat(MCP_MAX_MESSAGE_BYTES)}
    ]})))
    .await;
    let e = c
        .call_tool("big", json!({}), T, &CancellationToken::new())
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::TooLarge);
    assert_eq!(e.to_string(), "MCP message too large");
}

#[tokio::test]
async fn erreur_distante_et_fermeture() {
    let (c, _, sink) = connect(server("2025-06-18", |m, msg, sink| {
        if m == "tools/call" {
            sink.push(json!({"jsonrpc": "2.0", "id": msg["id"],
                             "error": {"code": -32602, "message": "Unknown tool: x"}}));
        }
    }))
    .await;
    let e = c
        .call_tool("x", json!({}), T, &CancellationToken::new())
        .await
        .err()
        .unwrap();
    assert_eq!(e.to_string(), "MCP server error -32602: Unknown tool: x");
    sink.close();
    let e = c.ping(T).await.err().unwrap();
    assert_eq!(e, McpError::Closed);
    assert_eq!(e.to_string(), "MCP connection closed");
}

#[test]
fn affichages_exacts() {
    assert_eq!(
        McpError::Busy.to_string(),
        "2 MCP servers are already running; try again later"
    );
    assert_eq!(
        McpError::Disabled("gh".into()).to_string(),
        "MCP server 'gh' is disabled"
    );
    assert_eq!(
        McpError::Unknown("gh".into()).to_string(),
        "MCP server 'gh' not found"
    );
    assert_eq!(
        McpError::Unavailable("down".into()).to_string(),
        "MCP server unavailable: down"
    );
}

#[test]
fn analyse_bornee() {
    // Ligne de 5 Mio.
    let big = format!("\"{}\"", "x".repeat(5 * 1024 * 1024));
    assert_eq!(parse_message(big.as_bytes()), Err(McpError::TooLarge));
    // Non UTF-8.
    assert!(matches!(
        parse_message(b"{\"a\":\"\xff\xfe\"}"),
        Err(McpError::Protocol(_))
    ));
    // JSON profondément imbriqué : refusé avant serde.
    let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
    assert_eq!(
        parse_message(deep.as_bytes()),
        Err(McpError::Protocol("JSON nested too deeply".into()))
    );
    // Les crochets dans une chaîne ne comptent pas.
    let s = format!("{{\"a\":\"{}\"}}", "[".repeat(1000));
    assert!(parse_message(s.as_bytes()).is_ok());
    assert!(matches!(
        parse_message(b"{nope"),
        Err(McpError::Protocol(_))
    ));
    assert_eq!(parse_message(br#"{"a":1}"#), Ok(json!({"a": 1})));
}

#[tokio::test]
async fn erreur_d_outil_sans_texte() {
    let r = call(json!({"content": [], "isError": true})).await;
    assert_eq!(r, Err("MCP tool returned an error".into()));
}

#[tokio::test]
async fn annulation_rapide_meme_si_la_notification_traine() {
    let (t, sent, _) = fake_slow(false, server("2025-06-18", |_, _, _| {}), |m| {
        m["method"] == "notifications/cancelled"
    });
    let c = McpClient::connect(t, T).await.unwrap();
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        c2.cancel();
    });
    let started = std::time::Instant::now();
    let e = c
        .call_tool("sleep", json!({}), T, &cancel)
        .await
        .err()
        .unwrap();
    assert_eq!(e, McpError::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(sent
        .lock()
        .unwrap()
        .iter()
        .any(|m| m["method"] == "notifications/cancelled"));
}

#[tokio::test]
async fn requetes_du_serveur_ne_gelent_pas_la_lecture() {
    // Les réponses -32601 restent bloquées à l'envoi : la répartition continue.
    let (t, sent, _) = fake_slow(
        false,
        server("2025-06-18", |m, msg, sink| {
            if m == "ping" {
                for i in 0..20 {
                    sink.push(json!({"jsonrpc": "2.0", "id": format!("s{i}"),
                                     "method": "elicitation/create"}));
                }
                sink.push(ok(&msg["id"], json!({})));
            }
        }),
        |m| m.get("error").is_some() && m.get("method").is_none(),
    );
    let c = McpClient::connect(t, T).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), c.ping(T))
        .await
        .expect("ping non gelé")
        .unwrap();
    let replies = sent
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["error"]["code"] == -32601)
        .count();
    assert!(
        (1..20).contains(&replies),
        "réponses en vol bornées : {replies}"
    );
}

#[test]
fn redact_masque_un_secret_coupe_en_fin() {
    let secrets = vec!["tok-SECRET-123".to_string()];
    assert_eq!(
        redact("error: Bearer tok-SEC…", &secrets),
        "error: Bearer ***…"
    );
    assert_eq!(
        redact("error: Bearer tok-SEC", &secrets),
        "error: Bearer ***"
    );
    // Moins de 4 caractères en fin : laissé (trop de faux positifs).
    assert_eq!(redact("x to", &secrets), "x to");
}
