//! Memory budget of the tool daemon. Runs the REAL
//! `neo-toolrunner` as a separate process, as an unprivileged uid, and
//! drives it with the server's own client and proxy tools: RSS at rest, peak
//! RSS during 50 calls (4 in flight, the production cap), RSS after.
//!
//! `#[ignore]`d; Linux only (the daemon refuses to run elsewhere). Measure in
//! release, in a privileged container so that shell_exec has a delegated
//! cgroup (otherwise only the file tools run, which the output says):
//!
//! ```text
//! scripts/linux-test.sh --privileged --release -p neo-server --test soak_tools -- --ignored --nocapture
//! ```
//!
//! The daemon binary is built by the test (same profile) unless
//! `NEO_TOOLRUNNER` names one. As root (test container), the daemon runs as
//! uid 65534 in a cgroup handed over to that uid the way systemd's
//! `Delegate=yes` does (directory, `cgroup.procs`, `cgroup.subtree_control`,
//! `cgroup.threads` chowned).
//!
//! `NEO_SOAK_SUMMARY`: file the measured numbers are appended to.
//!
//! `budget_3_children_1_script_scheduler_at_rest` adds the
//! memory budget: the server (here
//! in-process, so the test binary's own RSS, harness included, is an upper
//! bound of the server's) with the cron scheduler at rest, 3 sub-agents
//! alive and 1 real `python3` script running, next to the real daemon.
//! `budget_200_skills_2_stdio_2_http_10_connections_2_turns_50_calls`:
//! the REAL MCP daemon (`neo-toolrunner --mcp`, as an unprivileged uid in a
//! delegated cgroup) with 2 live stdio servers (40 MiB each), 200 skills, 10
//! connections, 2 turns, 50 MCP calls; the server's RSS and the sum of the RSS
//! of the MCP unit's processes are bounded (150 MiB, 288 MiB). It FAILS
//! without root, cgroup delegation or python3 (never a silent pass); the 2 HTTP
//! fake servers are driven through the transport in the server's process
//! (the configuration only accepts https), outside the pool and the unit.
//! NOT RUN as of this task (no privileged Linux bench available).
//! The RSS measurement is only meaningful on Linux (`/proc`), ideally
//! x86_64 like the VPS: on macOS this whole file compiles to nothing, so the
//! budget is NOT covered there (and the `#[ignore]` keeps it out of the
//! default run everywhere).
#![cfg(target_os = "linux")]

mod support;

use std::io::Write as _;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_core::{Tool, ToolCtx};
use neo_tools::client::{ClientCaps, ToolClient};
use neo_tools::proxy::ProxyTool;
use serde_json::json;
use support::{
    connect, create, delegate, is_card, is_event, next_json, send, text, tool_call, Srv,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;
const NOBODY: u32 = 65534;
const CALLS: usize = 50;
const IN_FLIGHT: usize = 4;

/// Targets set from the measurement (task 8 report): the daemon's own RSS,
/// shells excluded (they are bounded by their call cgroups, 256 MiB each,
/// and by the unit's MemoryMax=400M). Measured on 2026-11-13 (release,
/// privileged container, native arm64): 2.4 MiB at rest, 3.8 MiB peak, 4
/// threads at most. The targets keep a margin for x86_64 and allocator
/// differences; re-measure on the VPS.
const IDLE_MAX: u64 = 8 * MIB;
const PEAK_MAX: u64 = 16 * MIB;

fn vmrss(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = s.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kb * 1024)
}

fn threads(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    s.lines()
        .find_map(|l| l.strip_prefix("Threads:"))?
        .trim()
        .parse()
        .ok()
}

fn report(what: &str, value: String) {
    println!("SOAK tools: {what} = {value}");
    if let Ok(path) = std::env::var("NEO_SOAK_SUMMARY") {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(f, "| tools | {what} | {value} |");
        }
    }
}

fn mib(b: u64) -> String {
    format!("{:.1} MiB", b as f64 / MIB as f64)
}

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
    // target/<profile>/deps/soak_tools-<hash> -> target/<profile>/neo-toolrunner
    let exe = std::env::current_exe().unwrap();
    exe.parent()
        .and_then(Path::parent)
        .unwrap()
        .join("neo-toolrunner")
}

/// A cgroup handed over to `NOBODY` as `Delegate=yes` would, when the test
/// runs as root with a writable cgroup v2 hierarchy (privileged container).
fn delegated_cgroup() -> Option<PathBuf> {
    if !rustix_is_root() {
        return None;
    }
    // Unique per call: two soak tests of the same process must not share a cgroup.
    static N: AtomicU64 = AtomicU64::new(0);
    let cg = PathBuf::from(format!(
        "/sys/fs/cgroup/soak-tools-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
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

fn rustix_is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// `memory.current` of a cgroup and its children (daemon + shells).
fn memory_current(cg: &Path) -> Option<u64> {
    std::fs::read_to_string(cg.join("memory.current"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

struct Daemon {
    child: Child,
    cgroup: Option<PathBuf>,
    _tmp: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(cg) = &self.cgroup {
            // Call cgroups first, then the supervisor, then ours.
            if let Ok(rd) = std::fs::read_dir(cg) {
                for e in rd.flatten() {
                    if e.path().is_dir() {
                        let _ = std::fs::write(e.path().join("cgroup.kill"), "1");
                        let _ = std::fs::remove_dir(e.path());
                    }
                }
            }
            let _ = std::fs::remove_dir(cg);
        }
    }
}

fn start(socket: &Path) -> Daemon {
    start_with(|tmp| {
        vec![
            "--socket".into(),
            socket.into(),
            "--workspaces".into(),
            tmp.join("ws").into(),
        ]
    })
}

/// The MCP daemon (`neo-toolrunner --mcp`): the real binary, as `NOBODY`
/// (it refuses to run as root) in a delegated cgroup, state under its tmp dir.
fn start_mcp(socket: &Path) -> Daemon {
    start_with(|tmp| {
        vec![
            "--mcp".into(),
            "--socket".into(),
            socket.into(),
            "--mcp-state".into(),
            tmp.join("mcp-state").into(),
            "--max-live".into(),
            "2".into(),
        ]
    })
}

fn start_with(args: impl FnOnce(&Path) -> Vec<std::ffi::OsString>) -> Daemon {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let cgroup = delegated_cgroup();
    let procs = cgroup.as_ref().map(|cg| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(cg.join("cgroup.procs"))
            .unwrap()
    });
    let procs_fd = procs.as_ref().map(|f| f.as_raw_fd());
    let root = rustix_is_root();
    let mut cmd = Command::new(toolrunner());
    cmd.args(args(tmp.path()))
        .current_dir(tmp.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    // SAFETY: only async-signal-safe system calls between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if let Some(fd) = procs_fd {
                if libc::write(fd, b"0".as_ptr().cast(), 1) != 1 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            if root
                && (libc::setgroups(0, std::ptr::null()) != 0
                    || libc::setgid(NOBODY) != 0
                    || libc::setuid(NOBODY) != 0)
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
        _tmp: tmp,
    }
}

async fn one_call(client: Arc<ToolClient>, i: usize, shell: bool) -> bool {
    let session = format!("soak{}", i % 4);
    let (tx, mut rx) = mpsc::channel(64);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let ctx = ToolCtx {
        session_id: session,
        call_id: format!("c{i}"),
        cancel: CancellationToken::new(),
        progress: tx,
        host: None,
    };
    let (tool, args) = match i % 3 {
        // A shell command whose output (200 KB) is capped at 64 KiB.
        0 if shell => (
            "shell_exec",
            json!({"command": "head -c 200000 /dev/zero | tr '\\000' a; sleep 0.2"}),
        ),
        // 64 KiB written, then read back (read_file cap 256 KiB).
        1 | 0 => (
            "write_file",
            json!({"path": format!("f{i}.txt"), "content": "x".repeat(64 * 1024)}),
        ),
        // A file written before the measured calls.
        _ => ("read_file", json!({"path": "seed.txt"})),
    };
    ProxyTool::new(client, tool)
        .unwrap()
        .call(ctx, args)
        .await
        .is_ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "memory budget of the tool daemon: run with --ignored --nocapture (Linux)"]
async fn tool_daemon_memory_at_rest_and_during_50_calls() {
    let sock_dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(sock_dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let socket = sock_dir.path().join("tools.sock");
    let mut daemon = start(&socket);
    let pid = daemon.child.id();
    let shell = daemon.cgroup.is_some();

    let client = Arc::new(ToolClient::connect(&socket, ClientCaps::default()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_available() {
        if let Some(status) = daemon.child.try_wait().unwrap() {
            panic!("neo-toolrunner exited: {status}");
        }
        assert!(Instant::now() < deadline, "daemon not reachable");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let idle = vmrss(pid).expect("VmRSS of the daemon");
    report("daemon RSS at rest", mib(idle));
    report(
        "daemon threads at rest",
        threads(pid).unwrap_or(0).to_string(),
    );
    report(
        "shell_exec in the run",
        if shell {
            "yes (delegated cgroup)".into()
        } else {
            "NO (no delegated cgroup: file tools only)".into()
        },
    );

    // A file to read in every session, before the measured calls.
    for s in 0..4 {
        let (tx, _rx) = mpsc::channel(8);
        let ctx = ToolCtx {
            session_id: format!("soak{s}"),
            call_id: "seed".into(),
            cancel: CancellationToken::new(),
            progress: tx,
            host: None,
        };
        ProxyTool::new(client.clone(), "write_file")
            .unwrap()
            .call(
                ctx,
                json!({"path": "seed.txt", "content": "y".repeat(128 * 1024)}),
            )
            .await
            .expect("seed write");
    }

    // Sample RSS (and the cgroup's memory.current) during the calls.
    let stop = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicU64::new(idle));
    let peak_cg = Arc::new(AtomicU64::new(0));
    let peak_threads = Arc::new(AtomicU64::new(0));
    let sampler = {
        let (stop, peak, peak_cg, peak_threads) = (
            stop.clone(),
            peak.clone(),
            peak_cg.clone(),
            peak_threads.clone(),
        );
        let cg = daemon.cgroup.clone();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(r) = vmrss(pid) {
                    peak.fetch_max(r, Ordering::Relaxed);
                }
                if let Some(t) = threads(pid) {
                    peak_threads.fetch_max(t, Ordering::Relaxed);
                }
                if let Some(m) = cg.as_deref().and_then(memory_current) {
                    peak_cg.fetch_max(m, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };
    let started = Instant::now();
    let mut ok = 0;
    for chunk in (0..CALLS).collect::<Vec<_>>().chunks(IN_FLIGHT) {
        let calls: Vec<_> = chunk
            .iter()
            .map(|&i| tokio::spawn(one_call(client.clone(), i, shell)))
            .collect();
        for c in calls {
            if c.await.unwrap() {
                ok += 1;
            }
        }
    }
    let elapsed = started.elapsed();
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    let after = vmrss(pid).expect("VmRSS of the daemon");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let settled = vmrss(pid).expect("VmRSS of the daemon");

    report(
        "calls",
        format!("{ok}/{CALLS} succeeded in {:.1} s", elapsed.as_secs_f64()),
    );
    report(
        "daemon RSS peak during the calls",
        mib(peak.load(Ordering::Relaxed)),
    );
    report(
        "daemon threads peak",
        peak_threads.load(Ordering::Relaxed).to_string(),
    );
    if shell {
        report(
            "cgroup memory.current peak (daemon + shells + page cache)",
            mib(peak_cg.load(Ordering::Relaxed)),
        );
    }
    report("daemon RSS right after", mib(after));
    report("daemon RSS 2 s later", mib(settled));

    assert_eq!(ok, CALLS, "every call must succeed");
    assert!(
        idle < IDLE_MAX,
        "daemon RSS at rest {} > {}",
        mib(idle),
        mib(IDLE_MAX)
    );
    let p = peak.load(Ordering::Relaxed);
    assert!(
        p < PEAK_MAX,
        "daemon RSS peak {} > {}",
        mib(p),
        mib(PEAK_MAX)
    );
}

/// Spec general section 9: "~10 WebSocket connections and 2 active turns".
const SERVER_ACTIVE_MAX: u64 = 150 * MIB;
/// Growth of the server over its own idle RSS while the load runs
/// (3 children, 1 script, 2 turns): generous, the point is to catch leaks and
/// unbounded buffers, not to pin the allocator.
const SERVER_GROWTH_MAX: u64 = 60 * MIB;

/// Answers a card `once`.
async fn respond(c: &mut support::Client, rt: &str, card: &serde_json::Value) {
    let r = support::call(
        c,
        200,
        "approval.respond",
        json!({"session_id": rt, "choice": "once", "request_id": card["params"]["request_id"]}),
    )
    .await;
    assert_eq!(r["result"]["resolved"], 1, "{r}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "memory budget (Linux; x86_64 for the VPS figure): run with --ignored --nocapture, privileged for the script"]
async fn budget_3_children_1_script_scheduler_at_rest() {
    let sock_dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(sock_dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let socket = sock_dir.path().join("tools.sock");
    let mut daemon = start(&socket);
    let dpid = daemon.child.id();
    // The script runs in a sub-cgroup of the daemon's: needs the delegation
    // (and python3), like `shell_exec`.
    let python = Command::new("python3")
        .arg("--version")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let can_script = daemon.cgroup.is_some() && python;
    // The budget is about 3 children AND a script: without what a script
    // needs, the test FAILS rather than pass without measuring it. The only
    // way around is an explicit, reported opt-out.
    let script = if can_script {
        true
    } else {
        assert!(
            std::env::var_os("NEO_SOAK_NO_SCRIPT").is_some(),
            "the budget needs a delegated cgroup (root, privileged container: \
             scripts/linux-test.sh --privileged) and python3; set NEO_SOAK_NO_SCRIPT=1 to \
             run WITHOUT the script (reported as not measured)"
        );
        false
    };

    let client = Arc::new(ToolClient::connect(&socket, ClientCaps::default()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !client.is_available() {
        if let Some(status) = daemon.child.try_wait().unwrap() {
            panic!("neo-toolrunner exited: {status}");
        }
        assert!(Instant::now() < deadline, "daemon not reachable");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Three children, each parked on an approval card (alive, holding its
    // loop state, which is what "active" costs), a script parked on the card
    // of its first write (so its python3 process is alive), and the
    // scheduler enabled with no job. Nothing is released until all four
    // cards are seen: the overlap is a condition, not a timing.
    let child = |name: &'static str, file: &str| {
        (
            name,
            vec![
                tool_call("w", "write_file", support::write(file)),
                text(&format!("{name} done")),
            ],
        )
    };
    let code = "import time, neo_tools\n\
                neo_tools.write_file('go.txt', 'x')\n\
                time.sleep(1)\nprint('ok')\n";
    let fake = neo_testkit::FakeLlm::start_routed(vec![
        child("child A", "a.txt"),
        child("child B", "b.txt"),
        child("child C", "c.txt"),
        (
            "go",
            vec![
                delegate(json!([{"goal": "child A"}, {"goal": "child B"}, {"goal": "child C"}])),
                text("Dispatched."),
                text("All delivered."),
            ],
        ),
        (
            "script please",
            vec![
                tool_call("x", "execute_code", json!({ "code": code })),
                text("Script finished."),
            ],
        ),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let mut cfg = neo_store::config::Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![support::LOGIN.into()];
    cfg.cron.enabled = true;
    let state = neo_server::AppState::build_with_tools(
        store,
        Arc::new(cfg),
        dir.path(),
        Some(client.clone()),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = neo_server::router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(state.cron.clone().run());
    tokio::spawn(async move {
        let _ = neo_server::serve(listener, app).await;
    });
    let srv = Srv {
        addr,
        state,
        // Placeholder: `Srv` wants one, the real daemon is `client`'s (never
        // read `srv.daemon.execs()` here, it stays empty).
        daemon: support::Daemon::start(),
        fake,
        _dir: dir,
    };

    let me = std::process::id();
    let mut c = connect(&srv).await;
    let (rt1, _) = create(&mut c).await;
    let (rt2, _) = create(&mut c).await;
    // Scheduler at rest, everything idle: the baseline.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let base = vmrss(me).expect("VmRSS of the server");
    let base_d = vmrss(dpid).expect("VmRSS of the daemon");
    report("server RSS at rest (scheduler on, no job)", mib(base));
    report("daemon RSS at rest", mib(base_d));
    report(
        "script in the run",
        if script {
            "yes (python3, delegated cgroup)".into()
        } else {
            "NO (needs root + cgroup v2 delegation + python3)".into()
        },
    );

    let stop = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicU64::new(base));
    let peak_d = Arc::new(AtomicU64::new(base_d));
    let sampler = {
        let (stop, peak, peak_d) = (stop.clone(), peak.clone(), peak_d.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(r) = vmrss(me) {
                    peak.fetch_max(r, Ordering::Relaxed);
                }
                if let Some(r) = vmrss(dpid) {
                    peak_d.fetch_max(r, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    };

    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt1, "text": "go"}),
    )
    .await;
    if script {
        send(
            &mut c,
            3,
            "prompt.submit",
            json!({"session_id": rt2, "text": "script please"}),
        )
        .await;
    }
    // Until the children's results were delivered (and the script ended).
    let mut want: Vec<&str> = vec!["All delivered."];
    if script {
        want.push("Script finished.");
    }
    let started = Instant::now();
    // Cards of the children (answered on rt1) and of the script (rt2).
    let (mut kids, mut mine): (Vec<serde_json::Value>, Vec<serde_json::Value>) =
        (Vec::new(), Vec::new());
    let mut python_peak = 0u64;
    let mut overlapped = false;
    let mut script_card_ok = false;
    while !want.is_empty() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "waiting for {want:?}"
        );
        let f = next_json(&mut c).await;
        if is_card(&f) {
            let p = &f["params"];
            let via = p["description"]
                .as_str()
                .is_some_and(|d| d.starts_with("via execute_code"));
            if p["pattern_key"] == "execute_code" {
                // The script's own card: answered at once, it must start.
                respond(&mut c, &rt2, &f).await;
                script_card_ok = true;
            } else if via {
                mine.push(f); // the script is alive, blocked on this card
            } else {
                kids.push(f);
            }
            // Everything alive at once: 3 children parked, the script parked
            // in its first nested call. Only now is anything released.
            if kids.len() == 3 && mine.len() == script as usize {
                if script {
                    assert!(script_card_ok);
                    // The script's python3 is a real process right now.
                    let cg = daemon.cgroup.clone().expect("cgroup");
                    for _ in 0..25 {
                        python_peak = python_peak.max(python_rss(&cg));
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    assert!(python_peak > 0, "no python3 process alive in the run");
                }
                overlapped = true;
                for f in std::mem::take(&mut kids) {
                    respond(&mut c, &rt1, &f).await;
                }
                for f in std::mem::take(&mut mine) {
                    respond(&mut c, &rt2, &f).await;
                }
            }
        } else if is_event(&f, "tool.complete") {
            let r = &f["params"]["payload"]["result"];
            if f["params"]["payload"]["name"] == "execute_code" {
                assert!(
                    r["output"].as_str().is_some_and(|o| o.contains("ok")),
                    "script failed: {r}"
                );
            }
        } else if is_event(&f, "message.complete") {
            let t = f["params"]["payload"]["text"].as_str().unwrap_or_default();
            want.retain(|w| *w != t);
        }
    }
    assert!(overlapped, "children and script were never alive together");
    let elapsed = started.elapsed();
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();
    // The scheduler stayed at rest: no run, no job.
    assert!(srv.state.store.list_jobs().await.unwrap().is_empty());

    let p = peak.load(Ordering::Relaxed);
    let pd = peak_d.load(Ordering::Relaxed);
    report("load duration", format!("{:.1} s", elapsed.as_secs_f64()));
    report("server RSS peak (3 children, script, scheduler)", mib(p));
    report("server RSS growth over rest", mib(p.saturating_sub(base)));
    report("daemon RSS peak", mib(pd));
    report(
        "python3 RSS peak (script alive with 3 children)",
        if script {
            mib(python_peak)
        } else {
            "NOT MEASURED (NEO_SOAK_NO_SCRIPT)".into()
        },
    );
    for name in ["child A", "child B", "child C"] {
        assert_eq!(
            srv.fake.requests_for(name).len(),
            2,
            "{name} did not run its steps"
        );
    }
    assert!(
        p < SERVER_ACTIVE_MAX,
        "server RSS peak {} >= {}",
        mib(p),
        mib(SERVER_ACTIVE_MAX)
    );
    assert!(
        p.saturating_sub(base) < SERVER_GROWTH_MAX,
        "server RSS growth {} >= {}",
        mib(p.saturating_sub(base)),
        mib(SERVER_GROWTH_MAX)
    );
    assert!(base_d < IDLE_MAX, "daemon RSS at rest {}", mib(base_d));
    assert!(pd < PEAK_MAX, "daemon RSS peak {}", mib(pd));
    // Spec general section 9: server at rest <= 100 MiB, as in `soak.rs`.
    assert!(base < 100 * MIB, "server RSS at rest {}", mib(base));
    // A bare python3 is ~10 MiB; the script's own cap is its cgroup's 256 MiB.
    assert!(python_peak < 256 * MIB, "python3 RSS {}", mib(python_peak));
}

/// Summed VmRSS of the `python3` processes living in the cgroup tree `cg`
/// (the daemon's delegated cgroup and its call sub-cgroups).
fn python_rss(cg: &Path) -> u64 {
    let tag = cg.file_name().unwrap().to_string_lossy().into_owned();
    let mut total = 0;
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let in_cg =
            std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|c| c.contains(&tag));
        let is_py = std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .is_ok_and(|c| c.trim().starts_with("python"));
        if in_cg && is_py {
            total += vmrss(pid).unwrap_or(0);
        }
    }
    total
}

// ---------------------------------------------------------------------------
// The memory budget.
// ---------------------------------------------------------------------------

/// Server (in-process: the test binary's RSS, harness included, is an upper
/// bound of the server's) with 200 skills, 10 connections, 2 turns and 50 MCP
/// calls through 2 live stdio servers: spec section 9 caps it at 150 MiB.
const MCP_SERVER_MAX: u64 = 150 * MIB;
/// The MCP unit (`neo-mcp.service`): the daemon and every server process
/// (what `MemoryMax=288M` bounds): sum of the RSS of the processes living in
/// the daemon's cgroup tree.
const MCP_UNIT_MAX: u64 = 288 * MIB;
const MCP_SKILLS: usize = 200;
const MCP_CALLS_PER_TURN: usize = 25;
const MCP_ALLOC_MB: u64 = 40;

/// Summed VmRSS of every process (any command) in the cgroup tree `cg`.
fn unit_rss(cg: &Path) -> u64 {
    let tag = cg.file_name().unwrap().to_string_lossy().into_owned();
    let mut total = 0;
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if std::fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|c| c.contains(&tag)) {
            total += vmrss(pid).unwrap_or(0);
        }
    }
    total
}

/// A REST call through the router (the app's way).
async fn rest(
    state: &neo_server::AppState,
    token: &str,
    method: &str,
    uri: &str,
) -> serde_json::Value {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let req = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .header(axum::http::header::AUTHORIZATION, format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .unwrap();
    let resp = neo_server::router(state.clone())
        .oneshot(req)
        .await
        .unwrap();
    assert_eq!(resp.status(), 200, "{method} {uri}");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// A turn that calls `mcp__<server>__*` `MCP_CALLS_PER_TURN` times: a 3 s sleep
/// (the window in which both turns are provably in flight together), the
/// allocation, then echoes.
fn mcp_turn(server: &str) -> Vec<neo_testkit::Scripted> {
    let name = |t: &str| format!("mcp__{server}__{t}");
    let mut steps = vec![
        tool_call("s", &name("sleep"), json!({"s": 3})),
        tool_call("a", &name("alloc"), json!({"mb": MCP_ALLOC_MB})),
    ];
    for i in 0..MCP_CALLS_PER_TURN - 2 {
        steps.push(tool_call(
            &format!("e{i}"),
            &name("echo"),
            json!({"text": format!("{server} {i}")}),
        ));
    }
    steps.push(text(&format!("{server} finished")));
    steps
}

/// Reads a turn to its final message; returns `(tool.complete seen, of which errors)`.
async fn mcp_drive(mut c: support::Client, last: &'static str) -> (usize, usize) {
    let (mut calls, mut errors) = (0, 0);
    loop {
        let f = next_json(&mut c).await;
        assert!(
            !is_card(&f),
            "no card is expected (require_approval=false): {f}"
        );
        if is_event(&f, "tool.complete") {
            calls += 1;
            let r = &f["params"]["payload"]["result"];
            if r.get("error").is_some_and(|e| !e.is_null())
                || r.get("status") == Some(&json!("blocked"))
            {
                errors += 1;
            }
        } else if is_event(&f, "message.complete") && f["params"]["payload"]["text"] == last {
            return (calls, errors);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "memory budget (Linux x86_64 for the VPS figure, privileged container): run with --ignored --nocapture"]
async fn budget_200_skills_2_stdio_2_http_10_connections_2_turns_50_calls() {
    // The real MCP daemon needs: root here (it drops to NOBODY, like the unit's
    // own uid), a delegated cgroup, python3. Without them the test FAILS: it
    // never passes without having measured the MCP unit.
    assert!(
        rustix_is_root(),
        "the budget needs root and a privileged container: \
         scripts/linux-test.sh --privileged --release -p neo-server --test soak_tools -- --ignored --nocapture"
    );
    let python = neo_tools::daemon::code::find_python()
        .expect("the budget needs python3 (fake MCP servers)")
        .to_string_lossy()
        .into_owned();
    let fake_mcp = std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/contract/fake_mcp.py"),
    )
    .expect("scripts/contract/fake_mcp.py");

    // The daemon, as NOBODY in a delegated cgroup, on its own socket.
    let sock_dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(sock_dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    let socket = sock_dir.path().join("mcp.sock");
    let mut daemon = start_mcp(&socket);
    let dpid = daemon.child.id();
    let cg = daemon
        .cgroup
        .clone()
        .expect("the budget needs a delegated cgroup v2 (privileged container)");
    // The server runs as root and python/fake_mcp.py must be readable by NOBODY.
    let mcp_client = Arc::new(neo_tools::mcp_client::McpDaemonClient::connect(&socket));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !mcp_client.wait_ready(Duration::from_millis(200)).await {
        if let Some(status) = daemon.child.try_wait().unwrap() {
            panic!("the MCP daemon exited: {status}");
        }
        assert!(Instant::now() < deadline, "MCP daemon not reachable");
    }

    // 2 HTTP fake servers (real processes, plain http: the configuration only
    // accepts https, so they are driven through the transport directly, in
    // the server's process, NOT through the pool nor the daemon).
    struct Http(Child);
    impl Drop for Http {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut https = Vec::new();
    let mut urls = Vec::new();
    for _ in 0..2 {
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        https.push(Http(
            Command::new(&python)
                .arg(&fake_mcp)
                .args(["--http", &port.to_string()])
                .stdout(Stdio::null())
                .spawn()
                .expect("spawn fake_mcp --http"),
        ));
        urls.push(format!("http://127.0.0.1:{port}/mcp"));
    }

    // The app: 200 skills, 2 stdio servers, the real MCP daemon, no tool daemon.
    let dir = tempfile::tempdir().unwrap();
    for i in 0..MCP_SKILLS {
        let d = dir.path().join("skills").join(format!("skill-{i:03}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("SKILL.md"),
            format!(
                "---\nname: skill-{i:03}\ndescription: Soak skill number {i}.\n---\n# {i}\n{}\n",
                "body line\n".repeat(20)
            ),
        )
        .unwrap();
    }
    let fake = neo_testkit::FakeLlm::start_routed(vec![
        ("turn-alpha", mcp_turn("alpha")),
        ("turn-beta", mcp_turn("beta")),
    ]);
    let mut cfg = neo_store::config::Config::default_for(dir.path());
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.auth.allowed_logins = vec![support::LOGIN.into()];
    cfg.tools.enabled = false;
    cfg.mcp.enabled = true;
    cfg.mcp.socket = socket.clone();
    for name in ["alpha", "beta"] {
        cfg.mcp_servers.insert(
            name.into(),
            neo_store::config::McpServerEntry {
                command: Some(python.clone()),
                args: vec![fake_mcp.to_string_lossy().into_owned(), "--stdio".into()],
                require_approval: false,
                ..Default::default()
            },
        );
    }
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let state = neo_server::AppState::build_with_mcp(
        store,
        Arc::new(cfg),
        dir.path(),
        None,
        Some(mcp_client.clone()),
    )
    .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = neo_server::router(state.clone());
    tokio::spawn(state.take_supervisor_loop().expect("loop").run());
    tokio::spawn(state.cron.clone().run());
    tokio::spawn(async move {
        let _ = neo_server::serve(listener, app).await;
    });
    let srv = Srv {
        addr,
        state: state.clone(),
        // Placeholder: `Srv` wants one; never read.
        daemon: support::Daemon::start(),
        fake,
        _dir: dir,
    };
    let token = state
        .auth
        .tokens
        .issue(support::LOGIN, support::now())
        .await
        .unwrap()
        .access;

    // 200 skills really in the catalogue.
    let skills = rest(&state, &token, "GET", "/api/skills").await;
    assert_eq!(skills.as_array().unwrap().len(), MCP_SKILLS);
    // Both stdio servers started (their test starts them) and kept alive.
    for name in ["alpha", "beta"] {
        let t = rest(
            &state,
            &token,
            "POST",
            &format!("/api/mcp/servers/{name}/test"),
        )
        .await;
        assert_eq!(t["ok"], true, "server {name} does not start: {t}");
    }
    assert_eq!(
        state.mcp_service().expect("mcp service").stats().0,
        2,
        "both stdio servers must be alive"
    );

    // 10 connections, each with a session; two of them run the turns.
    let mut conns = Vec::new();
    let mut rts = Vec::new();
    for _ in 0..10 {
        let mut c = connect(&srv).await;
        let (rt, stored) = create(&mut c).await;
        let rec = srv
            .state
            .store
            .get_session(&neo_store::SessionId(stored))
            .await
            .unwrap();
        assert!(
            rec.system_prompt.contains("skill-000"),
            "the skills index is in the prompt"
        );
        assert!(rec.mcp_tools_json.contains("mcp__alpha__alloc"));
        conns.push(c);
        rts.push(rt);
    }

    // 2 HTTP servers: connected, listed, called (outside the unit).
    let mut http_calls = 0;
    let mut http_clients = Vec::new();
    for url in &urls {
        let mut ok = false;
        for _ in 0..50 {
            // The process needs a moment to listen.
            let t2 = neo_extensions::mcp::HttpTransport::new(
                url,
                vec![],
                neo_extensions::mcp::http_client().unwrap(),
            )
            .unwrap();
            if let Ok(c) =
                neo_extensions::mcp::McpClient::connect(Box::new(t2), Duration::from_secs(2)).await
            {
                http_clients.push(c);
                ok = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(ok, "fake HTTP server {url} unreachable");
    }
    for c in &http_clients {
        let tools = c.list_tools(Duration::from_secs(5)).await.unwrap();
        assert!(tools.iter().any(|t| t.name == "echo"));
        for i in 0..3 {
            let r = c
                .call_tool(
                    "echo",
                    json!({"text": format!("http {i}")}),
                    Duration::from_secs(5),
                    &CancellationToken::new(),
                )
                .await
                .expect("HTTP echo");
            assert!(format!("{r:?}").contains("http"), "{r:?}");
            http_calls += 1;
        }
    }

    tokio::time::sleep(Duration::from_secs(1)).await;
    let me = std::process::id();
    let base = vmrss(me).expect("VmRSS of the server");
    let unit_base = unit_rss(&cg);
    report(
        "server RSS at rest (200 skills, 10 sessions, 2 stdio live)",
        mib(base),
    );
    report("MCP unit RSS at rest (daemon + 2 python3)", mib(unit_base));
    assert!(
        unit_base > 0 && vmrss(dpid).is_some(),
        "the MCP unit is not measured"
    );

    let stop = Arc::new(AtomicBool::new(false));
    let peak = Arc::new(AtomicU64::new(base));
    let unit_peak = Arc::new(AtomicU64::new(unit_base));
    let sampler = {
        let (stop, peak, unit_peak, cg) =
            (stop.clone(), peak.clone(), unit_peak.clone(), cg.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if let Some(r) = vmrss(me) {
                    peak.fetch_max(r, Ordering::Relaxed);
                }
                unit_peak.fetch_max(unit_rss(&cg), Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(25));
            }
        })
    };

    // The two turns, on connections 0 and 1.
    let c1 = conns.remove(0);
    let c2 = conns.remove(0);
    let (rt1, rt2) = (rts[0].clone(), rts[1].clone());
    let (mut c1, mut c2) = (c1, c2);
    send(
        &mut c1,
        2,
        "prompt.submit",
        json!({"session_id": rt1, "text": "turn-alpha"}),
    )
    .await;
    send(
        &mut c2,
        2,
        "prompt.submit",
        json!({"session_id": rt2, "text": "turn-beta"}),
    )
    .await;
    let started = Instant::now();
    let t1 = tokio::spawn(mcp_drive(c1, "alpha finished"));
    let t2 = tokio::spawn(mcp_drive(c2, "beta finished"));
    // The overlap is a condition: both servers have a call in flight at the
    // same time (the 3 s sleeps), observed on the pool, not assumed.
    let mut overlapped = false;
    while !t1.is_finished() && !t2.is_finished() {
        if state.mcp_service().unwrap().stats().1 >= 2 {
            overlapped = true;
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(60), "turns stuck");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (r1, r2) = (t1.await.unwrap(), t2.await.unwrap());
    let elapsed = started.elapsed();
    // A plateau, then the figures.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let plateau = vmrss(me).expect("VmRSS of the server");
    let unit_plateau = unit_rss(&cg);
    stop.store(true, Ordering::Relaxed);
    sampler.join().unwrap();

    let calls = r1.0 + r2.0;
    let errors = r1.1 + r2.1;
    let p = peak.load(Ordering::Relaxed);
    let up = unit_peak.load(Ordering::Relaxed);
    report(
        "MCP calls",
        format!(
            "{calls} (errors {errors}) in {:.1} s",
            elapsed.as_secs_f64()
        ),
    );
    report(
        "HTTP calls (in the server, outside the unit)",
        http_calls.to_string(),
    );
    report("server RSS peak", mib(p));
    report(
        "server RSS at the plateau (2 s after the 50 calls)",
        mib(plateau),
    );
    report("MCP unit RSS peak", mib(up));
    report("MCP unit RSS at the plateau", mib(unit_plateau));
    report(
        "overlap observed (2 calls in flight)",
        overlapped.to_string(),
    );

    // What the test announces was really done.
    assert!(
        overlapped,
        "the two turns never had a call in flight together"
    );
    assert_eq!(calls, 2 * MCP_CALLS_PER_TURN, "50 MCP calls expected");
    assert_eq!(errors, 0, "every MCP call must succeed");
    assert!(
        up >= unit_base + 2 * MCP_ALLOC_MB * MIB * 9 / 10,
        "the two alloc {MCP_ALLOC_MB} are not visible in the unit: base {} peak {}",
        mib(unit_base),
        mib(up)
    );
    assert_eq!(
        state.mcp_service().unwrap().stats().0,
        2,
        "servers still live"
    );
    // The budgets.
    assert!(
        p < MCP_SERVER_MAX,
        "server RSS peak {} >= {}",
        mib(p),
        mib(MCP_SERVER_MAX)
    );
    assert!(
        plateau < MCP_SERVER_MAX,
        "server RSS plateau {}",
        mib(plateau)
    );
    assert!(
        up < MCP_UNIT_MAX,
        "MCP unit RSS peak {} >= {}",
        mib(up),
        mib(MCP_UNIT_MAX)
    );
    assert!(
        unit_plateau < MCP_UNIT_MAX,
        "MCP unit RSS plateau {}",
        mib(unit_plateau)
    );
    drop(https);
    drop(http_clients);
}
