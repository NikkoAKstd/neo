//! The MCP daemon (`neo-toolrunner --mcp`): stdio servers behind a pipe of
//! bounded JSON messages.
//!
//! Most tests run anywhere on unix with `Confinement::UnconfinedForTests`
//! (no cgroup: the process group alone is stopped). The cgroup cases (memory
//! limit, sub-cgroup files, a grandchild that left the process group) need a
//! privileged Linux container with cgroup v2 delegated to the test process:
//! they are `#[ignore]`d elsewhere and run by
//! `scripts/linux-test.sh --privileged`.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_tools::daemon::mcp::{serve_mcp, Confinement, McpDaemon, McpOptions, MCP_STOP_GRACE};
use neo_tools::mcp_client::{McpClientCaps, McpDaemonClient, McpPolicy};
use neo_tools::wire::{McpLimits, Response, MCP_STDERR_TAIL};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{UnixListener, UnixStream};

fn python() -> String {
    neo_tools::daemon::code::find_python()
        .expect("python3 in /usr/local/bin, /usr/bin or /bin is required by these tests")
        .to_string_lossy()
        .into_owned()
}

fn fake_mcp() -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/contract/fake_mcp.py");
    std::fs::canonicalize(p)
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

const MIB: u64 = 1024 * 1024;

struct Daemon {
    path: PathBuf,
    state: PathBuf,
    dir: tempfile::TempDir,
}

fn options(dir: &Path) -> McpOptions {
    McpOptions::new(dir.join("state"))
}

async fn daemon_with(f: impl FnOnce(&mut McpOptions), confinement: Confinement) -> Daemon {
    let dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
    let path = dir.path().join("m.sock");
    let mut opts = options(dir.path());
    opts.stop_grace = Duration::from_secs(1);
    f(&mut opts);
    let d = McpDaemon::new(opts, confinement).unwrap();
    let state = std::fs::canonicalize(dir.path().join("state")).unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(serve_mcp(listener, Arc::new(d)));
    Daemon { path, state, dir }
}

async fn daemon() -> Daemon {
    daemon_with(|_| {}, Confinement::UnconfinedForTests).await
}

struct Conn {
    rd: BufReader<OwnedReadHalf>,
    wr: OwnedWriteHalf,
}

impl Daemon {
    async fn connect(&self) -> Conn {
        let s = UnixStream::connect(&self.path).await.unwrap();
        let (r, w) = s.into_split();
        Conn {
            rd: BufReader::new(r),
            wr: w,
        }
    }
    /// Connects, retrying while the previous connection is being wound up.
    async fn connect_when_free(&self) -> Conn {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let mut c = self.connect().await;
            c.send(json!({"op": "ping"})).await;
            match c.next().await {
                Some(Response::Pong) => return c,
                Some(Response::Error { code, .. }) if code == "busy_connection" => {}
                other => panic!("unexpected answer {other:?}"),
            }
            assert!(Instant::now() < deadline, "the daemon stayed busy");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    fn home(&self, server: &str) -> PathBuf {
        self.state.join("servers").join(server)
    }
}

/// `McpStarted` for this start, whatever isolation this machine gives.
fn is_started(r: &Response, name: &str, of: u64) -> bool {
    matches!(r, Response::McpStarted { server, seq, .. } if server == name && *seq == of)
}

fn start_req(server: &str, command: &str, args: &[&str], env: &[(&str, &str)]) -> Value {
    json!({
        "op": "mcp_start",
        "server": server,
        "command": command,
        "args": args,
        "env": env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>(),
        "limits": {"memory_max_bytes": 128 * MIB, "tasks_max": 64},
    })
}

impl Conn {
    async fn send(&mut self, v: Value) {
        let mut b = serde_json::to_vec(&v).unwrap();
        b.push(b'\n');
        // The daemon may already have closed the connection (e.g. after refusing a start): the
        // refusal it sent is still readable, so a failed write is not a test failure.
        let _ = self.wr.write_all(&b).await;
    }
    /// Next response, `None` at EOF; fails after `secs`.
    async fn next_within(&mut self, secs: u64) -> Option<Response> {
        let mut line = Vec::new();
        let n = tokio::time::timeout(
            Duration::from_secs(secs),
            self.rd.read_until(b'\n', &mut line),
        )
        .await
        .expect("the daemon answered in time")
        .unwrap_or(0);
        (n > 0).then(|| Response::parse(&line).expect("valid response"))
    }
    async fn next(&mut self) -> Option<Response> {
        self.next_within(10).await
    }
    async fn start(&mut self, req: Value) -> Response {
        self.send(req).await;
        self.next().await.expect("an answer to mcp_start")
    }
    async fn start_ok(&mut self, req: Value) {
        let server = req["server"].as_str().unwrap().to_string();
        let seq = req["seq"].as_u64().unwrap_or(0);
        let started = self.start(req).await;
        assert!(is_started(&started, &server, seq), "{started:?}");
    }
    async fn start_fake(&mut self, server: &str, env: &[(&str, &str)]) {
        let (py, fake) = (python(), fake_mcp());
        self.start_ok(start_req(server, &py, &["-I", &fake, "--stdio"], env))
            .await;
    }
    /// fake_mcp behind a shell that first prints `{"pid": <pid>}` (the same
    /// process: `exec`). Returns the pid.
    async fn start_fake_with_pid(&mut self, server: &str) -> i32 {
        let (py, fake) = (python(), fake_mcp());
        self.start_ok(start_req(
            server,
            "/bin/sh",
            &[
                "-c",
                r#"echo "{\"pid\":$$}"; exec "$0" -I "$1" --stdio"#,
                &py,
                &fake,
            ],
            &[],
        ))
        .await;
        let m = self.message(server).await;
        m["pid"].as_i64().unwrap() as i32
    }
    async fn mcp_send(&mut self, server: &str, message: Value) {
        self.send(json!({"op": "mcp_send", "server": server, "message": message}))
            .await;
    }
    /// The next message of `server` (other servers' messages are skipped).
    async fn message(&mut self, server: &str) -> Value {
        loop {
            match self.next().await {
                Some(Response::McpMessage { server: s, message }) if s == server => return message,
                Some(Response::McpMessage { .. }) => {}
                other => panic!("expected a message of {server}, got {other:?}"),
            }
        }
    }
    async fn rpc(&mut self, server: &str, id: u64, method: &str, params: Value) -> Value {
        self.mcp_send(
            server,
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await;
        let m = self.message(server).await;
        assert_eq!(m["id"], id, "{m}");
        m
    }
    async fn initialize(&mut self, server: &str) {
        let r = self
            .rpc(
                server,
                1,
                "initialize",
                json!({"protocolVersion": "2025-06-18"}),
            )
            .await;
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        self.mcp_send(
            server,
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        )
        .await;
    }
    async fn call_text(&mut self, server: &str, id: u64, tool: &str, args: Value) -> String {
        let r = self
            .rpc(
                server,
                id,
                "tools/call",
                json!({"name": tool, "arguments": args}),
            )
            .await;
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"))
            .to_string()
    }
    /// Waits for the `McpExited` of `server`, skipping its messages.
    async fn exited(&mut self, server: &str) -> (Option<i32>, Option<i32>, String, u64) {
        loop {
            match self.next().await {
                Some(Response::McpExited {
                    server: s,
                    code,
                    signal,
                    stderr_tail,
                    dropped_lines,
                }) if s == server => return (code, signal, stderr_tail, dropped_lines),
                Some(Response::McpMessage { .. }) => {}
                other => panic!("expected the exit of {server}, got {other:?}"),
            }
        }
    }
    async fn stop(&mut self, server: &str) -> (Option<i32>, Option<i32>, String, u64) {
        self.send(json!({"op": "mcp_stop", "server": server})).await;
        self.exited(server).await
    }
    async fn ping(&mut self) {
        self.send(json!({"op": "ping"})).await;
        loop {
            match self.next().await {
                Some(Response::Pong) => return,
                Some(Response::McpMessage { .. }) => {}
                other => panic!("expected pong, got {other:?}"),
            }
        }
    }
}

/// The refusal of a start sent without `seq` (0).
fn error(server: &str, code: &str) -> Response {
    error_of(server, code, "start")
}

fn error_of(server: &str, code: &str, request: &str) -> Response {
    Response::McpError {
        server: server.into(),
        code: code.into(),
        request: request.into(),
        seq: 0,
    }
}

/// The pid no longer exists: exited AND reaped (a zombie still exists).
fn reaped(pid: i32) -> bool {
    // SAFETY: plain syscall, signal 0 only checks for existence.
    let r = unsafe { libc::kill(pid, 0) };
    r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Gone, or a zombie (a grandchild is reaped by init, not by the daemon).
fn dead(pid: i32) -> bool {
    if reaped(pid) {
        return true;
    }
    if cfg!(target_os = "linux") {
        let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return true;
        };
        return s
            .rsplit_once(')')
            .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'));
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    stat.trim().is_empty() || stat.trim_start().starts_with('Z')
}

async fn eventually(what: &str, secs: u64, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---------------------------------------------------------------- basics

#[test]
fn defaults_are_the_spec_values() {
    let o = McpOptions::new("/var/lib/neo-mcp");
    assert_eq!(o.max_live, 2);
    assert!(!o.allow_launchers);
    assert_eq!(o.stop_grace, MCP_STOP_GRACE);
    assert_eq!(MCP_STOP_GRACE, Duration::from_secs(5));
}

#[tokio::test]
async fn echo_round_trip() {
    let d = daemon().await;
    let mut c = d.connect().await;
    c.ping().await;
    c.start_fake("echo", &[]).await;
    c.initialize("echo").await;
    assert_eq!(
        c.call_text("echo", 2, "echo", json!({"text": "héllo"}))
            .await,
        "héllo"
    );
    let (_, _, _, dropped) = c.stop("echo").await;
    assert_eq!(dropped, 0);
}

#[tokio::test]
async fn the_environment_is_exactly_the_whitelist_and_the_declared_variables() {
    let d = daemon().await;
    let mut c = d.connect().await;
    c.start_fake("envy", &[("API_TOKEN", "t0k"), ("_X1", "a=b c")])
        .await;
    c.initialize("envy").await;
    let text = c.call_text("envy", 2, "env", json!({})).await;
    let mut got: BTreeMap<String, String> = text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    if cfg!(target_os = "macos") {
        // Added by the macOS interpreter itself (CoreFoundation, locale
        // coercion), not passed by the daemon.
        got.remove("__CF_USER_TEXT_ENCODING");
        got.remove("LC_CTYPE");
    }
    let home = d.home("envy").to_string_lossy().into_owned();
    let tmp = format!("{home}/tmp");
    let want: BTreeMap<String, String> = [
        ("API_TOKEN", "t0k"),
        ("HOME", home.as_str()),
        ("LANG", "C.UTF-8"),
        ("PATH", "/usr/local/bin:/usr/bin:/bin"),
        ("TMPDIR", tmp.as_str()),
        ("_X1", "a=b c"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(got, want);
    c.stop("envy").await;
}

#[tokio::test]
async fn home_and_cwd_are_the_servers_own_0700_directory() {
    use std::os::unix::fs::PermissionsExt;
    let d = daemon().await;
    let mut c = d.connect().await;
    c.start_ok(start_req(
        "dirs",
        "/bin/sh",
        &[
            "-c",
            r#"echo "{\"cwd\":\"$(pwd -P)\",\"home\":\"$HOME\"}"; sleep 1000"#,
        ],
        &[],
    ))
    .await;
    let m = c.message("dirs").await;
    let home = d.home("dirs");
    assert_eq!(m["cwd"], home.to_string_lossy().as_ref());
    assert_eq!(m["home"], home.to_string_lossy().as_ref());
    let mode = std::fs::metadata(&home).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    let servers = std::fs::metadata(d.state.join("servers")).unwrap();
    assert_eq!(
        servers.permissions().mode() & 0o077,
        0,
        "servers/ is private"
    );
    c.stop("dirs").await;
}

#[tokio::test]
async fn at_most_max_live_servers_and_names_are_unique() {
    let d = daemon().await;
    let mut c = d.connect().await;
    c.start_fake("a", &[]).await;
    let (py, fake) = (python(), fake_mcp());
    assert_eq!(
        c.start(start_req("a", &py, &["-I", &fake, "--stdio"], &[]))
            .await,
        error("a", "mcp_exists")
    );
    c.start_fake("b", &[]).await;
    assert_eq!(
        c.start(start_req("c", &py, &["-I", &fake, "--stdio"], &[]))
            .await,
        error("c", "mcp_limit")
    );
    // Once one is gone, its slot and its name are free again.
    c.stop("a").await;
    c.start_fake("c", &[]).await;
    assert_eq!(
        c.start(start_req("a", &py, &["-I", &fake, "--stdio"], &[]))
            .await,
        error("a", "mcp_limit")
    );
    c.stop("b").await;
    c.start_fake("a", &[]).await;
}

#[tokio::test]
async fn max_live_is_configurable() {
    let d = daemon_with(|o| o.max_live = 1, Confinement::UnconfinedForTests).await;
    let mut c = d.connect().await;
    c.start_fake("a", &[]).await;
    let (py, fake) = (python(), fake_mcp());
    assert_eq!(
        c.start(start_req("b", &py, &["-I", &fake, "--stdio"], &[]))
            .await,
        error("b", "mcp_limit")
    );
}

/// The one launch Neo pins itself (`npx -y @drawio/mcp@<version>`) passes without `--allow-launchers`;
/// any other package, version or extra argument of the same launcher stays refused.
#[tokio::test]
async fn the_pinned_builtin_launch_is_the_only_launcher_accepted() {
    use std::os::unix::fs::PermissionsExt;
    let d = daemon().await;
    let mut c = d.connect().await;
    let npx = d.dir.path().join("npx");
    std::fs::write(&npx, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
    let npx = npx.to_str().unwrap();
    let pinned = neo_core::mcp_builtin::package_for_server("drawio")
        .unwrap()
        .default_args();
    let pinned: Vec<&str> = pinned.iter().map(String::as_str).collect();
    for args in [
        &["-y", "@drawio/mcp@latest"][..],
        &["-y", "@drawio/mcp@1.15.1", "--extra"],
        &["-y", "other-package"],
    ] {
        assert_eq!(
            c.start(start_req("m", npx, args, &[])).await,
            error("m", "mcp_launcher_refused"),
            "{args:?}"
        );
    }
    // Last: the accepted launch exits at once, and its exit event could be read in place of a later reply.
    let ok = c.start(start_req("l", npx, &pinned, &[])).await;
    assert_ne!(ok, error("l", "mcp_launcher_refused"));
}

#[tokio::test]
async fn commands_must_be_absolute_executables_and_not_launchers() {
    use std::os::unix::fs::PermissionsExt;
    let d = daemon().await;
    let mut c = d.connect().await;
    assert_eq!(
        c.start(start_req("r", "python3", &[], &[])).await,
        error("r", "mcp_not_absolute")
    );
    assert_eq!(
        c.start(start_req("r", "./bin/server", &[], &[])).await,
        error("r", "mcp_not_absolute")
    );
    for l in ["npx", "uvx", "pipx", "bunx", "pnpm", "pnpx"] {
        assert_eq!(
            c.start(start_req("l", &format!("/usr/bin/{l}"), &[], &[]))
                .await,
            error("l", "mcp_launcher_refused"),
            "{l}"
        );
    }
    // A launcher behind symlinks of other names is still a launcher, by
    // the name of any link of the chain (a real `/usr/bin/npx` points to
    // `.../npm/bin/npx-cli.js`) or of the final file.
    let dir = d.dir.path();
    let real = dir.join("npx-cli.js");
    std::fs::write(&real, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("npx-cli.js", dir.join("npx")).unwrap();
    let alias = dir.join("server");
    std::os::unix::fs::symlink(dir.join("npx"), &alias).unwrap();
    assert_eq!(
        c.start(start_req("l", alias.to_str().unwrap(), &[], &[]))
            .await,
        error("l", "mcp_launcher_refused")
    );
    let uvx = dir.join("uvx");
    std::fs::write(&uvx, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&uvx, std::fs::Permissions::from_mode(0o755)).unwrap();
    let alias2 = dir.join("server2");
    std::os::unix::fs::symlink(&uvx, &alias2).unwrap();
    assert_eq!(
        c.start(start_req("l", alias2.to_str().unwrap(), &[], &[]))
            .await,
        error("l", "mcp_launcher_refused")
    );
    // Through `env`: the launcher is an argument.
    for args in [
        &["npx", "-y", "pkg"][..],
        &["FOO=1", "uvx", "pkg"],
        &["-i", "/usr/local/bin/pnpm", "dlx"],
        &["-S", "bunx pkg"],
    ] {
        assert_eq!(
            c.start(start_req("l", "/usr/bin/env", args, &[])).await,
            error("l", "mcp_launcher_refused"),
            "{args:?}"
        );
    }
    // Not executable: missing, a directory, a file without the x bit.
    let plain = dir.join("plain");
    std::fs::write(&plain, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
    for p in [
        "/nonexistent/server".to_string(),
        dir.to_string_lossy().into_owned(),
        plain.to_string_lossy().into_owned(),
    ] {
        assert_eq!(
            c.start(start_req("x", &p, &[], &[])).await,
            error("x", "mcp_not_executable"),
            "{p}"
        );
    }
    // Executable but its interpreter is missing: the exec fails.
    let junk = dir.join("junk");
    std::fs::write(&junk, "#!/nonexistent/interpreter\n").unwrap();
    std::fs::set_permissions(&junk, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        c.start(start_req("j", junk.to_str().unwrap(), &[], &[]))
            .await,
        error("j", "mcp_spawn_failed")
    );
    // Nothing of the above counts as live.
    c.start_fake("a", &[]).await;
    c.start_fake("b", &[]).await;
}

#[tokio::test]
async fn launchers_are_allowed_with_the_flag() {
    use std::os::unix::fs::PermissionsExt;
    let d = daemon_with(
        |o| o.allow_launchers = true,
        Confinement::UnconfinedForTests,
    )
    .await;
    let mut c = d.connect().await;
    let npx = d.dir.path().join("npx");
    std::fs::write(&npx, "#!/bin/sh\necho '{\"hi\":1}'\nsleep 1000\n").unwrap();
    std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
    c.start_ok(start_req("l", npx.to_str().unwrap(), &[], &[]))
        .await;
    assert_eq!(c.message("l").await, json!({"hi": 1}));
    c.stop("l").await;
}

#[tokio::test]
async fn bad_names_variables_arguments_and_limits_are_refused() {
    let d = daemon().await;
    let mut c = d.connect().await;
    for name in ["", "Bad", "../x", "a/b", "-a", &"a".repeat(33)] {
        assert_eq!(
            c.start(start_req(name, "/bin/sh", &[], &[])).await,
            error(name, "mcp_bad_request"),
            "{name:?}"
        );
    }
    for var in [
        "lower",
        "A-B",
        "1A",
        "PATH",
        "HOME",
        "LANG",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        &"A".repeat(65),
    ] {
        assert_eq!(
            c.start(start_req("e", "/bin/sh", &[], &[(var, "x")])).await,
            error("e", "mcp_bad_request"),
            "{var}"
        );
    }
    assert_eq!(
        c.start(start_req("e", "/bin/sh", &[], &[("A", "x\0y")]))
            .await,
        error("e", "mcp_bad_request")
    );
    assert_eq!(
        c.start(start_req("e", "/bin/sh", &["a\0b"], &[])).await,
        error("e", "mcp_bad_request")
    );
    for (mem, tasks) in [
        (0u64, 64u32),
        (1024 * MIB, 64),
        (128 * MIB, 0),
        (128 * MIB, 100_000),
    ] {
        let mut r = start_req("e", "/bin/sh", &[], &[]);
        r["limits"] = json!({"memory_max_bytes": mem, "tasks_max": tasks});
        assert_eq!(c.start(r).await, error("e", "mcp_bad_request"));
    }
    c.ping().await;
}

#[tokio::test]
async fn unknown_servers_are_reported() {
    let d = daemon().await;
    let mut c = d.connect().await;
    c.mcp_send("nope", json!({})).await;
    assert_eq!(
        c.next().await,
        Some(error_of("nope", "mcp_unknown", "send"))
    );
    c.send(json!({"op": "mcp_stop", "server": "nope"})).await;
    assert_eq!(
        c.next().await,
        Some(error_of("nope", "mcp_unknown", "stop"))
    );
}

#[tokio::test]
async fn the_answers_to_a_start_carry_its_seq() {
    let d = daemon().await;
    let mut c = d.connect().await;
    let mut r = start_req("seq", "/bin/cat", &[], &[]);
    r["seq"] = json!(7);
    c.start_ok(r.clone()).await;
    r["seq"] = json!(8);
    assert_eq!(
        c.start(r).await,
        Response::McpError {
            server: "seq".into(),
            code: "mcp_exists".into(),
            request: "start".into(),
            seq: 8,
        }
    );
    c.stop("seq").await;
}

#[tokio::test]
async fn without_a_cgroup_nothing_is_started() {
    let d = daemon_with(|_| {}, Confinement::None).await;
    let mut c = d.connect().await;
    let marker = d.dir.path().join("ran");
    let script = format!("touch '{}'; sleep 1000", marker.display());
    assert_eq!(
        c.start(start_req("x", "/bin/sh", &["-c", &script], &[]))
            .await,
        error("x", "mcp_cgroup_failed")
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!marker.exists(), "the server ran unconfined");
    c.ping().await;
}

// ------------------------------------------------------- stdout and stderr

#[tokio::test]
async fn an_oversized_answer_is_dropped_and_the_server_goes_on() {
    let d = daemon().await;
    let mut c = d.connect().await;
    c.start_fake("big", &[]).await;
    c.initialize("big").await;
    c.mcp_send(
        "big",
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
               "params": {"name": "big", "arguments": {"bytes": 2_000_000}}}),
    )
    .await;
    // The server answers in order: the echo comes after the dropped line.
    assert_eq!(
        c.call_text("big", 3, "echo", json!({"text": "still here"}))
            .await,
        "still here"
    );
    // Just under the limit passes.
    let text = c
        .call_text("big", 4, "big", json!({"bytes": 900_000}))
        .await;
    assert_eq!(text.len(), 900_000);
    let (_, _, _, dropped) = c.stop("big").await;
    assert_eq!(dropped, 1);
}

#[tokio::test]
async fn non_utf8_garbage_and_giant_lines_are_dropped_and_counted() {
    let d = daemon().await;
    let mut c = d.connect().await;
    let script = r#"printf '\377\376\n'; printf 'not json\n'; printf '\n';
        head -c 2000000 /dev/zero | tr '\000' x; printf '\n';
        echo '{"ok":1}'; head -c 3000000 /dev/zero | tr '\000' y; exit 0"#;
    c.start_ok(start_req("g", "/bin/sh", &["-c", script], &[]))
        .await;
    assert_eq!(c.message("g").await, json!({"ok": 1}));
    // A line that never ends does not grow the daemon without bound, and
    // counts as dropped once the pipe ends.
    let (code, _, _, dropped) = c.exited("g").await;
    assert_eq!(code, Some(0));
    assert_eq!(dropped, 4, "non-UTF-8, not JSON, giant, unterminated giant");
}

#[tokio::test]
async fn stderr_keeps_only_its_last_bytes() {
    let d = daemon().await;
    let mut c = d.connect().await;
    let script = r#"head -c 100000 /dev/zero | tr '\000' e >&2; printf 'END' >&2; exit 3"#;
    c.start_ok(start_req("err", "/bin/sh", &["-c", script], &[]))
        .await;
    let (code, signal, tail, _) = c.exited("err").await;
    assert_eq!((code, signal), (Some(3), None));
    assert!(tail.len() <= MCP_STDERR_TAIL, "{}", tail.len());
    assert!(tail.len() >= MCP_STDERR_TAIL - 4, "{}", tail.len());
    assert!(tail.ends_with("eEND"), "{}", &tail[tail.len() - 10..]);
    // Its name and slot are free again.
    c.start_fake("err", &[]).await;
}

#[tokio::test]
async fn stdin_is_the_pipe_and_messages_reach_it_as_lines() {
    let d = daemon().await;
    let mut c = d.connect().await;
    // `cat` echoes every line it reads: what the daemon writes is exactly
    // one compact JSON line per message.
    c.start_ok(start_req("cat", "/bin/cat", &[], &[])).await;
    let msgs = [json!({"a": [1, 2, {"b": "é\n"}]}), json!([1]), json!("s")];
    for m in &msgs {
        c.mcp_send("cat", m.clone()).await;
        assert_eq!(&c.message("cat").await, m);
    }
    c.stop("cat").await;
}

// ------------------------------------------------------------- stopping

#[tokio::test]
async fn stop_ends_the_process_and_reaps_it() {
    let d = daemon().await;
    let mut c = d.connect().await;
    let pid = c.start_fake_with_pid("s").await;
    c.initialize("s").await;
    assert!(!reaped(pid));
    let (_, signal, _, _) = c.stop("s").await;
    assert_eq!(signal, Some(libc::SIGTERM));
    assert!(reaped(pid), "the server is gone and was reaped (no zombie)");
}

#[tokio::test]
async fn a_server_ignoring_sigterm_is_killed_after_the_grace() {
    let d = daemon().await; // grace: 1 s in these tests
    let mut c = d.connect().await;
    let script =
        r#"trap '' TERM; sleep 1000 & echo "{\"pid\":$$,\"child\":$!}"; while :; do sleep 1; done"#;
    c.start_ok(start_req("stubborn", "/bin/sh", &["-c", script], &[]))
        .await;
    let m = c.message("stubborn").await;
    let (pid, child) = (
        m["pid"].as_i64().unwrap() as i32,
        m["child"].as_i64().unwrap() as i32,
    );
    let t = Instant::now();
    let (_, signal, _, _) = c.stop("stubborn").await;
    let took = t.elapsed();
    assert_eq!(signal, Some(libc::SIGKILL));
    assert!(took >= Duration::from_millis(900), "{took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(reaped(pid));
    eventually("the background child is killed too", 5, || dead(child)).await;
}

#[tokio::test]
async fn closing_the_connection_stops_every_server() {
    let d = daemon().await;
    let mut c = d.connect().await;
    let a = c.start_fake_with_pid("a").await;
    let b = c.start_fake_with_pid("b").await;
    drop(c);
    eventually("both servers are stopped and reaped", 10, || {
        reaped(a) && reaped(b)
    })
    .await;
    // A new connection gets the slots back, once the daemon finished
    // stopping them (until then it answers `busy_connection`).
    let mut c = d.connect_when_free().await;
    c.start_fake("a", &[]).await;
    c.start_fake("b", &[]).await;
}

#[tokio::test]
async fn a_crashed_server_is_reported_and_its_name_freed() {
    let d = daemon().await;
    let mut c = d.connect().await;
    let pid = c.start_fake_with_pid("crash").await;
    // SAFETY: signals our own child.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let (code, signal, _, _) = c.exited("crash").await;
    assert_eq!((code, signal), (None, Some(libc::SIGKILL)));
    assert!(reaped(pid));
    c.start_fake("crash", &[]).await;
}

// ---------------------------------------------------------------- client

fn client_caps() -> McpClientCaps {
    McpClientCaps {
        backoff_min: Duration::from_millis(20),
        backoff_max: Duration::from_millis(100),
        ..McpClientCaps::default()
    }
}

fn limits() -> McpLimits {
    McpLimits {
        memory_max_bytes: 128 * MIB,
        tasks_max: 64,
    }
}

#[tokio::test]
async fn the_client_starts_talks_to_and_stops_a_server() {
    let d = daemon().await;
    let client = McpDaemonClient::connect_with(&d.path, client_caps());
    assert!(client.wait_ready(Duration::from_secs(5)).await);
    let h = client
        .start(
            "cli",
            &python(),
            &["-I".into(), fake_mcp(), "--stdio".into()],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .unwrap();
    h.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                  "params": {"protocolVersion": "2025-06-18"}}))
        .unwrap();
    let r = tokio::time::timeout(Duration::from_secs(10), h.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r["id"], 1);
    assert!(h.exited().is_none());
    // A second start of the same name is refused by the client itself.
    let again = client
        .start(
            "cli",
            "/bin/cat",
            &[],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await;
    assert_eq!(again.err().as_deref(), Some("mcp_exists"));
    let info = h.stop().await.expect("the exit is reported");
    assert_eq!(info.signal, Some(libc::SIGTERM));
    assert!(!info.lost);
    assert_eq!(h.recv().await, None);
    assert!(h.exited().is_some());
}

#[tokio::test]
async fn the_client_reports_the_daemons_refusals() {
    let d = daemon().await;
    let client = McpDaemonClient::connect_with(&d.path, client_caps());
    assert!(client.wait_ready(Duration::from_secs(5)).await);
    let e = client
        .start(
            "r",
            "python3",
            &[],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .err();
    assert_eq!(e.as_deref(), Some("mcp_not_absolute"));
    let e = client
        .start(
            "n",
            "/usr/bin/npx",
            &[],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .err();
    assert_eq!(e.as_deref(), Some("mcp_launcher_refused"));
}

#[tokio::test]
async fn the_client_sees_a_server_exit_by_itself() {
    let d = daemon().await;
    let client = McpDaemonClient::connect_with(&d.path, client_caps());
    assert!(client.wait_ready(Duration::from_secs(5)).await);
    let h = client
        .start(
            "x",
            "/bin/sh",
            &[
                "-c".into(),
                "echo '{\"a\":1}'; echo oops >&2; exit 7".into(),
            ],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .unwrap();
    assert_eq!(h.recv().await, Some(json!({"a": 1})));
    assert_eq!(h.recv().await, None);
    let info = h.exited().unwrap();
    assert_eq!((info.code, info.signal), (Some(7), None));
    assert_eq!(info.stderr_tail, "oops\n");
}

#[tokio::test]
async fn the_client_fails_fast_without_a_daemon_then_reconnects() {
    let dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
    let path = dir.path().join("late.sock");
    let client = McpDaemonClient::connect_with(&path, client_caps());
    let e = client
        .start(
            "a",
            "/bin/cat",
            &[],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .err()
        .unwrap();
    assert_eq!(e, "unavailable");
    // The daemon comes up later: the client's backoff finds it.
    let d = McpDaemon::new(
        McpOptions::new(dir.path().join("state")),
        Confinement::UnconfinedForTests,
    )
    .unwrap();
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(serve_mcp(listener, Arc::new(d)));
    assert!(client.wait_ready(Duration::from_secs(5)).await);
    let h = client
        .start(
            "a",
            "/bin/cat",
            &[],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .unwrap();
    h.send(json!({"k": 1})).unwrap();
    assert_eq!(h.recv().await, Some(json!({"k": 1})));
}

#[tokio::test]
async fn dropping_a_handle_stops_its_server() {
    let d = daemon().await;
    let client = McpDaemonClient::connect_with(&d.path, client_caps());
    assert!(client.wait_ready(Duration::from_secs(5)).await);
    let h = client
        .start(
            "d",
            "/bin/sh",
            &[
                "-c".into(),
                r#"echo "{\"pid\":$$}"; exec sleep 1000"#.into(),
            ],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .unwrap();
    let pid = h.recv().await.unwrap()["pid"].as_i64().unwrap() as i32;
    drop(h);
    eventually("the dropped handle's server is stopped", 10, || reaped(pid)).await;
}

#[tokio::test]
async fn the_client_refuses_an_oversized_message() {
    let d = daemon().await;
    let client = McpDaemonClient::connect_with(&d.path, client_caps());
    assert!(client.wait_ready(Duration::from_secs(5)).await);
    let h = client
        .start(
            "big",
            "/bin/cat",
            &[],
            &BTreeMap::new(),
            limits(),
            &McpPolicy::default(),
        )
        .await
        .unwrap();
    let big = Value::String("x".repeat(neo_tools::wire::MCP_MAX_MESSAGE_BYTES));
    assert!(h.send(big).is_err());
    h.send(json!(1)).unwrap();
    assert_eq!(h.recv().await, Some(json!(1)));
}

// ------------------------------------------------------- neo-toolprobe

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toolprobe_plays_initialize_and_calls() {
    let d = daemon().await;
    let run = d.dir.path().join("run.json");
    std::fs::write(
        &run,
        serde_json::to_vec(&json!({
            "start": {
                "server": "probe",
                "command": python(),
                "args": ["-I", fake_mcp(), "--stdio"],
                "env": {"PROBE_SECRET": "abc"},
                "limits": {"memory_max_bytes": 128 * MIB, "tasks_max": 64},
            },
            "calls": [
                {"tool": "echo", "args": {"text": "hi"}},
                {"tool": "env", "args": {}},
            ],
            "hold_s": 0,
        }))
        .unwrap(),
    )
    .unwrap();
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_neo-toolprobe"))
        .arg("--mcp-socket")
        .arg(&d.path)
        .arg("--mcp-run")
        .arg(&run)
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(lines[0]["isolation"].is_string(), "{stdout}");
    let lines = &lines[1..];
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[0]["tool"], "echo");
    assert_eq!(lines[0]["result"]["content"][0]["text"], "hi");
    assert_eq!(lines[1]["tool"], "env");
    let env = lines[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(env.contains("PROBE_SECRET=abc"), "{env}");
    assert_eq!(lines[2]["exited"]["signal"], libc::SIGTERM);
}

/// `also` (criterion 21 of `verify-isolation.sh`): two servers take the two
/// places on the probe's single connection, the third start is refused
/// `mcp_limit`, and the two are stopped before the probe exits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn toolprobe_also_takes_places_and_the_third_start_is_refused() {
    let d = daemon().await;
    let run = d.dir.path().join("run.json");
    let start = |name: &str| {
        json!({
            "server": name,
            "command": python(),
            "args": ["-I", fake_mcp(), "--stdio"],
            "limits": {"memory_max_bytes": 64 * MIB, "tasks_max": 16},
        })
    };
    std::fs::write(
        &run,
        serde_json::to_vec(&json!({
            "also": [start("a"), start("b")],
            "start": start("c"),
            "calls": [{"tool": "echo", "args": {"text": "never"}}],
        }))
        .unwrap(),
    )
    .unwrap();
    let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_neo-toolprobe"))
        .arg("--mcp-socket")
        .arg(&d.path)
        .arg("--mcp-run")
        .arg(&run)
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    let lines: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines,
        vec![
            json!({"also": "a", "started": true}),
            json!({"also": "b", "started": true}),
            json!({"error": "mcp_limit"}),
        ],
        "{stdout}"
    );
    // Both places are free again: a new connection (once the probe's one is
    // gone: `busy_connection` until then) starts two servers.
    let deadline = Instant::now() + Duration::from_secs(10);
    let (py, fake) = (python(), fake_mcp());
    loop {
        let mut c = d.connect().await;
        let r = c
            .start(start_req("a", &py, &["-I", &fake, "--stdio"], &[]))
            .await;
        if is_started(&r, "a", 0) {
            c.start_ok(start_req("b", &py, &["-I", &fake, "--stdio"], &[]))
                .await;
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the probe's servers outlived it: {r:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[test]
fn toolprobe_mcp_usage_errors() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_neo-toolprobe"))
        .args([
            "--mcp-socket",
            "/nonexistent/m.sock",
            "--mcp-run",
            "/nonexistent/run.json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot read"));
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_neo-toolprobe"))
        .args(["--mcp-socket", "/nonexistent/m.sock"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

// ------------------------------------------------- cgroups (privileged)

/// Linux, no cgroup needed: what the child is given between fork and exec.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_child_has_no_extra_descriptor_no_core_no_new_privs_and_its_own_session() {
    // A descriptor without close-on-exec in the daemon must not cross exec.
    // SAFETY: plain syscall; the copy is closed below.
    let leak = unsafe { libc::dup(2) };
    assert!(leak > 2);
    let d = daemon().await;
    let mut c = d.connect().await;
    let script = r#"
import json, os, resource
fds = []
for fd in range(3, 1024):
    try:
        os.fstat(fd)
        fds.append([fd, os.readlink("/proc/self/fd/%d" % fd)])
    except OSError:
        pass
nnp = [l.split()[1] for l in open("/proc/self/status") if l.startswith("NoNewPrivs:")][0]
print(json.dumps({"fds": fds, "core": list(resource.getrlimit(resource.RLIMIT_CORE)),
                  "nnp": nnp, "sid": os.getsid(0), "pid": os.getpid()}), flush=True)
import time; time.sleep(1000)
"#;
    let py = python();
    c.start_ok(start_req("child", &py, &["-I", "-c", script], &[]))
        .await;
    let m = c.message("child").await;
    // SAFETY: closes our own copy.
    unsafe { libc::close(leak) };
    // Under an emulator (Rosetta on a non-x86 host), the emulator keeps its
    // own descriptors on itself and on the emulated binary: they are the
    // only ones tolerated, and the daemon's leaked one is never there.
    let fds = m["fds"].as_array().unwrap();
    let emulated = fds
        .iter()
        .any(|f| f[1].as_str().unwrap().starts_with("/run/rosetta/"));
    assert!(
        fds.iter().all(|f| f[0] != leak),
        "the leak crossed exec: {m}"
    );
    for f in fds {
        let target = f[1].as_str().unwrap();
        let emulator_own = target.starts_with("/run/rosetta/")
            || target.starts_with("/usr/bin/python3")
            || target.starts_with("/usr/local/bin/python3");
        assert!(emulated && emulator_own, "inherited descriptor {f}: {m}");
    }
    assert_eq!(m["core"], json!([0, 0]), "{m}");
    assert_eq!(m["nnp"], "1", "{m}");
    assert_eq!(m["sid"], m["pid"], "{m}");
    c.stop("child").await;
}

#[cfg(target_os = "linux")]
mod privileged {
    use std::path::Path;
    use std::sync::OnceLock;

    use neo_tools::daemon::cgroup::{Delegation, CGROUP_MOUNT};

    use super::*;

    /// The test process plays the daemon: it moves into a cgroup of its own
    /// (prepared by `scripts/linux-test.sh --privileged`), then into its
    /// `supervisor` child, once for the whole binary.
    fn delegation() -> Delegation {
        static D: OnceLock<Delegation> = OnceLock::new();
        D.get_or_init(|| {
            let me = Path::new(CGROUP_MOUNT).join(format!("neo-mcp-test-{}", std::process::id()));
            std::fs::create_dir_all(&me).unwrap();
            std::fs::write(me.join("cgroup.procs"), std::process::id().to_string()).unwrap();
            Delegation::setup_own().expect("cgroup v2 delegation")
        })
        .clone()
    }

    async fn confined() -> Daemon {
        daemon_with(|_| {}, Confinement::Cgroups(delegation())).await
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap().trim().to_string()
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn each_server_runs_in_its_own_limited_sub_cgroup() {
        let d = confined().await;
        let mut c = d.connect().await;
        let mut r = start_req(
            "cg",
            "/bin/sh",
            &[
                "-c",
                r#"read -r cg </proc/self/cgroup; echo "{\"cg\":\"$cg\"}"; sleep 1000"#,
            ],
            &[],
        );
        r["limits"] = json!({"memory_max_bytes": 64 * MIB, "tasks_max": 32});
        c.start_ok(r).await;
        let m = c.message("cg").await;
        assert!(m["cg"].as_str().unwrap().ends_with("/mcp-cg"), "{m}");
        let cg = delegation().base().join("mcp-cg");
        assert_eq!(read(&cg.join("memory.max")), (64 * MIB).to_string());
        if cg.join("memory.swap.max").exists() {
            assert_eq!(read(&cg.join("memory.swap.max")), "0");
        }
        assert_eq!(read(&cg.join("pids.max")), "32");
        assert_eq!(read(&cg.join("cpu.max")), "100000 100000");
        c.stop("cg").await;
        assert!(!cg.exists(), "the sub-cgroup is removed with the server");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_memory_overrun_kills_the_server_and_the_daemon_lives_on() {
        let d = confined().await;
        let mut c = d.connect().await;
        let (py, fake) = (python(), fake_mcp());
        let mut r = start_req("oom", &py, &["-I", &fake, "--stdio"], &[]);
        r["limits"] = json!({"memory_max_bytes": 64 * MIB, "tasks_max": 64});
        c.start_ok(r).await;
        c.initialize("oom").await;
        c.mcp_send(
            "oom",
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
                   "params": {"name": "alloc", "arguments": {"mb": 200}}}),
        )
        .await;
        let (code, signal, _, _) = c.exited("oom").await;
        assert_eq!((code, signal), (None, Some(libc::SIGKILL)));
        c.ping().await;
        assert!(!delegation().base().join("mcp-oom").exists());
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_grandchild_in_a_new_session_is_killed_by_stop() {
        let d = confined().await;
        let mut c = d.connect().await;
        let script = r#"setsid sh -c 'trap "" TERM; echo $$ > gc.pid; exec sleep 1000' &
            while [ ! -s gc.pid ]; do sleep 0.05; done;
            echo "{\"gc\":$(cat gc.pid)}"; sleep 1000"#;
        c.start_ok(start_req("fam", "/bin/sh", &["-c", script], &[]))
            .await;
        let gc = c.message("fam").await["gc"].as_i64().unwrap() as i32;
        assert!(!dead(gc));
        c.stop("fam").await;
        assert!(dead(gc), "the escaped grandchild was killed by cgroup.kill");
    }

    /// Forks 40 sleepers, counting the refused forks, then reports.
    const FORK_40: &str = r#"
import json, os, time
ok = fail = 0
for _ in range(40):
    try:
        if os.fork() == 0:
            time.sleep(1000)
            os._exit(0)
        ok += 1
    except OSError:
        fail += 1
print(json.dumps({"ok": ok, "fail": fail}), flush=True)
time.sleep(1000)
"#;

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_tasks_limit_holds() {
        let d = confined().await;
        let mut c = d.connect().await;
        // Python, not sh: dash exits on its first failed fork. The script
        // keeps running after the refusals and reports them.
        let script = FORK_40;
        let py = python();
        let mut r = start_req("pids", &py, &["-I", "-c", script], &[]);
        r["limits"] = json!({"memory_max_bytes": 64 * MIB, "tasks_max": 8});
        c.start_ok(r).await;
        let m = c.message("pids").await;
        let (ok, fail) = (m["ok"].as_u64().unwrap(), m["fail"].as_u64().unwrap());
        assert_eq!(ok + fail, 40, "{m}");
        assert!(ok <= 7, "the interpreter plus at most 7 children: {m}");
        assert!(fail >= 33, "{m}");
        let cg = delegation().base().join("mcp-pids");
        let current: u64 = read(&cg.join("pids.current")).parse().unwrap();
        assert!(current <= 8, "{current}");
        let hits: u64 = read(&cg.join("pids.events"))
            .lines()
            .find_map(|l| l.strip_prefix("max ").map(|n| n.parse().unwrap()))
            .unwrap();
        assert!(hits > 0);
        c.stop("pids").await;
    }

    /// Tries to leave its cgroup, to raise its own limits and to lower those of another server.
    const ESCAPE: &str = r#"
import errno, json, os, sys
def write(path, what):
    try:
        with open(path, "w") as f: f.write(what)
        return "ok"
    except OSError as e: return errno.errorcode[e.errno]
base = sys.argv[1]
mine, other = base + "/mcp-escape", base + "/mcp-victim"
print(json.dumps({
    "leave": write(base + "/supervisor/cgroup.procs", str(os.getpid())),
    "memory": write(mine + "/memory.max", "max"),
    "pids": write(mine + "/pids.max", "max"),
    "kill": write(other + "/cgroup.kill", "1"),
    "freeze": write(other + "/cgroup.freeze", "1"),
}), flush=True)
sys.stdin.read()
"#;

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_server_changes_neither_its_limits_nor_those_of_another() {
        let d = confined().await;
        let probe = McpDaemon::new(
            options(&d.dir.path().join("probe")),
            Confinement::UnconfinedForTests,
        );
        if probe.unwrap().isolation() == neo_tools::wire::McpIsolation::Shared {
            neo_testkit::skip("this kernel has no Landlock");
            return;
        }
        let mut c = d.connect().await;
        let sleeper = start_req("victim", "/bin/sh", &["-c", "sleep 1000"], &[]);
        c.start_ok(sleeper).await;
        let (py, base) = (python(), delegation().base().to_path_buf());
        let args = ["-I", "-c", ESCAPE, base.to_str().unwrap()];
        c.start_ok(start_req("escape", &py, &args, &[])).await;
        let m = c.message("escape").await;
        for (what, r) in m.as_object().unwrap() {
            assert_eq!(r, "EACCES", "{what}: {m}");
        }
        assert_ne!(read(&base.join("mcp-escape/memory.max")), "max");
        assert_eq!(read(&base.join("mcp-victim/cgroup.freeze")), "0");
        // Each one has its own life: the end of one leaves the other running.
        c.stop("escape").await;
        assert!(!base.join("mcp-escape").exists());
        assert!(!read(&base.join("mcp-victim/cgroup.procs")).is_empty());
        c.stop("victim").await;
    }
}

#[tokio::test]
async fn a_peer_uid_mcp_daemon_only_serves_that_uid() {
    let me = unsafe { libc::geteuid() };
    for (allowed, served) in [(me.wrapping_add(1), false), (me, true)] {
        let dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
        let path = dir.path().join("m.sock");
        let d = McpDaemon::new(options(dir.path()), Confinement::UnconfinedForTests).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(neo_tools::daemon::mcp::serve_mcp_for(
            listener,
            Arc::new(d),
            Some(allowed),
        ));
        let s = UnixStream::connect(&path).await.unwrap();
        let (r, mut w) = s.into_split();
        let _ = w.write_all(b"{\"op\":\"ping\"}\n").await;
        let mut line = String::new();
        let n = BufReader::new(r).read_line(&mut line).await.unwrap_or(0);
        assert_eq!(n > 0, served, "uid {allowed}: got {line:?}");
    }
}
