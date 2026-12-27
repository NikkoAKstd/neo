//! A language server as a [`Backend`], rust-analyzer by default.
//!
//! **It can run code of the repository it reads** (a toolchain file, a cargo configuration), so it is only used
//! where a person turned it on. It is started with build scripts, procedural macros and `cargo check` off, cargo
//! offline, and an environment without the variables that may hold keys. It is also confined (the folder read
//! only, no network, see [`crate::sandbox`]) unless the person asked for the opposite. Only places inside the
//! folder are returned.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use neo_core::sensitive;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{oneshot, watch};

use super::{Answer, Backend, Location, Query};

/// Bytes of one message of the server.
const MESSAGE_MAX: usize = 32 * 1024 * 1024;
const FILE_BYTES_MAX: u64 = 2 * 1024 * 1024;
/// How long the server is given to say it has read the project.
const LOAD_PATIENCE: Duration = Duration::from_secs(45);
/// The definitions whose uses are asked for when several have the name.
const TARGETS_MAX: usize = 5;
/// "Content modified" of the protocol: ask again.
const MODIFIED: i64 = -32801;
const LINE_MAX: usize = 400;
/// What the server may read of the environment.
const ENV: [&str; 10] = [
    "PATH",
    "HOME",
    "LANG",
    "LC_ALL",
    "TMPDIR",
    "USER",
    "RUSTUP_HOME",
    "CARGO_HOME",
    "SYSTEMROOT",
    "USERPROFILE",
];

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The settings of rust-analyzer: nothing of the project is built, and every symbol is searched.
pub fn rust_analyzer_settings() -> Value {
    json!({
        "cargo": {"buildScripts": {"enable": false}},
        "procMacro": {"enable": false},
        "checkOnSave": false,
        "cachePriming": {"enable": false},
        "workspace": {"symbol": {"search": {"kind": "all_symbols", "scope": "workspace", "limit": 512}}}
    })
}

/// Did the server read only part of the project? Any warning counts, except the one about the standard
/// library alone (its own dependencies are not downloaded), which changes nothing of the project's.
fn partial(status: &Value) -> bool {
    let message = status["message"].as_str().unwrap_or("");
    let sysroot_only =
        message.contains("for sysroot of") && !message.contains("with dependencies for `");
    status["health"].as_str().is_some_and(|h| h != "ok") && !sysroot_only
}

/// `program` in an absolute folder of `PATH`: never the one a project folder carries.
pub fn on_path(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .filter(|d| d.is_absolute())
        .flat_map(|d| [d.join(program), d.join(format!("{program}.exe"))])
        .find(|p| p.is_file())
}

type Reply = Result<Value, (i64, String)>;

/// What the server says of itself (`experimental/serverStatus`).
#[derive(Clone, Copy, Default)]
struct Status {
    /// It is done reading the project.
    loaded: bool,
    /// It could only read part of it: typically, dependencies that are not downloaded.
    partial: bool,
}

const PARTIAL: &str =
    "it could not read the whole project (`cargo fetch` downloads what it misses)";

struct Conn {
    stdin: Arc<tokio::sync::Mutex<ChildStdin>>,
    pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Reply>>>>,
    next: AtomicI64,
    status: watch::Receiver<Status>,
    gone: watch::Receiver<bool>,
    child: Mutex<Child>,
    /// Where a confined server may write; goes when the server goes.
    _scratch: Option<tempfile::TempDir>,
}

async fn write(stdin: &tokio::sync::Mutex<ChildStdin>, message: &Value) -> Result<(), String> {
    let body = message.to_string();
    let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    let mut s = stdin.lock().await;
    s.write_all(framed.as_bytes())
        .await
        .map_err(|e| format!("the server stopped: {e}"))?;
    s.flush().await.map_err(|e| e.to_string())
}

/// One message, `None` at the end of the stream or on anything malformed.
async fn read_message<R: tokio::io::AsyncBufRead + Unpin>(from: &mut R) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if (&mut *from).take(1024).read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length.filter(|l| *l <= MESSAGE_MAX)?;
    let mut body = vec![0; length];
    from.read_exact(&mut body).await.ok()?;
    serde_json::from_slice(&body).ok()
}

impl Conn {
    async fn request(&self, method: &str, params: Value) -> Reply {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        lock(&self.pending).insert(id, tx);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let sent = write(&self.stdin, &message).await;
        let mut gone = self.gone.clone();
        let reply = match sent {
            Ok(()) => tokio::select! {
                r = rx => r.unwrap_or_else(|_| Err((0, "the server stopped".into()))),
                _ = gone.wait_for(|g| *g) => Err((0, "the server stopped".into())),
            },
            Err(e) => Err((0, e)),
        };
        lock(&self.pending).remove(&id);
        reply
    }

    /// A request, asked again while the server says the project moved under it.
    async fn ask(&self, method: &str, params: Value) -> Result<Value, String> {
        for _ in 0..20 {
            match self.request(method, params.clone()).await {
                Ok(v) => return Ok(v),
                Err((MODIFIED, _)) => tokio::time::sleep(Duration::from_millis(250)).await,
                Err((_, m)) => return Err(m),
            }
        }
        Err("the project keeps changing".into())
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        let message = json!({"jsonrpc": "2.0", "method": method, "params": params});
        write(&self.stdin, &message).await
    }
}

pub struct Lsp {
    program: PathBuf,
    args: Vec<String>,
    settings: Value,
    /// Canonical.
    root: PathBuf,
    confined: bool,
    conn: tokio::sync::Mutex<Option<Arc<Conn>>>,
}

impl Lsp {
    /// Nothing is started before the first query.
    pub fn new(program: PathBuf, args: Vec<String>, settings: Value, root: &Path) -> Lsp {
        Lsp {
            program,
            args,
            settings,
            root: root.to_owned(),
            confined: false,
            conn: Default::default(),
        }
    }

    /// The server is kept to the folder, read only, without network: it cannot be started where that
    /// cannot be done.
    pub fn confined(mut self) -> Lsp {
        self.confined = true;
        self
    }

    /// rust-analyzer for the folder, if the folder is a Rust project and the program is installed.
    pub fn rust_analyzer(root: &Path) -> Result<Lsp, String> {
        if !root.join("Cargo.toml").is_file() {
            return Err("the folder has no Cargo.toml".into());
        }
        let program = on_path("rust-analyzer").ok_or("rust-analyzer is not installed")?;
        Ok(Lsp::new(
            program,
            Vec::new(),
            rust_analyzer_settings(),
            root,
        ))
    }

    async fn connection(&self) -> Result<Arc<Conn>, String> {
        let mut slot = self.conn.lock().await;
        if let Some(c) = slot.as_ref() {
            let alive = matches!(lock(&c.child).try_wait(), Ok(None)) && !*c.gone.borrow();
            if alive {
                return Ok(c.clone());
            }
        }
        let conn = Arc::new(self.start().await?);
        *slot = Some(conn.clone());
        Ok(conn)
    }

    async fn start(&self) -> Result<Conn, String> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.root)
            .env_clear()
            .envs(ENV.iter().filter_map(|k| Some((k, std::env::var_os(k)?))))
            .env("CARGO_NET_OFFLINE", "true")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let scratch = if self.confined {
            let dir = tempfile::Builder::new()
                .prefix("neo-lsp-")
                .tempdir()
                .map_err(|e| format!("it cannot be started: {e}"))?;
            command
                .env("TMPDIR", dir.path())
                .env("CARGO_TARGET_DIR", dir.path().join("target"));
            crate::sandbox::Sandbox::new()
                .read(&self.root)
                .write(dir.path())
                .apply(command.as_std_mut())
                .map_err(|why| {
                    format!(
                        "it cannot be confined here ({why}); \
                         `tools.code_intel.language_server_unsandboxed` runs it as you"
                    )
                })?;
            Some(dir)
        } else {
            None
        };
        let mut child = command
            .spawn()
            .map_err(|e| format!("it cannot be started: {e}"))?;
        let stdin = child.stdin.take().ok_or("internal error")?;
        let stdout = child.stdout.take().ok_or("internal error")?;
        let pending: Arc<Mutex<HashMap<i64, oneshot::Sender<Reply>>>> = Arc::default();
        let (status_tx, status) = watch::channel(Status::default());
        let (gone_tx, gone) = watch::channel(false);
        // Answers to the server's questions go out on their own task: the reader must never wait to write.
        let (to_server, mut outgoing) = tokio::sync::mpsc::unbounded_channel::<Value>();
        let stdin = Arc::new(tokio::sync::Mutex::new(stdin));
        let writer = stdin.clone();
        tokio::spawn(async move {
            while let Some(message) = outgoing.recv().await {
                if write(&writer, &message).await.is_err() {
                    break;
                }
            }
        });
        let conn = Conn {
            stdin,
            pending: pending.clone(),
            next: AtomicI64::new(1),
            status,
            gone,
            child: Mutex::new(child),
            _scratch: scratch,
        };
        // What the server sends: answers, its progress, and questions it must not be left waiting on.
        let settings = self.settings.clone();
        tokio::spawn(async move {
            let mut from = BufReader::new(stdout);
            while let Some(m) = read_message(&mut from).await {
                match (m.get("method").and_then(Value::as_str), m.get("id")) {
                    (None, Some(id)) => {
                        let Some(tx) = id.as_i64().and_then(|i| lock(&pending).remove(&i)) else {
                            continue;
                        };
                        let reply = match m.get("error") {
                            Some(e) => Err((
                                e["code"].as_i64().unwrap_or(0),
                                e["message"].as_str().unwrap_or("error").to_owned(),
                            )),
                            None => Ok(m.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(reply);
                    }
                    (Some(method), Some(id)) => {
                        // The settings again when asked for them: a `null` would mean the defaults, which
                        // build the project.
                        let result = if method == "workspace/configuration" {
                            let n = m["params"]["items"].as_array().map_or(1, Vec::len);
                            Value::Array(vec![settings.clone(); n])
                        } else {
                            Value::Null
                        };
                        let _ =
                            to_server.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
                    }
                    (Some("experimental/serverStatus"), None) => {
                        let params = &m["params"];
                        let _ = status_tx.send(Status {
                            loaded: params["quiescent"] == true,
                            partial: partial(params),
                        });
                    }
                    _ => {}
                }
            }
            lock(&pending).clear();
            let _ = gone_tx.send(true);
        });
        let root =
            url::Url::from_directory_path(&self.root).map_err(|()| "the folder has no URI")?;
        conn.ask(
            "initialize",
            json!({
                "processId": std::process::id(),
                "rootUri": root.as_str(),
                "workspaceFolders": [{"uri": root.as_str(), "name": "project"}],
                "initializationOptions": self.settings,
                "capabilities": {
                    "experimental": {"serverStatusNotification": true},
                    "textDocument": {"diagnostic": {}, "callHierarchy": {}}
                }
            }),
        )
        .await?;
        conn.notify("initialized", json!({})).await?;
        Ok(conn)
    }

    /// The path of a `file:` URI in the folder, `None` outside it or for a credential file.
    fn inside(&self, uri: &str) -> Option<(String, PathBuf)> {
        let path = url::Url::parse(uri).ok()?.to_file_path().ok()?;
        let real = path.canonicalize().ok()?;
        let rel = real.strip_prefix(&self.root).ok()?;
        let rel = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        (!sensitive::is_sensitive_path(&rel)).then_some((rel, real))
    }

    /// The text of line `line` (from 0) of a file.
    fn lines(&self, texts: &mut HashMap<PathBuf, Vec<String>>, path: &Path, line: usize) -> String {
        let text = texts.entry(path.to_owned()).or_insert_with(|| {
            let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= FILE_BYTES_MAX);
            small
                .then(|| std::fs::read_to_string(path).ok())
                .flatten()
                .map(|t| t.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        });
        text.get(line).cloned().unwrap_or_default()
    }

    /// LSP locations (`{uri, range}`) as places of the folder; the second value counts those left out.
    fn places(&self, found: &[Value], note: Option<&str>) -> (Vec<Location>, usize) {
        let mut texts = HashMap::new();
        let mut outside = 0;
        let mut places = Vec::new();
        for l in found {
            let Some((rel, real)) = l["uri"].as_str().and_then(|u| self.inside(u)) else {
                outside += 1;
                continue;
            };
            let line = l["range"]["start"]["line"].as_u64().unwrap_or(0) as usize;
            let text = self.lines(&mut texts, &real, line);
            places.push(Location {
                path: rel,
                line: line + 1,
                text: text.trim().chars().take(LINE_MAX).collect(),
                note: note.map(str::to_owned),
            });
        }
        places.sort();
        places.dedup();
        (places, outside)
    }

    /// The symbols called exactly `name`, as their LSP locations.
    async fn symbols(&self, conn: &Conn, name: &str) -> Result<Vec<Value>, String> {
        let found = conn.ask("workspace/symbol", json!({"query": name})).await?;
        Ok(found
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["name"] == name)
            .map(|s| s["location"].clone())
            .collect())
    }

    /// Where the name itself is written, from the range of its definition; columns are UTF-16 as the protocol's.
    fn name_position(&self, location: &Value, name: &str) -> Option<(Value, Value)> {
        let uri = location["uri"].as_str()?;
        let (_, real) = self.inside(uri)?;
        let start = location["range"]["start"]["line"].as_u64()? as usize;
        let mut texts = HashMap::new();
        for line in start..start + 40 {
            let text = self.lines(&mut texts, &real, line);
            // The range may start at the doc comment and the attributes, which can name it too.
            if ["//", "/*", "*", "#"]
                .iter()
                .any(|c| text.trim_start().starts_with(c))
            {
                continue;
            }
            let word = |c: char| c.is_alphanumeric() || c == '_';
            let at = text
                .match_indices(name)
                .map(|(i, _)| i)
                .find(|i| !text[..*i].ends_with(word) && !text[i + name.len()..].starts_with(word));
            if let Some(i) = at {
                let column = text[..i].encode_utf16().count();
                return Some((json!(uri), json!({"line": line, "character": column})));
            }
        }
        None
    }

    /// Who calls `name` (`incoming`), or what it calls, as the server resolves it.
    async fn calls(
        &self,
        conn: &Conn,
        name: &str,
        incoming: bool,
    ) -> Result<(Vec<Location>, usize), String> {
        let defined = self.symbols(conn, name).await?;
        let mut places = Vec::new();
        let mut outside = 0;
        for d in defined.iter().take(TARGETS_MAX) {
            let Some((uri, position)) = self.name_position(d, name) else {
                continue;
            };
            let items = conn
                .ask(
                    "textDocument/prepareCallHierarchy",
                    json!({"textDocument": {"uri": uri}, "position": position}),
                )
                .await?;
            for item in items.as_array().into_iter().flatten() {
                let (method, end) = if incoming {
                    ("callHierarchy/incomingCalls", "from")
                } else {
                    ("callHierarchy/outgoingCalls", "to")
                };
                let calls = conn.ask(method, json!({"item": item})).await?;
                for call in calls.as_array().into_iter().flatten() {
                    let other = &call[end];
                    let other_name: String = other["name"]
                        .as_str()
                        .unwrap_or("?")
                        .chars()
                        .take(super::NAME_MAX)
                        .collect();
                    // A caller is shown where it calls, a callee where it is defined.
                    let (at, note): (Vec<Value>, String) = if incoming {
                        let at = call["fromRanges"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|r| json!({"uri": other["uri"], "range": r}))
                            .collect();
                        (at, format!("call, in {other_name}"))
                    } else {
                        let at =
                            vec![json!({"uri": other["uri"], "range": other["selectionRange"]})];
                        (at, format!("called by {name}"))
                    };
                    let (found, left) = self.places(&at, Some(&note));
                    places.extend(found);
                    outside += left;
                }
            }
        }
        places.sort();
        places.dedup();
        Ok((places, outside))
    }

    async fn diagnostics(&self, conn: &Conn, path: &str) -> Result<Vec<Location>, String> {
        let real = self.root.join(path);
        if path.is_empty() || !real.is_file() {
            return Err("give a file in `path` for its diagnostics".into());
        }
        let uri = url::Url::from_file_path(&real).map_err(|()| "the file has no URI")?;
        let report = conn
            .ask(
                "textDocument/diagnostic",
                json!({"textDocument": {"uri": uri.as_str()}}),
            )
            .await?;
        Ok(report["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|d| Location {
                path: path.to_owned(),
                line: d["range"]["start"]["line"].as_u64().unwrap_or(0) as usize + 1,
                text: d["message"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(LINE_MAX)
                    .collect(),
                note: match d["severity"].as_u64() {
                    Some(1) => Some("error".into()),
                    Some(2) => Some("warning".into()),
                    _ => None,
                },
            })
            .collect())
    }
}

#[async_trait]
impl Backend for Lsp {
    fn name(&self) -> &str {
        "language server"
    }

    async fn query(&self, query: Query, name: &str) -> Result<Answer, String> {
        let conn = self.connection().await?;
        // A server that does not report its state is given the time to, then asked anyway.
        let mut status = conn.status.clone();
        let _ = tokio::time::timeout(LOAD_PATIENCE, status.wait_for(|s| s.loaded)).await;
        let partial = status.borrow().partial;
        // Uses across the project would be missing without a word.
        if partial && matches!(query, Query::References | Query::Callers) {
            return Err(PARTIAL.into());
        }
        let (locations, outside) = match query {
            Query::Definitions => {
                let found = self.symbols(&conn, name).await?;
                self.places(&found, None)
            }
            Query::References => {
                let defined = self.symbols(&conn, name).await?;
                let mut found = Vec::new();
                for d in defined.iter().take(TARGETS_MAX) {
                    let Some((uri, position)) = self.name_position(d, name) else {
                        continue;
                    };
                    let uses = conn
                        .ask(
                            "textDocument/references",
                            json!({"textDocument": {"uri": uri}, "position": position,
                                   "context": {"includeDeclaration": true}}),
                        )
                        .await?;
                    found.extend(uses.as_array().cloned().unwrap_or_default());
                }
                self.places(&found, None)
            }
            Query::Callers => self.calls(&conn, name, true).await?,
            Query::Callees => self.calls(&conn, name, false).await?,
            Query::Diagnostics => (self.diagnostics(&conn, name).await?, 0),
        };
        let mut note = "[language server".to_owned();
        if query == Query::Diagnostics {
            note.push_str(
                "; build scripts, macros and `cargo check` are off: run the compiler for the rest",
            );
        }
        if partial {
            note.push_str("; ");
            note.push_str(PARTIAL);
        }
        if outside > 0 {
            note.push_str(&format!("; {outside} results outside the folder left out"));
        }
        note.push(']');
        Ok(Answer {
            locations,
            truncated: false,
            note,
        })
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A server that answers what the tests ask, from a script: enough of the protocol to check the client.
    const FAKE: &str = r#"
import json, sys, os

def read():
    n = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        k, v = line.split(b":", 1)
        if k.lower() == b"content-length":
            n = int(v)
    return json.loads(sys.stdin.buffer.read(n))

def send(m):
    b = json.dumps(m).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b)
    sys.stdout.buffer.flush()

root = None
settings = None
moved = False
while True:
    m = read()
    method, i = m.get("method"), m.get("id")
    if method == "initialize":
        root = m["params"]["rootUri"]
        settings = m["params"]["initializationOptions"]
        send({"jsonrpc": "2.0", "id": i, "result": {"capabilities": {}}})
    elif method == "initialized":
        send({"jsonrpc": "2.0", "id": "cfg", "method": "workspace/configuration", "params": {"items": [{}]}})
        answer = read()
        assert answer["result"] == [settings], answer
        health = "warning" if os.path.exists("partial") else "ok"
        send({"jsonrpc": "2.0", "method": "experimental/serverStatus", "params": {"quiescent": True, "health": health}})
    elif method == "workspace/symbol":
        if not moved:
            moved = True
            send({"jsonrpc": "2.0", "id": i, "error": {"code": -32801, "message": "content modified"}})
            continue
        at = {"start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 1}}
        send({"jsonrpc": "2.0", "id": i, "result": [
            {"name": "total", "location": {"uri": root + "lib.rs", "range": at}},
            {"name": "total_of", "location": {"uri": root + "lib.rs", "range": at}},
            {"name": "total", "location": {"uri": "file:///usr/lib/other.rs", "range": at}},
        ]})
    elif method == "textDocument/references":
        p = m["params"]["position"]
        assert (p["line"], p["character"]) == (1, 7), p
        send({"jsonrpc": "2.0", "id": i, "result": [
            {"uri": root + "lib.rs", "range": {"start": {"line": 1, "character": 7}}},
            {"uri": root + ".env", "range": {"start": {"line": 0, "character": 0}}},
        ]})
    elif method == "textDocument/diagnostic":
        send({"jsonrpc": "2.0", "id": i, "result": {"kind": "full", "items": [
            {"range": {"start": {"line": 1, "character": 0}}, "severity": 1, "message": "type mismatch " + os.environ.get("NEO_TEST_SECRET", "unseen")},
        ]}})
    elif method == "textDocument/prepareCallHierarchy":
        assert m["params"]["position"] == {"line": 1, "character": 7}, m
        send({"jsonrpc": "2.0", "id": i, "result": [{"name": "total", "uri": root + "lib.rs"}]})
    elif method == "callHierarchy/incomingCalls":
        at = {"start": {"line": 2, "character": 0}, "end": {"line": 2, "character": 1}}
        send({"jsonrpc": "2.0", "id": i, "result": [
            {"from": {"name": "sum", "uri": root + "lib.rs"}, "fromRanges": [at]},
            {"from": {"name": "hidden", "uri": root + ".env"}, "fromRanges": [at]},
        ]})
    elif method == "callHierarchy/outgoingCalls":
        at = {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}
        send({"jsonrpc": "2.0", "id": i, "result": [
            {"to": {"name": "add", "uri": root + "lib.rs", "selectionRange": at}},
            {"to": {"name": "push", "uri": "file:///usr/lib/other.rs", "selectionRange": at}},
        ]})
    else:
        send({"jsonrpc": "2.0", "id": i, "result": None})
"#;

    fn python() -> Option<PathBuf> {
        on_path("python3")
    }

    fn fake(root: &Path) -> Option<Lsp> {
        Some(Lsp::new(
            python()?,
            vec!["-I".into(), "-c".into(), FAKE.into()],
            rust_analyzer_settings(),
            &root.canonicalize().unwrap(),
        ))
    }

    #[test]
    fn only_a_warning_about_the_project_makes_it_partial() {
        let status = |health: &str, message: &str| json!({"health": health, "message": message});
        let project = "Failed to read Cargo metadata with dependencies for `/p/Cargo.toml`";
        let std = "Failed to read Cargo metadata with dependencies for sysroot of `/p/Cargo.toml`";
        assert!(!partial(&status("ok", "")));
        assert!(!partial(&status("warning", std)));
        assert!(partial(&status("warning", &format!("{project}\n{std}"))));
        assert!(partial(&status("error", "proc macro server crashed")));
    }

    #[tokio::test]
    async fn the_client_speaks_the_protocol_and_stays_in_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), "// total\npub fn total() {}\n").unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=1\n").unwrap();
        let Some(lsp) = fake(dir.path()) else {
            return;
        };
        // Keys of the person's environment are not handed to the server.
        std::env::set_var("NEO_TEST_SECRET", "sk-leaked");
        let a = lsp.query(Query::Definitions, "total").await.unwrap();
        assert_eq!(a.locations.len(), 1, "{a:?}");
        assert_eq!(
            (a.locations[0].path.as_str(), a.locations[0].line),
            ("lib.rs", 1)
        );
        assert!(a.note.contains("1 results outside"), "{}", a.note);
        let a = lsp.query(Query::References, "total").await.unwrap();
        assert_eq!(a.locations.len(), 1, "{a:?}");
        assert_eq!(a.locations[0].text, "pub fn total() {}");
        let a = lsp.query(Query::Callers, "total").await.unwrap();
        assert_eq!(a.locations.len(), 1, "{a:?}");
        assert_eq!(a.locations[0].note.as_deref(), Some("call, in sum"));
        assert_eq!(a.locations[0].line, 3);
        assert!(a.note.contains("1 results outside"), "{}", a.note);
        let a = lsp.query(Query::Callees, "total").await.unwrap();
        assert_eq!(a.locations.len(), 1, "{a:?}");
        assert_eq!(a.locations[0].note.as_deref(), Some("called by total"));
        assert_eq!(a.locations[0].line, 1);
        let a = lsp.query(Query::Diagnostics, "lib.rs").await.unwrap();
        assert_eq!(a.locations[0].text, "type mismatch unseen");
        assert_eq!(a.locations[0].note.as_deref(), Some("error"));
        assert!(lsp.query(Query::Diagnostics, "").await.is_err());
    }

    #[tokio::test]
    async fn a_server_that_read_part_of_the_project_leaves_references_to_the_index() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), "// total\npub fn total() {}\n").unwrap();
        std::fs::write(dir.path().join("partial"), "").unwrap();
        let Some(lsp) = fake(dir.path()) else {
            return;
        };
        let a = lsp.query(Query::Definitions, "total").await.unwrap();
        assert!(a.note.contains("cargo fetch"), "{}", a.note);
        let e = lsp.query(Query::References, "total").await.unwrap_err();
        assert!(e.contains("could not read the whole project"), "{e}");
    }

    #[tokio::test]
    async fn a_server_that_cannot_run_is_an_error_not_a_hang() {
        let dir = tempfile::tempdir().unwrap();
        let broken = Lsp::new("/bin/false".into(), Vec::new(), json!({}), dir.path());
        let e = broken.query(Query::Definitions, "x").await.unwrap_err();
        assert!(e.contains("stopped"), "{e}");
        assert!(Lsp::rust_analyzer(dir.path()).is_err());
    }
}
