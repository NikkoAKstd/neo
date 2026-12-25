//! `execute_code` in the daemon. The refusals run everywhere; the tests that
//! run Python need a privileged Linux container with cgroup v2 delegated to
//! the test process, like `shell_limits.rs`: they are `#[ignore]`d elsewhere
//! and run by `scripts/linux-test.sh --privileged`.

use std::path::PathBuf;
use std::sync::Arc;

use neo_tools::daemon::code::{find_python, CodeRunner};
use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall, ToolRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::{DaemonRunner, Output};
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn call(args: Value, timeout_s: u64) -> ExecCall {
    ExecCall {
        env_secrets: Default::default(),
        env_vars: Default::default(),
        connection: 0,
        call_id: "c1".into(),
        session_id: "s1".into(),
        tool: "execute_code".into(),
        args,
        limits: Limits {
            timeout_s,
            max_output: 512 * 1024,
        },
    }
}

fn ctx(cancel: CancellationToken) -> CallCtx {
    let (tx, _rx) = mpsc::channel(64);
    CallCtx {
        cancel,
        progress: tx,
        callbacks: CallbackPort::detached(),
    }
}

fn workspace(tmp: &tempfile::TempDir) -> (Arc<WorkspaceRoot>, PathBuf) {
    let ws = tmp.path().join("ws");
    (Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap()), ws)
}

#[tokio::test]
async fn without_python_the_call_is_refused_as_python_unavailable() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, ws) = workspace(&tmp);
    let runner = CodeRunner::new(root, ws, None, None);
    let r = runner
        .exec(
            call(json!({"code": "print(1)"}), 30),
            ctx(CancellationToken::new()),
        )
        .await;
    assert_eq!(r, Err("python_unavailable".to_string()));
}

#[tokio::test]
async fn a_python_path_that_is_gone_is_python_unavailable_too() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, ws) = workspace(&tmp);
    assert!(
        CodeRunner::new(root, ws, None, Some(tmp.path().join("no-python")))
            .python()
            .is_none()
    );
}

/// Like `shell_exec`: without a usable delegated cgroup the script never
/// runs unconfined.
#[tokio::test]
async fn without_a_delegated_cgroup_the_script_never_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, ws) = workspace(&tmp);
    let Some(py) = find_python() else {
        eprintln!("python3 not found in the daemon's PATH: skipped");
        return;
    };
    let runner = CodeRunner::new(root, ws, None, Some(py));
    let marker = tmp.path().join("ran");
    let code = format!("open({:?}, 'w').close()", marker.display().to_string());
    let out = runner
        .exec(
            call(json!({ "code": code }), 30),
            ctx(CancellationToken::new()),
        )
        .await
        .unwrap();
    assert!(!out.ok);
    assert!(out.content.contains("cgroup"), "{}", out.content);
    assert!(!marker.exists(), "the script ran unconfined");
}

#[tokio::test]
async fn bad_arguments_are_refused_for_the_model() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, ws) = workspace(&tmp);
    let runner = CodeRunner::new(root, ws, None, find_python());
    if runner.python().is_none() {
        return;
    }
    for args in [
        json!({}),
        json!({"code": ""}),
        json!({"code": "  \n"}),
        json!({"code": "1", "extra": 1}),
        json!({"code": 1}),
    ] {
        let out: Output = runner
            .exec(call(args.clone(), 30), ctx(CancellationToken::new()))
            .await
            .unwrap();
        assert!(!out.ok, "{args}");
        assert!(
            out.content.starts_with("invalid arguments"),
            "{args}: {}",
            out.content
        );
    }
}

#[tokio::test]
async fn the_daemon_dispatches_execute_code_to_the_code_runner() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, ws) = workspace(&tmp);
    let runner = DaemonRunner::new(root, ws, None);
    let r = runner
        .exec(
            call(json!({"code": "print(1)"}), 30),
            ctx(CancellationToken::new()),
        )
        .await;
    match r {
        Err(code) => assert_eq!(code, "python_unavailable"),
        Ok(out) => {
            assert!(!out.ok);
            assert!(out.content.contains("cgroup"), "{}", out.content);
        }
    }
}

#[cfg(target_os = "linux")]
mod privileged {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use neo_tools::daemon::cgroup::{Delegation, CGROUP_MOUNT};
    use neo_tools::daemon::code::{find_python, CodeRunner};
    use neo_tools::daemon::server::{serve, ServerCaps};
    use neo_tools::daemon::workspace::WorkspaceRoot;
    use neo_tools::daemon::{DaemonRunner, Output};
    use neo_tools::wire::Response;
    use serde_json::{json, Value};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
    use tokio::net::{UnixListener, UnixStream};
    use tokio_util::sync::CancellationToken;

    use super::{call, ctx};

    /// The test process plays the daemon (see `shell_limits.rs`).
    fn delegation() -> Delegation {
        static D: OnceLock<Delegation> = OnceLock::new();
        D.get_or_init(|| {
            let me = Path::new(CGROUP_MOUNT).join(format!("neo-test-{}", std::process::id()));
            std::fs::create_dir_all(&me).unwrap();
            std::fs::write(me.join("cgroup.procs"), std::process::id().to_string()).unwrap();
            Delegation::setup_own().expect("cgroup v2 delegation")
        })
        .clone()
    }

    /// Gone, a zombie, or past the point of no return (see `shell_limits.rs`).
    fn dead(pid: i32) -> bool {
        const PF_EXITING: u64 = 0x4;
        let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return true;
        };
        let Some((_, rest)) = s.rsplit_once(')') else {
            return false;
        };
        let f: Vec<&str> = rest.split_whitespace().collect();
        f[0] == "Z"
            || f[6]
                .parse::<u64>()
                .is_ok_and(|flags| flags & PF_EXITING != 0)
    }

    async fn wait_for(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !path.exists() {
            assert!(
                Instant::now() < deadline,
                "{} never appeared",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    struct Env {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        root: Arc<WorkspaceRoot>,
        ws: PathBuf,
        runner: CodeRunner,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
        let py = find_python().expect("python3 in the test image");
        let runner = CodeRunner::new(root.clone(), ws.clone(), Some(delegation()), Some(py));
        // The workspace directory exists once a call opened it.
        root.workspace("s1").unwrap();
        Env {
            dir: ws.join("s1"),
            _tmp: tmp,
            root,
            ws,
            runner,
        }
    }

    impl Env {
        async fn run(&self, code: &str, timeout_s: u64) -> Output {
            self.runner
                .exec(
                    call(json!({"code": code, "timeout_s": timeout_s}), timeout_s),
                    ctx(CancellationToken::new()),
                )
                .await
                .unwrap()
        }
        fn pid(&self, file: &str) -> i32 {
            std::fs::read_to_string(self.dir.join(file))
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        }
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn simple_output_and_exit_code() {
        let e = env();
        let out = e
            .run("import os\nprint('hello', 6 * 7)\nprint(os.getcwd())", 30)
            .await;
        assert!(out.ok, "{}", out.content);
        assert!(out.content.starts_with("hello 42\n"), "{}", out.content);
        assert!(
            out.content.contains(&e.dir.display().to_string()),
            "{}",
            out.content
        );
        assert!(out.content.contains("[exit code 0]"), "{}", out.content);
        assert!(!out.truncated);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn an_exception_is_a_failure_with_its_traceback() {
        let e = env();
        let out = e.run("x = 1\nraise ValueError('boom')", 30).await;
        assert!(!out.ok);
        assert!(out.content.contains("ValueError: boom"), "{}", out.content);
        assert!(
            out.content.contains("raise ValueError('boom')"),
            "{}",
            out.content
        );
        assert!(out.content.contains("[exit code 1]"), "{}", out.content);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn two_mib_of_output_are_cut_to_50k_keeping_start_and_end() {
        let e = env();
        let out = e.run("for i in range(300000):\n    print(i)", 60).await;
        assert!(out.ok, "{}", &out.content[out.content.len() - 300..]);
        assert!(out.truncated);
        assert!(out.content.len() <= 50 * 1024, "{}", out.content.len());
        assert!(
            out.content.starts_with("0\n1\n2\n"),
            "{}",
            &out.content[..20]
        );
        assert!(out.content.contains("bytes of output omitted"));
        let tail = &out.content[out.content.len() - 300..];
        assert!(tail.contains("299998\n299999\n"), "{tail}");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn non_utf8_output_is_replaced() {
        let e = env();
        let out = e
            .run(
                "import sys\nsys.stdout.buffer.write(b'a\\xff\\xfeb\\n')",
                30,
            )
            .await;
        assert!(out.ok, "{}", out.content);
        assert!(
            out.content.contains("a\u{FFFD}\u{FFFD}b"),
            "{:?}",
            out.content
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn an_endless_loop_is_killed_at_its_compute_limit() {
        let e = env();
        let start = Instant::now();
        let out = e.run("while True:\n    pass", 2).await;
        let took = start.elapsed();
        assert!(!out.ok);
        assert!(out.content.contains("time limit of 2 s"), "{}", out.content);
        assert!(
            took >= Duration::from_secs(2) && took < Duration::from_secs(8),
            "{took:?}"
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_timeout_is_clamped_to_300_s() {
        let e = env();
        let out = e
            .runner
            .exec(
                call(json!({"code": "print('x')", "timeout_s": 100000}), 3600),
                ctx(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert!(out.ok, "{}", out.content);
    }

    /// Nothing of the call survives it: its processes, background ones
    /// included, are killed and its cgroup is removed.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_call_cgroup_is_gone_after_the_call() {
        let e = env();
        let out = e
            .run(
                "import subprocess\n\
                 p = subprocess.Popen(['sleep', '1000'], start_new_session=True)\n\
                 open('bg.pid', 'w').write(str(p.pid))\n\
                 print(open('/proc/self/cgroup').read().strip().split('::')[1])",
                30,
            )
            .await;
        assert!(out.ok, "{}", out.content);
        let rel = out.content.lines().next().unwrap().trim_start_matches('/');
        assert!(rel.contains("call-"), "{rel}");
        let cg = Path::new(CGROUP_MOUNT).join(rel);
        assert!(!cg.exists(), "{} still exists", cg.display());
        assert!(dead(e.pid("bg.pid")), "background process survived");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn cancel_kills_the_whole_call() {
        let e = env();
        let cancel = CancellationToken::new();
        let code = "import subprocess, time\n\
                    p = subprocess.Popen(['sleep', '1000'], start_new_session=True)\n\
                    open('c.tmp', 'w').write(str(p.pid))\n\
                    import os; os.rename('c.tmp', 'c.pid')\n\
                    while True: time.sleep(1)";
        let start = Instant::now();
        let run = e
            .runner
            .exec(call(json!({ "code": code }), 60), ctx(cancel.clone()));
        let canceller = async {
            wait_for(&e.dir.join("c.pid")).await;
            cancel.cancel();
        };
        let (out, ()) = tokio::join!(run, canceller);
        let out = out.unwrap();
        assert!(!out.ok);
        assert!(out.content.contains("cancelled"), "{}", out.content);
        assert!(start.elapsed() < Duration::from_secs(15));
        assert!(dead(e.pid("c.pid")), "child survived");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_environment_is_exactly_the_whitelist() {
        let e = env();
        let out = e
            .run(
                "for kv in sorted(open('/proc/self/environ','rb').read().split(b'\\0')):\n    \
                 if kv: print(kv.decode())",
                30,
            )
            .await;
        let lines: Vec<&str> = out
            .content
            .lines()
            .filter(|l| !l.starts_with('['))
            .collect();
        let keys: Vec<&str> = lines.iter().map(|l| l.split('=').next().unwrap()).collect();
        // `NEO_TOOL_SANDBOX`: the marker of a tool shell (`neo_core::SANDBOX_ENV`).
        assert_eq!(
            keys,
            [neo_core::SANDBOX_ENV, "HOME", "LANG", "PATH"],
            "{}",
            out.content
        );
        assert!(
            lines.contains(&format!("HOME={}", e.dir.display()).as_str()),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn only_the_callback_channel_is_inherited_and_stdin_is_closed() {
        let e = env();
        // SAFETY: plain descriptor calls on fd 1 and the new descriptor.
        let leaky = unsafe { libc::dup(1) };
        assert!(leaky > 2);
        let out = e
            .run(
                "import os, sys, stat\n\
                 def is_open(fd):\n    \
                     try:\n        os.fstat(fd)\n        return True\n    \
                     except OSError:\n        return False\n\
                 print([fd for fd in range(1024) if is_open(fd)])\n\
                 print(stat.S_ISSOCK(os.fstat(3).st_mode))\n\
                 print(repr(sys.stdin.read()))",
                30,
            )
            .await;
        unsafe { libc::close(leaky) };
        assert!(out.ok, "{}", out.content);
        let mut l = out.content.lines();
        assert_eq!(l.next(), Some("[0, 1, 2, 3]"), "{}", out.content);
        assert_eq!(l.next(), Some("True"), "{}", out.content);
        assert_eq!(l.next(), Some("''"), "{}", out.content);
    }

    /// `-I`: the workspace is not on `sys.path`, so a planted module is not
    /// imported; `neo_tools` is the only module the daemon provides.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn only_neo_tools_is_importable_from_the_daemon() {
        let e = env();
        std::fs::write(e.dir.join("evil.py"), "print('planted')\n").unwrap();
        let out = e
            .run(
                "import sys, neo_tools\n\
                 print(neo_tools.__name__)\n\
                 print('' in sys.path, any('ws' in p for p in sys.path))\n\
                 try:\n    import evil\nexcept ModuleNotFoundError:\n    print('no evil')",
                30,
            )
            .await;
        assert!(out.ok, "{}", out.content);
        assert!(!out.content.contains("planted"), "{}", out.content);
        assert!(
            out.content.starts_with("neo_tools\nFalse False\nno evil\n"),
            "{}",
            out.content
        );
    }

    // ------------------------------------------------ through the daemon loop

    pub(super) struct Daemon {
        path: PathBuf,
        _dir: tempfile::TempDir,
        _e: Env,
    }

    pub(super) async fn daemon() -> Daemon {
        let e = env();
        let dir = tempfile::Builder::new().prefix("hd").tempdir().unwrap();
        let path = dir.path().join("t.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let runner = Arc::new(DaemonRunner::new(
            e.root.clone(),
            e.ws.clone(),
            Some(delegation()),
        ));
        tokio::spawn(serve(listener, runner, ServerCaps::default()));
        Daemon {
            path,
            _dir: dir,
            _e: e,
        }
    }

    pub(super) struct Conn {
        rd: BufReader<OwnedReadHalf>,
        wr: OwnedWriteHalf,
    }

    impl Daemon {
        pub(super) async fn connect(&self) -> Conn {
            let s = UnixStream::connect(&self.path).await.unwrap();
            let (r, w) = s.into_split();
            Conn {
                rd: BufReader::new(r),
                wr: w,
            }
        }
    }

    impl Conn {
        pub(super) async fn send(&mut self, v: Value) {
            let mut b = serde_json::to_vec(&v).unwrap();
            b.push(b'\n');
            self.wr.write_all(&b).await.unwrap();
        }
        async fn next(&mut self) -> Response {
            let mut line = Vec::new();
            tokio::time::timeout(
                Duration::from_secs(30),
                self.rd.read_until(b'\n', &mut line),
            )
            .await
            .expect("daemon answered in time")
            .unwrap();
            Response::parse(&line).expect("valid response")
        }
        pub(super) async fn exec(&mut self, code: &str, timeout_s: u64) {
            self.send(json!({"op":"exec","call_id":"c1","session_id":"s1",
                "tool":"execute_code","args":{"code":code,"timeout_s":timeout_s},
                "limits":{"timeout_s":timeout_s,"max_output":65536}}))
                .await;
        }
        /// Skips progress frames.
        pub(super) async fn frame(&mut self) -> Response {
            loop {
                match self.next().await {
                    Response::Progress { .. } => continue,
                    r => return r,
                }
            }
        }
    }

    /// A 3 s wait for the server (an approval) does not count against a
    /// 2 s compute limit.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_callback_wait_does_not_count_against_the_compute_limit() {
        let d = daemon().await;
        let mut c = d.connect().await;
        c.exec(
            "import neo_tools as h\nprint(h.read_file('a.txt'))\nprint('after')",
            2,
        )
        .await;
        let (cb_id, tool, args) = match c.frame().await {
            Response::Callback {
                call_id,
                cb_id,
                tool,
                args,
            } => {
                assert_eq!(call_id, "c1");
                (cb_id, tool, args)
            }
            other => panic!("expected callback, got {other:?}"),
        };
        assert_eq!(
            (tool.as_str(), args),
            ("read_file", json!({"path": "a.txt"}))
        );
        tokio::time::sleep(Duration::from_secs(3)).await;
        c.send(json!({"op":"callback_result","call_id":"c1","cb_id":cb_id,
            "ok":true,"content":"data"}))
            .await;
        match c.frame().await {
            Response::Result { ok, content, .. } => {
                assert!(ok, "{content}");
                assert!(content.starts_with("data\nafter\n"), "{content}");
                assert!(content.contains("[tool calls: 1]"), "{content}");
            }
            other => panic!("expected result, got {other:?}"),
        }
    }

    /// The daemon enforces the allowlist and the 50-call cap itself, even
    /// for a script that bypasses the module's own checks.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_daemon_enforces_the_allowlist_and_the_cap_itself() {
        let d = daemon().await;
        let mut c = d.connect().await;
        c.exec(
            "import neo_tools as h\n\
             for t in ('execute_code', 'delegate_task', 'clarify', 'list_dir'):\n    \
                 try:\n        h._call(t, {})\n    \
                 except h.ToolError as e:\n        print('refused', t, e)\n\
             h._calls = -1000  # bypass the module's own cap\n\
             n = 0\n\
             for i in range(60):\n    \
                 try:\n        h.read_file(str(i))\n        n += 1\n    \
                 except h.ToolError as e:\n        print('stopped at', i, e)\n        break\n\
             print('served', n)",
            60,
        )
        .await;
        let mut callbacks = 0;
        let content = loop {
            match c.frame().await {
                Response::Callback { cb_id, tool, .. } => {
                    assert_eq!(tool, "read_file");
                    callbacks += 1;
                    c.send(json!({"op":"callback_result","call_id":"c1","cb_id":cb_id,
                        "ok":true,"content":"x"}))
                        .await;
                }
                Response::Result { content, .. } => break content,
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(callbacks, 50, "{content}");
        for t in ["execute_code", "delegate_task", "clarify", "list_dir"] {
            assert!(
                content.contains(&format!("refused {t} tool_not_allowed")),
                "{content}"
            );
        }
        assert!(
            content.contains("stopped at 50 tool_call_limit"),
            "{content}"
        );
        assert!(content.contains("served 50"), "{content}");
    }

    /// A server error becomes a `ToolError` the script can catch.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_refused_callback_is_a_tool_error_in_the_script() {
        let d = daemon().await;
        let mut c = d.connect().await;
        c.exec(
            "import neo_tools as h\n\
             try:\n    h.write_file('x', 'y')\n\
             except h.ToolError as e:\n    print('caught:', e)\n\
             print('went on')",
            30,
        )
        .await;
        let Response::Callback { cb_id, .. } = c.frame().await else {
            panic!("expected callback")
        };
        c.send(json!({"op":"callback_result","call_id":"c1","cb_id":cb_id,
            "ok":false,"content":"denied by the user"}))
            .await;
        match c.frame().await {
            Response::Result { ok, content, .. } => {
                assert!(ok, "{content}");
                assert!(
                    content.contains("caught: denied by the user\nwent on"),
                    "{content}"
                );
            }
            other => panic!("expected result, got {other:?}"),
        }
    }
}

#[cfg(target_os = "linux")]
mod cpu_budget {
    use std::time::{Duration, Instant};

    use neo_tools::wire::Response;
    use serde_json::json;

    use super::privileged::daemon;

    /// The bypass of the paused compute clock: a thread keeps a nested call
    /// outstanding at all times while the main thread spins. The CPU budget
    /// of the call cgroup stops it near `timeout_s`.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_thread_on_callbacks_does_not_stretch_the_cpu_budget() {
        let d = daemon().await;
        let mut c = d.connect().await;
        let start = Instant::now();
        c.exec(
            "import threading, neo_tools as h\n\
             def keep_waiting():\n    \
                 while True:\n        \
                     try:\n            h.shell_exec('sleep 1')\n        \
                     except h.ToolError:\n            return\n\
             threading.Thread(target=keep_waiting, daemon=True).start()\n\
             while True:\n    pass",
            2,
        )
        .await;
        let run = async {
            loop {
                match c.frame().await {
                    // A slow server: each nested call takes 1 s.
                    Response::Callback { cb_id, .. } => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        c.send(json!({"op":"callback_result","call_id":"c1","cb_id":cb_id,
                            "ok":true,"content":"done"}))
                            .await;
                    }
                    // The kill abandons the nested call still waiting.
                    Response::CallbackCancel { .. } => {}
                    Response::Result { ok, content, .. } => break (ok, content),
                    other => panic!("unexpected {other:?}"),
                }
            }
        };
        let (ok, content) = tokio::time::timeout(Duration::from_secs(20), run)
            .await
            .expect("the CPU budget did not stop the script");
        let took = start.elapsed();
        assert!(!ok);
        assert!(
            content.contains("[killed: CPU time limit of 2 s reached]"),
            "{content}"
        );
        assert!(took < Duration::from_secs(8), "{took:?}");
    }
}
