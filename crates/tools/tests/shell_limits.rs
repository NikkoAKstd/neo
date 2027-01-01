//! `shell_exec` limits. The confinement tests need a privileged Linux
//! container with cgroup v2 delegated to the test process; they are
//! `#[ignore]`d elsewhere and run by `scripts/linux-test.sh --privileged`.

use std::sync::Arc;

use neo_tools::daemon::shell::{ShellArgs, ShellRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::wire::Limits;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn args(command: &str, timeout_s: u64) -> ShellArgs {
    ShellArgs {
        command: command.to_string(),
        timeout_s: Some(timeout_s),
    }
}

fn limits(timeout_s: u64) -> Limits {
    Limits {
        timeout_s,
        max_output: 64 * 1024,
    }
}

/// Without a usable delegated cgroup the command never runs.
#[tokio::test]
async fn without_a_delegated_cgroup_shell_exec_refuses_to_run() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws, 1 << 20).unwrap());
    let runner = ShellRunner::new(root, ws.clone(), None);
    let (tx, _rx) = mpsc::channel(8);
    let marker = tmp.path().join("ran");
    let cmd = format!("touch '{}'", marker.display());
    let e = runner
        .run("s1", args(&cmd, 5), limits(5), CancellationToken::new(), tx)
        .await
        .unwrap_err();
    assert!(e.contains("cgroup"), "{e}");
    assert!(!marker.exists(), "the command ran unconfined");
}

#[cfg(target_os = "linux")]
mod privileged {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use std::time::{Duration, Instant};

    use neo_core::call_limits::CallLimits;
    use neo_tools::daemon::cgroup::{Cgroup, CgroupLimits, Delegation, CGROUP_MOUNT};
    use neo_tools::daemon::server::{CallCtx, ExecCall};
    use neo_tools::daemon::shell::{ShellExit, ShellResult, ShellRunner, Spawn};
    use neo_tools::daemon::workspace::WorkspaceRoot;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use super::{args, limits};

    /// The test process plays the daemon: it moves into a cgroup of its own
    /// (prepared by `scripts/linux-test.sh --privileged`), then into its
    /// `supervisor` child, once for the whole binary.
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

    struct Env {
        _tmp: tempfile::TempDir,
        dir: PathBuf,
        runner: ShellRunner,
    }

    fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
        let runner = ShellRunner::new(root, ws.clone(), Some(delegation()));
        Env {
            dir: ws.join("s1"),
            _tmp: tmp,
            runner,
        }
    }

    impl Env {
        async fn run(&self, cmd: &str, timeout_s: u64) -> ShellResult {
            let (tx, _rx) = mpsc::channel(64);
            self.runner
                .run(
                    "s1",
                    args(cmd, timeout_s),
                    limits(timeout_s),
                    CancellationToken::new(),
                    tx,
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

    /// Gone, a zombie nobody reaped (the container's init may not reap), or
    /// past the point of no return (`PF_EXITING`, set by the SIGKILL): a
    /// killed process leaves its cgroup in `do_exit` before it turns zombie,
    /// so it can be in that state once its emptied cgroup is removed. It
    /// never runs user code again.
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
        let deadline = Instant::now() + Duration::from_secs(5);
        while !path.exists() {
            assert!(
                Instant::now() < deadline,
                "{} never appeared",
                path.display()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// A child, and a grandchild in a new session, both sleeping; their pids
    /// go to `c.pid` and `gc.pid`.
    const FAMILY: &str = "(setsid sh -c 'echo $$ > gc.tmp; mv gc.tmp gc.pid; exec sleep 1000' &); \
                          sleep 1000 & echo $! > c.tmp; mv c.tmp c.pid; wait";

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_daemon_runs_in_a_supervisor_cgroup() {
        let d = delegation();
        let own = std::fs::read_to_string("/proc/self/cgroup").unwrap();
        assert!(own.trim_end().ends_with("/supervisor"), "{own}");
        let ctl = std::fs::read_to_string(d.base().join("cgroup.subtree_control")).unwrap();
        for c in ["memory", "pids", "cpu"] {
            assert!(ctl.split_whitespace().any(|x| x == c), "{ctl}");
        }
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn runs_in_the_workspace_with_stderr_merged_and_exit_code() {
        let e = env();
        let r = e.run("pwd; echo oops >&2; exit 3", 10).await;
        assert_eq!(r.exit, ShellExit::Code(3));
        assert!(
            r.content.contains(&e.dir.display().to_string()),
            "{}",
            r.content
        );
        assert!(r.content.contains("oops"), "{}", r.content);
        assert!(!r.truncated);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn output_is_capped_at_64k_keeping_start_and_end() {
        let e = env();
        let r = e.run("seq 1 200000", 30).await;
        assert_eq!(r.exit, ShellExit::Code(0));
        assert!(r.truncated);
        assert!(r.content.len() <= 64 * 1024, "{}", r.content.len());
        assert!(r.content.starts_with("1\n2\n3\n"), "{}", &r.content[..20]);
        let tail = &r.content[r.content.len() - 200..];
        assert!(tail.contains("199999\n200000\n"), "{tail}");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn wall_clock_limit_kills_the_whole_group() {
        let e = env();
        let start = Instant::now();
        let r = e.run(FAMILY, 1).await;
        assert_eq!(r.exit, ShellExit::TimedOut);
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "{:?}",
            start.elapsed()
        );
        assert!(dead(e.pid("c.pid")), "child survived");
        assert!(dead(e.pid("gc.pid")), "grandchild survived");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn background_processes_do_not_outlive_the_command() {
        let e = env();
        let r = e
            .run("(setsid sleep 1000 & echo $! > b.pid) ; echo started", 10)
            .await;
        assert_eq!(r.exit, ShellExit::Code(0), "{}", r.content);
        assert!(dead(e.pid("b.pid")), "background process survived");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_fork_bomb_is_stopped_by_the_tasks_limit() {
        let e = env();
        let start = Instant::now();
        let r = e.run("f(){ f | f & }; f; sleep 3; echo after", 20).await;
        assert!(start.elapsed() < Duration::from_secs(15));
        assert!(r.content.contains("process limit"), "{}", r.content);
    }

    /// `tools.limits`: the command that dies at the default limit runs with a higher one.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_limits_the_server_asks_for_apply() {
        let e = env();
        let run = |caps: Option<CallLimits>| {
            let runner = &e.runner;
            async move {
                let (tx, _rx) = mpsc::channel(64);
                let script = "x=$(head -c 200000000 /dev/zero | tr '\\0' a); echo survived; \
                              cat /sys/fs/cgroup/$(sed -n 's/^0:://p' /proc/self/cgroup)/pids.max";
                let args = ["-c".to_string(), script.to_string()];
                let spawn = Spawn::Program {
                    program: "/bin/sh",
                    args: &args,
                    env: &[],
                };
                let cancel = CancellationToken::new();
                runner
                    .run_program("s1", spawn, caps.as_ref(), super::limits(60), cancel, tx)
                    .await
                    .unwrap()
            }
        };
        let r = run(None).await;
        assert!(!r.content.contains("survived"), "{}", r.content);
        assert!(
            r.content.contains("tools.limits.memory_mb"),
            "{}",
            r.content
        );
        let r = run(Some(CallLimits {
            memory_mb: 1024,
            processes: 300,
            cpu_percent: 0,
        }))
        .await;
        assert!(r.content.contains("survived\n300"), "{}", r.content);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_memory_overrun_is_killed() {
        let e = env();
        let r = e
            .run(
                "x=$(head -c 400000000 /dev/zero | tr '\\0' a); echo survived",
                60,
            )
            .await;
        assert!(!r.content.contains("survived"), "{}", r.content);
        assert!(r.content.contains("memory limit"), "{}", r.content);
        assert!(
            matches!(r.exit, ShellExit::Signal(9)),
            "{:?} {}",
            r.exit,
            r.content
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn cancel_kills_the_whole_group() {
        let e = env();
        let cancel = CancellationToken::new();
        let (tx, _rx) = mpsc::channel(64);
        let start = Instant::now();
        let call = e
            .runner
            .run("s1", args(FAMILY, 60), limits(60), cancel.clone(), tx);
        let gc = e.dir.join("gc.pid");
        let c = e.dir.join("c.pid");
        let canceller = async {
            wait_for(&gc).await;
            wait_for(&c).await;
            cancel.cancel();
        };
        let (r, ()) = tokio::join!(call, canceller);
        let r = r.unwrap();
        assert_eq!(r.exit, ShellExit::Cancelled);
        assert!(start.elapsed() < Duration::from_secs(10));
        assert!(dead(e.pid("c.pid")), "child survived");
        assert!(dead(e.pid("gc.pid")), "grandchild survived");
    }

    /// The daemon gives up on a call (or its task is aborted): the future is
    /// dropped mid-run and must take the processes with it.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_dropped_call_kills_the_whole_group() {
        let e = env();
        let (tx, _rx) = mpsc::channel(64);
        let gc = e.dir.join("gc.pid");
        let call = e.runner.run(
            "s1",
            args(FAMILY, 60),
            limits(60),
            CancellationToken::new(),
            tx,
        );
        tokio::select! {
            _ = call => panic!("the call ended by itself"),
            _ = async { wait_for(&gc).await; wait_for(&e.dir.join("c.pid")).await } => {}
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while !(dead(e.pid("c.pid")) && dead(e.pid("gc.pid"))) {
            assert!(Instant::now() < deadline, "processes survived the drop");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// A daemon killed mid-call leaves its call cgroup behind; the next
    /// start kills and removes it.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_restart_reaps_the_calls_of_a_dead_daemon() {
        let base = delegation().base().join("restart-test");
        std::fs::create_dir_all(&base).unwrap();
        Delegation::at(&base).unwrap();
        let stale = Cgroup::create(&base, "call-stale", &CgroupLimits::default()).unwrap();
        let mut sleeper = std::process::Command::new("sleep")
            .arg("1000")
            .spawn()
            .unwrap();
        std::fs::write(stale.procs_file(), sleeper.id().to_string()).unwrap();

        Delegation::at(&base).expect("restart");
        assert!(!stale.path().exists(), "stale call cgroup kept");
        let status = sleeper.wait().unwrap();
        assert!(!status.success(), "the stale process was not killed");
        std::fs::remove_dir(&base).unwrap();
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_environment_is_exactly_the_whitelist() {
        let e = env();
        let r = e.run("tr '\\0' '\\n' < /proc/$$/environ", 10).await;
        let keys: BTreeSet<&str> = r
            .content
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('['))
            .map(|l| l.split('=').next().unwrap())
            .collect();
        assert_eq!(
            keys,
            // `NEO_TOOL_SANDBOX`: the marker that tells a program it runs in a tool shell (`neo_core::SANDBOX_ENV`).
            BTreeSet::from(["HOME", "LANG", "PATH", neo_core::SANDBOX_ENV]),
            "{}",
            r.content
        );
        assert!(
            r.content.contains(&format!("HOME={}", e.dir.display())),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn no_descriptor_is_inherited() {
        let e = env();
        // A descriptor without close-on-exec in the daemon must not leak.
        // SAFETY: plain descriptor calls on fd 1 and the new descriptor.
        let leaky = unsafe { libc::dup(1) };
        assert!(leaky > 2);
        let r = e.run("ls /proc/$$/fd", 10).await;
        unsafe { libc::close(leaky) };
        let fds: Vec<&str> = r.content.lines().filter(|l| !l.starts_with('[')).collect();
        assert_eq!(fds, ["0", "1", "2"], "{}", r.content);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn stdin_is_closed() {
        let e = env();
        let start = Instant::now();
        let r = e.run("read x; echo \"rc=$?\"; cat; echo end", 10).await;
        assert_eq!(r.exit, ShellExit::Code(0), "{}", r.content);
        assert!(r.content.contains("rc=1"), "{}", r.content);
        assert!(r.content.contains("end"), "{}", r.content);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn non_utf8_bytes_are_replaced() {
        let e = env();
        let r = e.run("printf 'a\\377\\376b\\n'", 10).await;
        assert!(r.content.contains("a\u{FFFD}\u{FFFD}b"), "{:?}", r.content);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn progress_comes_in_small_rate_limited_chunks() {
        let e = env();
        let (tx, mut rx) = mpsc::channel(64);
        let start = Instant::now();
        let r = e
            .runner
            .run(
                "s1",
                args("for i in 1 2 3 4 5 6; do seq 1 3000; sleep 0.2; done", 20),
                limits(20),
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();
        let elapsed = start.elapsed().as_secs_f64();
        assert_eq!(r.exit, ShellExit::Code(0));
        let mut chunks = Vec::new();
        while let Ok(c) = rx.try_recv() {
            chunks.push(c);
        }
        assert!(chunks.len() >= 2, "{}", chunks.len());
        assert!(chunks.iter().all(|c| c.len() <= 4096));
        assert!(
            (chunks.len() as f64) <= elapsed * 10.0 + 1.0,
            "{} chunks in {elapsed}s",
            chunks.len()
        );
    }

    /// An environment whose `cgroup.kill` writes fail (test seam).
    fn env_with_failing_kill() -> Env {
        let mut e = env();
        e.runner.inject_cgroup_kill_failure();
        e
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_failed_cgroup_kill_on_timeout_still_stops_the_whole_group_in_time() {
        let e = env_with_failing_kill();
        let start = Instant::now();
        let r = tokio::time::timeout(Duration::from_secs(15), e.run(FAMILY, 1))
            .await
            .expect("the call never ended");
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(r.exit, ShellExit::TimedOut);
        assert!(!r.contained);
        assert!(
            r.content.contains("[could not stop every process"),
            "{}",
            r.content
        );
        assert!(dead(e.pid("c.pid")), "child survived");
        assert!(dead(e.pid("gc.pid")), "grandchild survived");
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_failed_cgroup_kill_on_cancel_still_stops_the_whole_group_in_time() {
        let e = env_with_failing_kill();
        let cancel = CancellationToken::new();
        let (tx, _rx) = mpsc::channel(64);
        let start = Instant::now();
        let call = e
            .runner
            .run("s1", args(FAMILY, 60), limits(60), cancel.clone(), tx);
        let canceller = async {
            wait_for(&e.dir.join("gc.pid")).await;
            wait_for(&e.dir.join("c.pid")).await;
            cancel.cancel();
        };
        let (r, ()) = tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(call, canceller)
        })
        .await
        .expect("the call never ended");
        let r = r.unwrap();
        assert!(start.elapsed() < Duration::from_secs(12));
        assert_eq!(r.exit, ShellExit::Cancelled);
        assert!(!r.contained);
        assert!(dead(e.pid("c.pid")), "child survived");
        assert!(dead(e.pid("gc.pid")), "grandchild survived");
    }

    /// On a normal end the cgroup kill takes the background processes; when
    /// it fails the call must not report success.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_failed_cgroup_kill_on_a_normal_end_fails_the_call() {
        let e = env_with_failing_kill();
        let r = e
            .run("(setsid sleep 1000 & echo $! > b.pid) ; echo started", 10)
            .await;
        assert_eq!(r.exit, ShellExit::Code(0), "{}", r.content);
        assert!(!r.contained);
        assert!(
            r.content.contains("[could not stop every process"),
            "{}",
            r.content
        );
        assert!(dead(e.pid("b.pid")), "background process survived");

        // Through the tool interface: a failure, not a success.
        let (tx, _rx) = mpsc::channel(64);
        let out = e
            .runner
            .exec(
                ExecCall {
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 0,
                    call_id: "c1".into(),
                    session_id: "s1".into(),
                    tool: "shell_exec".into(),
                    args: serde_json::json!({"command": "echo hi"}),
                    limits: limits(10),
                },
                CallCtx {
                    cancel: CancellationToken::new(),
                    progress: tx,
                    callbacks: neo_tools::daemon::server::CallbackPort::detached(),
                },
            )
            .await
            .unwrap();
        assert!(!out.ok, "{}", out.content);
        assert!(out.content.contains("[could not stop every process"));
    }

    /// The happy path still reports a contained call.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_normal_call_is_contained() {
        let r = env().run("echo hi", 10).await;
        assert!(r.contained);
        assert!(!r.content.contains("could not stop"), "{}", r.content);
    }

    // --- `cli_run`: a program run without a shell, with declared variables --------------------

    impl Env {
        async fn program(&self, program: &str, args: &[&str], env: &[(&str, &str)]) -> ShellResult {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let env: Vec<(String, String)> = env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            let (tx, _rx) = mpsc::channel(64);
            self.runner
                .run_program(
                    "s1",
                    Spawn::Program {
                        program,
                        args: &args,
                        env: &env,
                    },
                    None,
                    super::limits(10),
                    CancellationToken::new(),
                    tx,
                )
                .await
                .unwrap()
        }
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_program_sees_its_declared_variables_and_the_base_environment_only() {
        let e = env();
        let r = e
            .program("/usr/bin/env", &[], &[("GH_TOKEN", "ghp_canary_123456")])
            .await;
        let keys: BTreeSet<&str> = r
            .content
            .lines()
            .filter(|l| !l.is_empty() && !l.starts_with('['))
            .map(|l| l.split('=').next().unwrap())
            .collect();
        assert_eq!(
            keys,
            BTreeSet::from(["GH_TOKEN", "HOME", "LANG", "PATH", neo_core::SANDBOX_ENV]),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_shell_never_sees_the_variables_of_a_previous_program() {
        let e = env();
        let _ = e
            .program("/usr/bin/env", &[], &[("GH_TOKEN", "ghp_canary_123456")])
            .await;
        let r = e.run("tr '\\0' '\\n' < /proc/$$/environ; cat /proc/*/environ 2>/dev/null | tr '\\0' '\\n'", 10).await;
        assert!(!r.content.contains("ghp_canary_123456"), "{}", r.content);
        assert!(!r.content.contains("GH_TOKEN"), "{}", r.content);
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn arguments_are_never_interpreted_by_a_shell() {
        let e = env();
        let marker = e.dir.join("pwned");
        let hostile = format!("$(touch {m}); `touch {m}`; touch {m}", m = marker.display());
        let r = e.program("/bin/echo", &[&hostile, "$HOME"], &[]).await;
        assert!(!marker.exists(), "an argument was interpreted by a shell");
        assert!(
            r.content.contains("$(touch") && r.content.contains("$HOME"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn nothing_of_a_program_call_outlives_it() {
        let e = env();
        // the program detaches nothing: `sleep` is killed with its cgroup when the call times out
        let (tx, _rx) = mpsc::channel(8);
        let r = e
            .runner
            .run_program(
                "s1",
                Spawn::Program {
                    program: "/bin/sleep",
                    args: &["30".to_string()],
                    env: &[],
                },
                None,
                super::limits(1),
                CancellationToken::new(),
                tx,
            )
            .await
            .unwrap();
        assert_eq!(r.exit, ShellExit::TimedOut);
        assert!(r.contained, "{}", r.content);
    }

    // ------------------------------------------------------------ network policy

    use neo_core::netpolicy::{NetMode, NetSettings};

    fn net(mode: NetMode, allow: &[&str]) -> NetSettings {
        NetSettings {
            mode,
            allow: allow.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    async fn run_net(e: &Env, cmd: &str, n: &NetSettings) -> ShellResult {
        let (tx, _rx) = mpsc::channel(64);
        e.runner
            .run_in_net(
                "s1",
                args(cmd, 20),
                None,
                Some(n),
                limits(20),
                CancellationToken::new(),
                tx,
                &Default::default(),
            )
            .await
            .unwrap()
    }

    /// `deny`: the command runs in an empty network namespace (only `lo`).
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn network_deny_leaves_only_an_empty_loopback() {
        let e = env();
        let r = run_net(&e, "cat /proc/net/dev", &net(NetMode::Deny, &[])).await;
        assert_eq!(r.exit, ShellExit::Code(0), "{}", r.content);
        let ifaces = r
            .content
            .lines()
            .filter(|l| l.contains(':') && !l.contains("Inter"))
            .count();
        assert_eq!(ifaces, 1, "{}", r.content);
        assert!(!r.content.contains("HTTPS_PROXY"));
    }

    /// `allowlist`: the proxy variables are set and the only way out is the daemon's proxy.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn network_allowlist_goes_through_the_filtering_proxy() {
        let e = env();
        let script = "import socket;s=socket.create_connection(('127.0.0.53',3128),timeout=5);\
                      s.sendall(b'CONNECT evil.example:443 HTTP/1.1\\r\\n\\r\\n');print(s.recv(100).decode().split(chr(13))[0])";
        let cmd = format!("echo proxy=$HTTPS_PROXY; python3 -c \"{script}\"");
        let r = run_net(&e, &cmd, &net(NetMode::Allowlist, &["pypi.org"])).await;
        assert!(
            r.content.contains("proxy=http://127.0.0.53:3128"),
            "{}",
            r.content
        );
        assert!(r.content.contains("403"), "{}", r.content);
    }

    /// The daemon's ceiling wins over what the server asks for.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn the_ceiling_of_the_daemon_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
        let runner = ShellRunner::new(root, ws.clone(), Some(delegation()))
            .with_network_ceiling(net(NetMode::Deny, &[]));
        let (tx, _rx) = mpsc::channel(64);
        let r = runner
            .run_in_net(
                "s1",
                args("echo proxy=$HTTPS_PROXY; cat /proc/net/dev", 20),
                None,
                Some(&NetSettings::default()),
                limits(20),
                CancellationToken::new(),
                tx,
                &Default::default(),
            )
            .await
            .unwrap();
        assert!(!r.content.contains("proxy=http"), "{}", r.content);
        let ifaces = r
            .content
            .lines()
            .filter(|l| l.contains(':') && !l.contains("Inter"))
            .count();
        assert_eq!(ifaces, 1, "{}", r.content);
    }

    /// `compact`: the command runs in the form rtk gave it, in the same confinement; without the
    /// flag nothing changes; a plain `rtk recall` runs our rtk without a shell, or nothing.
    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn only_a_compact_call_goes_through_rtk() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        let rtk = dir.path().join("rtk");
        std::fs::write(
            &rtk,
            "#!/bin/sh\ncase $1 in\nrewrite) [ \"$3\" = 'make all' ] && echo 'rtk make all' && exit 3; exit 1 ;;\n\
             *) echo \"short($RTK_TELEMETRY_DISABLED): $*\"; exit 7 ;;\nesac\n",
        )
        .unwrap();
        std::fs::set_permissions(&rtk, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        let mut e = env();
        let bare = env();
        e.runner = e
            .runner
            .with_compactor(neo_tools::daemon::compact::Compactor::at(dir.path()));
        async fn exec(runner: &ShellRunner, args: serde_json::Value) -> String {
            let (tx, _rx) = mpsc::channel(64);
            let call = ExecCall {
                env_secrets: Default::default(),
                env_vars: Default::default(),
                connection: 0,
                call_id: "c1".into(),
                session_id: "s1".into(),
                tool: "shell_exec".into(),
                args,
                limits: limits(10),
            };
            let ctx = CallCtx {
                cancel: CancellationToken::new(),
                progress: tx,
                callbacks: neo_tools::daemon::server::CallbackPort::detached(),
            };
            runner.exec(call, ctx).await.unwrap().content
        }
        let on = |c: &str| serde_json::json!({"command": c, "compact": true});
        let out = exec(&e.runner, on("make all")).await;
        assert!(out.contains("short(1): make all"), "{out}");
        assert!(out.contains("[exit code 7]"), "{out}");
        let out = exec(&e.runner, on("echo \"a  b\"; exit 3")).await;
        assert!(
            out.contains("a  b") && out.contains("[exit code 3]"),
            "{out}"
        );
        let out = exec(&e.runner, on("rtk recall 70225f44 --full")).await;
        assert!(out.contains("short(1): recall 70225f44 --full"), "{out}");
        // Without the flag, rtk is not even in the `PATH`.
        let plain = serde_json::json!({"command": "command -v rtk || echo absent"});
        let out = exec(&e.runner, plain).await;
        assert!(out.contains("absent"), "{out}");
        // A daemon without rtk: ordinary commands run, a recall does not.
        let out = exec(&bare.runner, on("echo whole")).await;
        assert!(out.contains("whole"), "{out}");
        let out = exec(&bare.runner, on("rtk recall 70225f44")).await;
        assert!(out.contains("not installed"), "{out}");
    }
}
