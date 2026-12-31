//! Acceptance, end to end over real sockets and a REAL tool daemon: native
//! PKCE sign-in, WebSocket ticket, `session.create`, `prompt.submit` answered
//! by a fake LLM that asks for `write_file` then `shell_exec`. The server is
//! assembled as `main` does it (`tools.enabled`, `tools.socket`,
//! `connect_tools`, `build_with_tools`) and talks to a separate
//! `neo-toolrunner` process; the cards are approved from a SECOND
//! WebSocket, the connections drop in the middle of the shell call and a new
//! one resumes the session, the result is read back through REST; a second
//! test kills the daemon in the middle of a call. `execute_code` runs a real
//! `python3` script whose tool calls get their own cards (and one interrupted
//! while a card of the script is pending).
//!
//! Linux only (the daemon refuses to run elsewhere: on macOS this file
//! compiles to nothing). `#[ignore]`d: `shell_exec` needs a delegated cgroup
//! v2, so the tests run as root in a privileged container, the daemon as
//! uid 65534 in a cgroup handed over to it the way systemd's `Delegate=yes`
//! does (same setup as `soak_tools.rs`):
//!
//! ```text
//! scripts/linux-test.sh --privileged      # runs them, with the other confinement tests
//! ```
//!
//! The daemon binary is built by the test (same profile, same target
//! directory) unless `NEO_TOOLRUNNER` names one: Cargo only gives
//! `CARGO_BIN_EXE_*` to the tests of the crate that owns the binary
//! (`neo-tools`), and those cannot use the server, which depends on it.
#![cfg(target_os = "linux")]

use std::net::SocketAddr;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use neo_server::{connect_tools, router, serve, AppState};
use neo_store::config::Config;
use neo_store::Store;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

const LOGIN: &str = "alice@example.com";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk-and-some-more-chars";
const REDIRECT: &str = "http://127.0.0.1:53682/callback";
const NOBODY: u32 = 65534;
const NEEDS_CGROUP: &str =
    "shell_exec needs a delegated cgroup: run as root in scripts/linux-test.sh --privileged";
type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ------------------------------------------------------------ real daemon

/// The daemon binary: `NEO_TOOLRUNNER`, or built now with the test's
/// profile into the same target directory.
fn toolrunner() -> PathBuf {
    if let Ok(p) = std::env::var("NEO_TOOLRUNNER") {
        return PathBuf::from(p);
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let mut cmd = Command::new(cargo);
    cmd.args([
        "build",
        "--locked",
        "-q",
        "-p",
        "neo-tools",
        "--bin",
        "neo-toolrunner",
    ]);
    if !cfg!(debug_assertions) {
        cmd.arg("--release");
    }
    let status = cmd.status().expect("run cargo build");
    assert!(status.success(), "cannot build neo-toolrunner");
    // target/<profile>/deps/e2e_tools-<hash> -> target/<profile>/neo-toolrunner
    std::env::current_exe()
        .unwrap()
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .join("neo-toolrunner")
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// A cgroup handed over to `NOBODY` as `Delegate=yes` would; `None` without
/// root or without a writable cgroup v2 hierarchy.
fn delegated_cgroup(tag: &str) -> Option<PathBuf> {
    if !is_root() {
        return None;
    }
    let cg = PathBuf::from(format!(
        "/sys/fs/cgroup/e2e-tools-{tag}-{}",
        std::process::id()
    ));
    std::fs::create_dir(&cg).ok()?;
    for f in [
        "",
        "cgroup.procs",
        "cgroup.subtree_control",
        "cgroup.threads",
    ] {
        let p = if f.is_empty() { cg.clone() } else { cg.join(f) };
        if std::os::unix::fs::chown(&p, Some(NOBODY), Some(NOBODY)).is_err() {
            let _ = std::fs::remove_dir(&cg);
            return None;
        }
    }
    Some(cg)
}

/// The workspace of the default profile in the daemon (`neo_tools::client::profile_workspace_key`).
const PROFILE_WORKSPACE: &str = "p_default";

/// A running `neo-toolrunner`, as uid 65534 in its delegated cgroup.
struct Daemon {
    child: Child,
    cgroup: PathBuf,
    socket: PathBuf,
    workspaces: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Daemon {
    fn start(tag: &str) -> Daemon {
        let cgroup = delegated_cgroup(tag).expect(NEEDS_CGROUP);
        let tmp = tempfile::tempdir().unwrap();
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
        let socket = tmp.path().join("tools.sock");
        let workspaces = tmp.path().join("ws");
        let procs = std::fs::OpenOptions::new()
            .write(true)
            .open(cgroup.join("cgroup.procs"))
            .unwrap();
        let procs_fd = procs.as_raw_fd();
        let mut cmd = Command::new(toolrunner());
        cmd.arg("--socket")
            .arg(&socket)
            .arg("--workspaces")
            .arg(&workspaces)
            .current_dir(tmp.path())
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        // SAFETY: only async-signal-safe system calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                if libc::write(procs_fd, b"0".as_ptr().cast(), 1) != 1
                    || libc::setgroups(0, std::ptr::null()) != 0
                    || libc::setgid(NOBODY) != 0
                    || libc::setuid(NOBODY) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn neo-toolrunner");
        drop(procs);
        Daemon {
            child,
            cgroup,
            socket,
            workspaces,
            _tmp: tmp,
        }
    }

    /// A file of a session's workspace. Since the workspace per profile there is no folder per session: the
    /// sessions of the default profile all work in `p_default`.
    fn file(&self, _stored: &str, name: &str) -> PathBuf {
        self.workspaces.join(PROFILE_WORKSPACE).join(name)
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
        // Everything left in the delegated cgroup (shells of a killed daemon
        // included), then the call and supervisor cgroups, then ours.
        let _ = std::fs::write(self.cgroup.join("cgroup.kill"), "1");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(rd) = std::fs::read_dir(&self.cgroup) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        let _ = std::fs::remove_dir(e.path());
                    }
                }
            }
            if std::fs::remove_dir(&self.cgroup).is_ok() || Instant::now() > deadline {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

// ------------------------------------------------------------ server

struct Srv {
    addr: SocketAddr,
    fake: FakeLlm,
    _dir: tempfile::TempDir,
}

fn tool_call(id: &str, name: &str, args: Value) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: args.to_string(),
    }])
}

fn hello() -> Scripted {
    Scripted::Text(
        ["Hello ", "from ", "the ", "fake ", "model. "]
            .iter()
            .map(|s| s.to_string())
            .collect(),
    )
}

/// The server as `main` assembles it, with `tools.enabled: true` and the
/// daemon's socket.
async fn start_server(script: Vec<Scripted>, daemon: &Daemon) -> Srv {
    let fake = FakeLlm::start(script);
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![LOGIN.into()];
    cfg.tools.enabled = true;
    cfg.tools.socket = daemon.socket.clone();
    let tools = connect_tools(&cfg, dir.path(), Duration::from_secs(10)).await;
    let client = tools.as_ref().expect("tools.enabled gives a client");
    assert!(client.is_available(), "the real daemon is not reachable");
    let state = AppState::build_with_tools(store, Arc::new(cfg), dir.path(), tools);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(async move {
        let _ = serve(listener, app).await;
    });
    Srv {
        addr,
        fake,
        _dir: dir,
    }
}

// ------------------------------------------------------------ HTTP and auth

struct Http {
    status: u16,
    location: Option<String>,
    body: String,
}

/// Minimal HTTP/1.1 client over a raw loopback socket.
async fn http(
    srv: &Srv,
    method: &str,
    path: &str,
    headers: &[(&str, String)],
    body: Option<&Value>,
) -> Http {
    let mut s = TcpStream::connect(srv.addr).await.unwrap();
    let body = body.map(|b| b.to_string());
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = &body {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            b.len()
        ));
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    req.push_str(body.as_deref().unwrap_or(""));
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8(buf).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    let location = head.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.eq_ignore_ascii_case("location")
            .then(|| v.trim().to_owned())
    });
    Http {
        status,
        location,
        body: body.to_owned(),
    }
}

fn query_param(url: &str, key: &str) -> String {
    let q = url.split_once('?').unwrap().1;
    let raw = q
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .unwrap();
    percent_encoding::percent_decode_str(raw)
        .decode_utf8()
        .unwrap()
        .into_owned()
}

/// Native PKCE sign-in (Tailscale identity from a loopback peer): the
/// access token.
async fn sign_in(srv: &Srv) -> String {
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER.as_bytes()));
    let redirect =
        percent_encoding::utf8_percent_encode(REDIRECT, percent_encoding::NON_ALPHANUMERIC);
    let path = format!(
        "/auth/native/authorize?code_challenge={challenge}&code_challenge_method=S256&redirect_uri={redirect}&state=st4te&provider=tailscale"
    );
    let r = http(
        srv,
        "GET",
        &path,
        &[("Tailscale-User-Login", LOGIN.to_owned())],
        None,
    )
    .await;
    assert_eq!(r.status, 302);
    let code = query_param(&r.location.unwrap(), "code");
    let r = http(
        srv,
        "POST",
        "/auth/native/token",
        &[],
        Some(&json!({"code": code, "code_verifier": VERIFIER})),
    )
    .await;
    assert_eq!(r.status, 200);
    let tokens: Value = serde_json::from_str(&r.body).unwrap();
    tokens["access_token"].as_str().unwrap().to_owned()
}

/// A WebSocket from a fresh one-shot ticket; `client.capabilities` sent
/// first, like the app.
async fn connect(srv: &Srv, access: &str) -> Ws {
    let r = http(
        srv,
        "POST",
        "/api/auth/ws-ticket",
        &[("Authorization", format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(r.status, 200);
    let t: Value = serde_json::from_str(&r.body).unwrap();
    let url = format!(
        "ws://{}/api/ws?ticket={}",
        srv.addr,
        t["ticket"].as_str().unwrap()
    );
    let (mut c, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    assert_eq!(next_json(&mut c).await["params"]["type"], "gateway.ready");
    let r = call(
        &mut c,
        9000,
        "client.capabilities",
        json!({"server_requests": true}),
    )
    .await;
    assert_eq!(r["result"]["declines_not_shown"], true);
    c
}

// ------------------------------------------------------------ JSON-RPC

async fn next_json(c: &mut Ws) -> Value {
    loop {
        let m = tokio::time::timeout(Duration::from_secs(20), c.next())
            .await
            .expect("timed out waiting for a frame")
            .expect("connection ended")
            .expect("ws error");
        match m {
            Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("unexpected message {other:?}"),
        }
    }
}

async fn send(c: &mut Ws, id: i64, method: &str, params: Value) {
    let f = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    c.send(Message::text(f.to_string())).await.unwrap();
}

async fn call(c: &mut Ws, id: i64, method: &str, params: Value) -> Value {
    send(c, id, method, params).await;
    loop {
        let f = next_json(c).await;
        if f.get("id") == Some(&json!(id)) {
            return f;
        }
    }
}

async fn read_until(c: &mut Ws, pred: impl Fn(&Value) -> bool) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        let f = next_json(c).await;
        let done = pred(&f);
        out.push(f);
        if done {
            return out;
        }
    }
}

fn is_event(f: &Value, kind: &str) -> bool {
    f["method"] == "event" && f["params"]["type"] == kind
}

fn is_card(f: &Value) -> bool {
    f["method"] == "approval" && f["id"].as_str().is_some_and(|i| i.starts_with("srq-"))
}

fn is_idle(f: &Value) -> bool {
    is_event(f, "session.info") && f["params"]["payload"]["running"] == false
}

fn find(frames: &[Value], pred: impl Fn(&Value) -> bool) -> &Value {
    frames
        .iter()
        .find(|f| pred(f))
        .unwrap_or_else(|| panic!("frame not found in {frames:#?}"))
}

fn completed<'a>(frames: &'a [Value], name: &str) -> &'a Value {
    &find(frames, |f| {
        is_event(f, "tool.complete") && f["params"]["payload"]["name"] == name
    })["params"]["payload"]
}

async fn approve(c: &mut Ws, id: i64, rt: &str, card: &Value) {
    let r = call(
        c,
        id,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

// ------------------------------------------------------------ tests

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real neo-toolrunner with a delegated cgroup: scripts/linux-test.sh --privileged"]
async fn tools_end_to_end_with_a_second_device_a_reconnection_and_rest() {
    let daemon = Daemon::start("chain");
    let srv = start_server(
        vec![
            tool_call(
                "call_write",
                "write_file",
                json!({"path": "notes/a.md", "content": "hello from the file\n"}),
            ),
            tool_call(
                "call_shell",
                "shell_exec",
                json!({"command": "cat notes/a.md && touch .running && sleep 3 && echo done"}),
            ),
            hello(),
        ],
        &daemon,
    )
    .await;
    let access = sign_in(&srv).await;

    // First device: session and prompt, up to the first card.
    let mut a = connect(&srv, &access).await;
    let r = call(
        &mut a,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    send(
        &mut a,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "write a note, then show it"}),
    )
    .await;
    let card = read_until(&mut a, is_card).await.pop().unwrap();
    assert_eq!(card["params"]["pattern_key"], "write_file:notes/a.md");
    assert!(
        !daemon.file(&stored, "notes/a.md").exists(),
        "nothing is written before the answer"
    );

    // Second device: resume returns the pending card; it approves it.
    let mut b = connect(&srv, &access).await;
    let r = call(&mut b, 1, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["open_requests"][0]["id"], card["id"], "{r}");
    let rt_b = r["result"]["session_id"].as_str().unwrap().to_owned();
    assert_eq!(rt_b, rt);
    approve(&mut b, 2, &rt_b, &card).await;

    // The real daemon wrote the file; the model then asks for the shell,
    // whose card reaches the second device live.
    let frames = read_until(&mut b, is_card).await;
    let write = completed(&frames, "write_file");
    assert_eq!(write["tool_id"], "call_write");
    assert_eq!(write["result"]["exit_code"], 0, "{write}");
    assert_eq!(write["result"]["error"], Value::Null);
    assert!(
        write["result"]["output"]
            .as_str()
            .unwrap()
            .contains("20 bytes"),
        "{write}"
    );
    assert_eq!(
        std::fs::read_to_string(daemon.file(&stored, "notes/a.md")).unwrap(),
        "hello from the file\n"
    );
    let card = frames.last().unwrap().clone();
    assert_eq!(
        card["params"]["command"],
        "cat notes/a.md && touch .running && sleep 3 && echo done"
    );
    approve(&mut b, 3, &rt, &card).await;

    // Both connections drop while the shell runs in its call cgroup.
    wait_for("the shell call", || {
        daemon.file(&stored, ".running").exists()
    })
    .await;
    a.close(None).await.unwrap();
    b.close(None).await.unwrap();
    drop((a, b));

    // A new connection resumes the running turn and gets its end.
    let mut c = connect(&srv, &access).await;
    let r = call(&mut c, 1, "session.resume", json!({"session_id": stored})).await;
    assert_eq!(r["result"]["running"], true, "{r}");
    let frames = read_until(&mut c, is_idle).await;
    let shell = completed(&frames, "shell_exec");
    assert_eq!(shell["tool_id"], "call_shell");
    assert_eq!(
        shell["result"],
        json!({
            "output": "hello from the file\ndone",
            "exit_code": 0,
            "error": null,
            "approval": "Command required approval (Run this shell command in the session workspace) and was approved by the user.",
        })
    );
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(mc["params"]["payload"]["status"], "complete");
    assert_eq!(
        mc["params"]["payload"]["text"],
        "Hello from the fake model."
    );
    assert_eq!(srv.fake.requests().len(), 3, "write, shell, answer");

    // REST history: the calls, the tool results, the answer.
    let r = http(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}/messages"),
        &[("Authorization", format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    let rows = body["messages"].as_array().unwrap();
    let roles: Vec<&str> = rows.iter().map(|m| m["role"].as_str().unwrap()).collect();
    assert_eq!(
        roles,
        [
            "user",
            "assistant",
            "tool",
            "assistant",
            "tool",
            "assistant"
        ]
    );
    assert_eq!(rows[1]["tool_calls"][0]["id"], "call_write");
    assert_eq!(rows[2]["tool_call_id"], "call_write");
    assert_eq!(rows[3]["tool_calls"][0]["id"], "call_shell");
    assert_eq!(rows[4]["tool_call_id"], "call_shell");
    let shell_row = rows[4]["content"].as_str().unwrap();
    assert!(
        shell_row.contains("hello from the file") && shell_row.contains("done"),
        "{shell_row}"
    );
    assert_eq!(
        rows[5]["content"].as_str().unwrap().trim_end(),
        "Hello from the fake model."
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real neo-toolrunner with a delegated cgroup: scripts/linux-test.sh --privileged"]
async fn daemon_killed_during_a_call_is_a_tool_error_and_the_turn_ends() {
    let mut daemon = Daemon::start("kill");
    let srv = start_server(
        vec![
            tool_call(
                "call_shell",
                "shell_exec",
                json!({"command": "touch .running && sleep 30"}),
            ),
            hello(),
        ],
        &daemon,
    )
    .await;
    let access = sign_in(&srv).await;
    let mut a = connect(&srv, &access).await;
    let r = call(
        &mut a,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    send(
        &mut a,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "run it"}),
    )
    .await;
    let card = read_until(&mut a, is_card).await.pop().unwrap();
    approve(&mut a, 3, &rt, &card).await;
    wait_for("the shell call", || {
        daemon.file(&stored, ".running").exists()
    })
    .await;

    daemon.kill();
    let frames = read_until(&mut a, is_idle).await;
    let shell = completed(&frames, "shell_exec");
    assert_eq!(shell["result"]["exit_code"], -1, "{shell}");
    let error = shell["result"]["error"].as_str().unwrap();
    assert!(error.contains("lost"), "{error}");
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(mc["params"]["payload"]["status"], "complete");
    assert_eq!(
        mc["params"]["payload"]["text"],
        "Hello from the fake model."
    );
    assert_eq!(srv.fake.requests().len(), 2, "the model saw the tool error");
}

/// `read_file` through the whole chain with the REAL daemon: a 5 000-line file is read in three calls, each at
/// the line the footer of the page before gives. The daemon numbers the lines (`{n}|text`) and ends a page before
/// 64 KiB (1 967 lines here, fewer than the 2 000 a page may hold); the stored tool rows give back every line
/// once, in order, and keep the continuation footer (the core stores `read_file`'s page whole, not cut to the
/// 64 KiB default).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real neo-toolrunner with a delegated cgroup: scripts/linux-test.sh --privileged"]
async fn read_file_over_64_kib_page_by_page_gives_back_every_line() {
    let daemon = Daemon::start("read");
    let srv = start_server(
        vec![
            tool_call("call_read1", "read_file", json!({"path": "big.txt"})),
            tool_call(
                "call_read2",
                "read_file",
                json!({"path": "big.txt", "offset": 1968}),
            ),
            tool_call(
                "call_read3",
                "read_file",
                json!({"path": "big.txt", "offset": 3903}),
            ),
            hello(),
        ],
        &daemon,
    )
    .await;
    let access = sign_in(&srv).await;
    let mut a = connect(&srv, &access).await;
    let r = call(
        &mut a,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // The file, put in the profile's workspace as the daemon's uid would.
    let big: String = (0..5000)
        .map(|i| format!("line {i:06} of the big file.\n"))
        .collect();
    let ws = daemon.workspaces.join(PROFILE_WORKSPACE);
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::set_permissions(&ws, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(ws.join("big.txt"), &big).unwrap();
    for p in [ws.clone(), ws.join("big.txt")] {
        std::os::unix::fs::chown(&p, Some(NOBODY), Some(NOBODY)).unwrap();
    }

    send(
        &mut a,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "read the big file"}),
    )
    .await;
    let frames = read_until(&mut a, is_idle).await;
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(mc["params"]["payload"]["status"], "complete");

    let r = http(
        &srv,
        "GET",
        &format!("/api/sessions/{stored}/messages"),
        &[("Authorization", format!("Bearer {access}"))],
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body: Value = serde_json::from_str(&r.body).unwrap();
    let rows: Vec<String> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(rows.len(), 3);
    let tail = |s: &str| s[s.len().saturating_sub(120)..].to_owned();
    // A page keeps the daemon's footer and is stored whole (over the 64 KiB default).
    let page = |row: usize, next: usize| {
        let footer = format!("[truncated: continue with offset={next}]");
        assert!(
            rows[row].len() > 65_536,
            "page {row} was cut: {} bytes",
            rows[row].len()
        );
        rows[row]
            .strip_suffix(&footer)
            .unwrap_or_else(|| panic!("page {row} keeps its footer: …{}", tail(&rows[row])))
            .to_owned()
    };
    let text = [page(0, 1968), page(1, 3903), rows[2].clone()].concat();
    // The pages are the lines of the file, numbered, each once and in order.
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5000);
    for (k, l) in lines.iter().enumerate() {
        assert_eq!(*l, format!("{}|line {k:06} of the big file.", k + 1));
    }
}

async fn respond(c: &mut Ws, id: i64, rt: &str, card: &Value, choice: &str) {
    let r = call(
        c,
        id,
        "approval.respond",
        json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

/// A session, the prompt sent; returns (runtime id, stored id).
async fn session_and_prompt(c: &mut Ws) -> (String, String) {
    let r = call(
        c,
        1,
        "session.create",
        json!({"cols": 96, "source": "desktop"}),
    )
    .await;
    let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
    let stored = r["result"]["stored_session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "run the script"}),
    )
    .await;
    (rt, stored)
}

/// `execute_code` with the REAL daemon and `python3`: the script's card
/// shows the code; each `write_file` of the script gets its own card,
/// marked `via execute_code`; a denied one raises `ToolError` in Python and
/// the script goes on; `read_file` needs no card; the files are the real
/// workspace's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real neo-toolrunner with a delegated cgroup: scripts/linux-test.sh --privileged"]
async fn execute_code_script_calls_tools_with_a_card_each() {
    let daemon = Daemon::start("code");
    let code = "import neo_tools\n\
                try:\n    neo_tools.write_file('denied.txt', 'no')\n\
                except neo_tools.ToolError as e:\n    print('refused:', e)\n\
                neo_tools.write_file('ok.txt', 'hello from python')\n\
                print('read:', neo_tools.read_file('ok.txt'))\n";
    let srv = start_server(
        vec![
            tool_call("call_code", "execute_code", json!({ "code": code })),
            hello(),
        ],
        &daemon,
    )
    .await;
    let access = sign_in(&srv).await;
    let mut a = connect(&srv, &access).await;
    let (rt, stored) = session_and_prompt(&mut a).await;

    let card = read_until(&mut a, is_card).await.pop().unwrap();
    assert_eq!(card["params"]["pattern_key"], "execute_code");
    // Laid out as written: newlines stay real in the card of a script (`display_code`).
    assert_eq!(card["params"]["command"], code);
    assert_eq!(card["params"]["choices"], json!(["once", "deny"]));
    respond(&mut a, 3, &rt, &card, "once").await;

    let card = read_until(&mut a, is_card).await.pop().unwrap();
    assert_eq!(card["params"]["pattern_key"], "write_file:denied.txt");
    let desc = card["params"]["description"].as_str().unwrap();
    assert!(desc.starts_with("via execute_code: "), "{desc}");
    respond(&mut a, 4, &rt, &card, "deny").await;

    let card = read_until(&mut a, is_card).await.pop().unwrap();
    assert_eq!(card["params"]["pattern_key"], "write_file:ok.txt");
    respond(&mut a, 5, &rt, &card, "once").await;

    let frames = read_until(&mut a, is_idle).await;
    let done = completed(&frames, "execute_code");
    let out = done["result"]["output"].as_str().unwrap_or_default();
    assert!(out.contains("refused: BLOCKED: the user denied"), "{done}");
    // `read_file` numbers its lines (`1|text`).
    assert!(out.contains("1|hello from python"), "{done}");
    assert!(out.contains("[tool calls made by the script: 3]"), "{done}");
    assert_eq!(
        std::fs::read_to_string(daemon.file(&stored, "ok.txt")).unwrap(),
        "hello from python"
    );
    assert!(!daemon.file(&stored, "denied.txt").exists());
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(mc["params"]["payload"]["status"], "complete");
}

/// `session.interrupt` while a card of the script is pending: the card is
/// withdrawn and the REAL script is stopped (it never gets past the call).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "real neo-toolrunner with a delegated cgroup: scripts/linux-test.sh --privileged"]
async fn execute_code_interrupted_during_a_nested_card_kills_the_script() {
    let daemon = Daemon::start("codeint");
    let code = "import neo_tools\n\
                open('.running', 'w').close()\n\
                neo_tools.write_file('never.txt', 'x')\n\
                open('after.txt', 'w').close()\n";
    let srv = start_server(
        vec![
            tool_call("call_code", "execute_code", json!({ "code": code })),
            hello(),
        ],
        &daemon,
    )
    .await;
    let access = sign_in(&srv).await;
    let mut a = connect(&srv, &access).await;
    let (rt, stored) = session_and_prompt(&mut a).await;
    let card = read_until(&mut a, is_card).await.pop().unwrap();
    respond(&mut a, 3, &rt, &card, "once").await;
    let nested = read_until(&mut a, is_card).await.pop().unwrap();
    assert_eq!(nested["params"]["pattern_key"], "write_file:never.txt");
    assert!(daemon.file(&stored, ".running").exists());

    send(&mut a, 4, "session.interrupt", json!({"session_id": rt})).await;
    let frames = read_until(&mut a, is_idle).await;
    let cancel = find(&frames, |f| is_event(f, "request.cancel"));
    assert_eq!(
        cancel["params"]["payload"],
        json!({"id": nested["id"], "method": "approval", "reason": "interrupted"})
    );
    let mc = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(mc["params"]["payload"]["status"], "interrupted");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!daemon.file(&stored, "never.txt").exists());
    assert!(
        !daemon.file(&stored, "after.txt").exists(),
        "the script did not go on"
    );
}
