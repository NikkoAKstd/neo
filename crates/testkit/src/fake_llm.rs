use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::post;
use axum::Router;
use bytes::Bytes;
use serde_json::Value;

/// One tool call of a [`Scripted::ToolCalls`] reply.
#[derive(Debug, Clone)]
pub struct ScriptedToolCall {
    pub id: String,
    pub name: String,
    /// Complete arguments, a JSON text; streamed in fragments of 8 characters.
    pub args_json: String,
}

/// One scripted reply; one entry is consumed per `POST /v1/chat/completions`.
#[derive(Debug, Clone)]
pub enum Scripted {
    /// Standard OpenAI SSE stream: one content chunk per delta, a `stop` chunk,
    /// a usage chunk, then `data: [DONE]`.
    Text(Vec<String>),
    /// HTTP error with a minimal JSON body `{"error":{"message":"fake error","type":"fake"}}`.
    Status(u16),
    /// HTTP error with an arbitrary body (e.g. a context-length-exceeded error).
    Error { status: u16, body: String },
    /// Emit the first `after_chunks` of `chunks` as content deltas, then abort the
    /// connection without `[DONE]` and without a finish chunk.
    Cut {
        after_chunks: usize,
        chunks: Vec<String>,
    },
    /// OpenAI SSE stream of tool calls: id and name in a first delta per call,
    /// arguments in 8-character fragments interleaved across calls, then `finish_reason:"tool_calls"`,
    /// a usage chunk and `data: [DONE]`.
    ToolCalls(Vec<ScriptedToolCall>),
    /// A reply stopped at the output limit (`finish_reason:"length"`): the content, then the calls, whose
    /// arguments may be unfinished JSON.
    OutputLimit {
        text: String,
        calls: Vec<ScriptedToolCall>,
    },
    /// HTTP 200 `text/event-stream` containing only `data: [DONE]`.
    Empty,
    /// Sends one content chunk, then nothing: the connection stays open until the client leaves.
    Hang(String),
}

struct Shared {
    script: Mutex<VecDeque<Scripted>>,
    /// `(needle, script)`: a request whose FIRST `user` message contains
    /// `needle` consumes that script (first matching route wins); empty
    /// when the server was started with a single script.
    routes: Mutex<Vec<(String, VecDeque<Scripted>)>>,
    requests: Mutex<Vec<Value>>,
    /// The `authorization` header of each request, in the same order as `requests`.
    credentials: Mutex<Vec<String>>,
    delay: Duration,
}

/// Content of the first `user` message of a request body. A message with multi-part content (an
/// image call) gives its FIRST text part.
pub fn first_user_message(req: &Value) -> &str {
    req["messages"]
        .as_array()
        .and_then(|m| m.iter().find(|m| m["role"] == "user"))
        .and_then(|m| {
            m["content"].as_str().or_else(|| {
                m["content"]
                    .as_array()?
                    .iter()
                    .find(|p| p["type"] == "text")?["text"]
                    .as_str()
            })
        })
        .unwrap_or_default()
}

/// Deterministic fake of an OpenAI-compatible provider, served on `127.0.0.1:<port>`.
/// It runs on its own thread and runtime and stops (connections included) on drop.
pub struct FakeLlm {
    pub base_url: String,
    shared: Arc<Shared>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl FakeLlm {
    /// Starts the server; events are emitted back to back.
    pub fn start(script: Vec<Scripted>) -> FakeLlm {
        Self::start_with_delay(script, Duration::ZERO)
    }

    /// Like `start`, but waits `event_delay` between SSE events, so each event is
    /// flushed in its own TCP write and a client observes incremental chunks.
    pub fn start_with_delay(script: Vec<Scripted>, event_delay: Duration) -> FakeLlm {
        Self::start_inner(script, Vec::new(), event_delay)
    }

    /// One script per conversation: a request is answered from the first
    /// route whose needle appears in its first `user` message (so parallel
    /// conversations, e.g. sub-agents, each get their own replies whatever
    /// the order of their requests). A needle `model:<id>` matches the
    /// requests for that model instead. A request matching no route, or whose
    /// route is exhausted, gets an HTTP 500.
    pub fn start_routed(routes: Vec<(&str, Vec<Scripted>)>) -> FakeLlm {
        let routes = routes
            .into_iter()
            .map(|(n, s)| (n.to_owned(), s.into()))
            .collect();
        Self::start_inner(Vec::new(), routes, Duration::ZERO)
    }

    fn start_inner(
        script: Vec<Scripted>,
        routes: Vec<(String, VecDeque<Scripted>)>,
        event_delay: Duration,
    ) -> FakeLlm {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1:0");
        listener.set_nonblocking(true).expect("set_nonblocking");
        let port = listener.local_addr().expect("local_addr").port();
        let shared = Arc::new(Shared {
            script: Mutex::new(script.into()),
            routes: Mutex::new(routes),
            requests: Mutex::new(Vec::new()),
            credentials: Mutex::new(Vec::new()),
            delay: event_delay,
        });
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let state = shared.clone();
        let thread = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).expect("from_std");
                let app = Router::new()
                    .route("/v1/chat/completions", post(handle))
                    .with_state(state);
                tokio::select! {
                    _ = axum::serve(listener, app) => {}
                    _ = rx => {}
                }
            });
            // Dropping the runtime cancels every remaining connection task.
        });
        FakeLlm {
            base_url: format!("http://127.0.0.1:{port}"),
            shared,
            shutdown: Some(tx),
            thread: Some(thread),
        }
    }

    /// One more route, for a script that needs something only known once the server runs (an id).
    pub fn add_route(&self, needle: &str, script: Vec<Scripted>) {
        let mut routes = self.shared.routes.lock().unwrap();
        routes.push((needle.to_owned(), script.into()));
    }

    /// Request bodies received so far (parsed JSON; a non-JSON body is kept as a string).
    pub fn requests(&self) -> Vec<Value> {
        self.shared.requests.lock().unwrap().clone()
    }

    /// The `authorization` header of each request received (empty when it had none).
    pub fn credentials(&self) -> Vec<String> {
        self.shared.credentials.lock().unwrap().clone()
    }

    /// Forgets the requests received so far: over thousands of turns they weigh more than the server under test.
    pub fn forget_requests(&self) {
        *self.shared.requests.lock().unwrap() = Vec::new();
    }

    /// The requests whose first `user` message contains `needle`.
    pub fn requests_for(&self, needle: &str) -> Vec<Value> {
        self.requests()
            .into_iter()
            .filter(|r| first_user_message(r).contains(needle))
            .collect()
    }
}

impl Drop for FakeLlm {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn json_response(status: u16, body: String) -> Response {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap()
}

fn content_event(delta: &str) -> String {
    // Built by hand to keep the exact OpenAI key order; the delta is JSON-escaped.
    let delta = Value::String(delta.to_string());
    format!(
        "data: {{\"id\":\"chatcmpl-fake\",\"object\":\"chat.completion.chunk\",\"choices\":[{{\"index\":0,\"delta\":{{\"content\":{delta}}},\"finish_reason\":null}}]}}\n\n"
    )
}

fn text_events(deltas: &[String]) -> Vec<String> {
    let mut ev: Vec<String> = deltas.iter().map(|d| content_event(d)).collect();
    ev.push(
        "data: {\"id\":\"chatcmpl-fake\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n"
            .to_string(),
    );
    ev.push(format!(
        "data: {{\"object\":\"chat.completion.chunk\",\"choices\":[],\"usage\":{{\"prompt_tokens\":10,\"completion_tokens\":{}}}}}\n\n",
        deltas.len()
    ));
    ev.push("data: [DONE]\n\n".to_string());
    ev
}

fn chunk_event(delta: Value, finish: Value) -> String {
    let v = serde_json::json!({
        "id": "chatcmpl-fake",
        "object": "chat.completion.chunk",
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
    });
    format!("data: {v}\n\n")
}

fn tool_call_events(calls: &[ScriptedToolCall], finish: &str) -> Vec<String> {
    let mut ev = Vec::new();
    for (index, c) in calls.iter().enumerate() {
        ev.push(chunk_event(
            serde_json::json!({"tool_calls": [{
                "index": index, "id": c.id, "type": "function",
                "function": {"name": c.name, "arguments": ""},
            }]}),
            Value::Null,
        ));
    }
    // Argument fragments of the calls are interleaved round-robin.
    let frags: Vec<Vec<String>> = calls
        .iter()
        .map(|c| {
            let chars: Vec<char> = c.args_json.chars().collect();
            // 8 characters each; larger for huge arguments, which would otherwise make tens of
            // thousands of events and slow a test down to its timeout.
            let size = chars.len().div_ceil(2048).max(8);
            chars.chunks(size).map(|p| p.iter().collect()).collect()
        })
        .collect();
    for round in 0..frags.iter().map(Vec::len).max().unwrap_or(0) {
        for (index, f) in frags.iter().enumerate() {
            if let Some(frag) = f.get(round) {
                ev.push(chunk_event(
                    serde_json::json!({"tool_calls": [{
                        "index": index, "function": {"arguments": frag},
                    }]}),
                    Value::Null,
                ));
            }
        }
    }
    ev.push(chunk_event(serde_json::json!({}), finish.into()));
    ev.push(
        "data: {\"object\":\"chat.completion.chunk\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1}}\n\n"
            .to_string(),
    );
    ev.push("data: [DONE]\n\n".to_string());
    ev
}

fn sse_response(events: Vec<String>, abort: bool, delay: Duration) -> Response {
    let mut items: Vec<Result<Bytes, io::Error>> =
        events.into_iter().map(|e| Ok(Bytes::from(e))).collect();
    if abort {
        items.push(Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            "fake llm cut",
        )));
    }
    let stream = futures_util::stream::unfold(
        (items.into_iter(), true),
        move |(mut it, first)| async move {
            let item = it.next()?;
            if !first {
                if delay.is_zero() {
                    tokio::task::yield_now().await;
                } else {
                    tokio::time::sleep(delay).await;
                }
            }
            Some((item, (it, false)))
        },
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(stream))
        .unwrap()
}

async fn handle(
    State(shared): State<Arc<Shared>>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let credential = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    shared
        .credentials
        .lock()
        .unwrap()
        .push(credential.to_owned());
    let parsed = serde_json::from_slice::<Value>(&body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned()));
    let next = {
        let mut routes = shared.routes.lock().unwrap();
        if routes.is_empty() {
            shared.script.lock().unwrap().pop_front()
        } else {
            let first = first_user_message(&parsed);
            let model = parsed["model"].as_str().unwrap_or_default();
            routes
                .iter_mut()
                .find(|(needle, _)| match needle.strip_prefix("model:") {
                    Some(id) => id == model,
                    None => first.contains(needle.as_str()),
                })
                .and_then(|(_, s)| s.pop_front())
        }
    };
    shared.requests.lock().unwrap().push(parsed);
    let delay = shared.delay;
    match next {
        None => json_response(500, r#"{"error":{"message":"script exhausted"}}"#.into()),
        Some(Scripted::Text(deltas)) => sse_response(text_events(&deltas), false, delay),
        Some(Scripted::Status(s)) => json_response(
            s,
            r#"{"error":{"message":"fake error","type":"fake"}}"#.into(),
        ),
        Some(Scripted::Error { status, body }) => json_response(status, body),
        Some(Scripted::Cut {
            after_chunks,
            chunks,
        }) => {
            let ev: Vec<String> = chunks
                .iter()
                .take(after_chunks)
                .map(|d| content_event(d))
                .collect();
            sse_response(ev, true, delay)
        }
        Some(Scripted::ToolCalls(calls)) => {
            sse_response(tool_call_events(&calls, "tool_calls"), false, delay)
        }
        Some(Scripted::OutputLimit { text, calls }) => {
            let mut ev = Vec::new();
            if !text.is_empty() {
                ev.push(content_event(&text));
            }
            ev.extend(tool_call_events(&calls, "length"));
            sse_response(ev, false, delay)
        }
        Some(Scripted::Hang(chunk)) => {
            use futures_util::StreamExt;
            let first = Ok::<_, io::Error>(Bytes::from(content_event(&chunk)));
            let stream = futures_util::stream::once(async move { first })
                .chain(futures_util::stream::pending());
            Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }
        Some(Scripted::Empty) => sse_response(vec!["data: [DONE]\n\n".to_string()], false, delay),
    }
}
