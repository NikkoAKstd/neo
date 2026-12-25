//! The engine daemon (`neo-toolrunner --engine`): external harnesses as processes of their own uid,
//! behind a pipe of stdout lines. These tests use `Confinement::UnconfinedForTests` (no cgroup), so they
//! run anywhere on unix; the cgroup and uid separation are covered by the unit files and the
//! privileged script, not here.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use neo_core::roots::{RootMode, RootSpec};
use neo_tools::daemon::engine::{serve_engine_for, EngineDaemon, EngineOptions};
use neo_tools::daemon::mcp::Confinement;
use neo_tools::engine_client::{start, EngineCwd, EngineEvent, EngineLimits, EngineSpec};
use tokio::net::UnixListener;

const MIB: u64 = 1024 * 1024;

struct Fixture {
    dir: tempfile::TempDir,
    socket: PathBuf,
    bin: PathBuf,
    shared: PathBuf,
}

fn script(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

async fn fixture(max_live: usize) -> Fixture {
    let dir = tempfile::Builder::new().prefix("he").tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let bin = base.join("bin");
    let shared = base.join("shared");
    let ro = base.join("ro");
    for d in [&bin, &shared, &ro] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::create_dir(shared.join("sub")).unwrap();
    std::os::unix::fs::symlink("/", shared.join("escape")).unwrap();
    script(
        &bin,
        "echoer",
        "echo one; echo \"two $FOO\"; pwd; echo \"$HOME\"",
    );
    script(&bin, "reader", "cat");
    script(&bin, "sleeper", "echo started; exec sleep 30");
    script(&bin, "envdump", "env | sort");
    script(&bin, "failing", "echo oops >&2; exit 3");
    let mut opts = EngineOptions::new(base.join("state"));
    opts.max_live = max_live;
    opts.stop_grace = Duration::from_secs(1);
    opts.path_dirs = vec![bin.clone()];
    opts.roots = vec![
        RootSpec {
            name: "shared".into(),
            path: shared.to_string_lossy().into(),
            mode: RootMode::Rw,
        },
        RootSpec {
            name: "ro".into(),
            path: ro.to_string_lossy().into(),
            mode: RootMode::Ro,
        },
    ];
    let d = EngineDaemon::new(opts, Confinement::UnconfinedForTests).unwrap();
    let socket = base.join("e.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    tokio::spawn(serve_engine_for(listener, Arc::new(d), None));
    Fixture {
        dir,
        socket,
        bin,
        shared,
    }
}

fn spec(program: &str, cwd: EngineCwd) -> EngineSpec {
    EngineSpec {
        run: "r1".into(),
        program: program.into(),
        args: vec![],
        env: BTreeMap::new(),
        cwd,
        stdin: None,
        limits: EngineLimits {
            memory_max_bytes: 512 * MIB,
            tasks_max: 256,
            timeout_secs: 60,
            nice: 0,
        },
    }
}

fn ws(s: &str) -> EngineCwd {
    EngineCwd::Workspace { session: s.into() }
}

async fn collect(run: &mut neo_tools::engine_client::EngineRun) -> (Vec<String>, EngineEvent) {
    let mut lines = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(20), run.next())
            .await
            .expect("the run ends")
        {
            Some(EngineEvent::Line(l)) => lines.push(l),
            Some(other) => return (lines, other),
            None => panic!("stream ended without Exited"),
        }
    }
}

#[tokio::test]
async fn a_run_streams_its_lines_in_the_private_workspace() {
    let f = fixture(1).await;
    let mut s = spec("echoer", ws("sess-1"));
    s.env.insert("FOO".into(), "bar".into());
    let mut run = start(&f.socket, s).await.unwrap();
    let (lines, end) = collect(&mut run).await;
    assert_eq!(lines[0], "one");
    assert_eq!(lines[1], "two bar");
    assert!(lines[2].ends_with("/state/workspaces/sess-1"), "{lines:?}");
    assert!(lines[3].ends_with("/state/home"), "{lines:?}");
    match end {
        EngineEvent::Exited(e) => assert_eq!(e.code, Some(0)),
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn the_environment_is_exactly_the_daemons_plus_the_request() {
    let f = fixture(1).await;
    let mut s = spec("envdump", ws("e"));
    s.env.insert("API_TOKEN".into(), "t0ken".into());
    let mut run = start(&f.socket, s).await.unwrap();
    let (lines, _) = collect(&mut run).await;
    let names: Vec<&str> = lines
        .iter()
        .filter_map(|l| l.split('=').next())
        .filter(|n| !matches!(*n, "PWD" | "SHLVL" | "_" | "OLDPWD"))
        .collect();
    assert_eq!(
        names,
        ["API_TOKEN", "HOME", "LANG", "PATH", "TMPDIR"],
        "{lines:?}"
    );
}

#[tokio::test]
async fn stdin_is_written_then_closed() {
    let f = fixture(1).await;
    let mut s = spec("reader", ws("in"));
    s.stdin = Some("hello\nworld\n".into());
    let mut run = start(&f.socket, s).await.unwrap();
    let (lines, end) = collect(&mut run).await;
    assert_eq!(lines, ["hello", "world"]);
    assert!(matches!(end, EngineEvent::Exited(e) if e.code == Some(0)));
}

#[tokio::test]
async fn exit_status_and_stderr_tail_are_reported() {
    let f = fixture(1).await;
    let mut run = start(&f.socket, spec("failing", ws("x"))).await.unwrap();
    let (_, end) = collect(&mut run).await;
    match end {
        EngineEvent::Exited(e) => {
            assert_eq!(e.code, Some(3));
            assert!(e.stderr_tail.contains("oops"));
            assert!(!e.timed_out);
        }
        o => panic!("{o:?}"),
    }
}

#[tokio::test]
async fn a_declared_read_write_root_is_the_working_folder() {
    let f = fixture(1).await;
    let cwd = EngineCwd::Root {
        name: "shared".into(),
        rel: "sub".into(),
    };
    let mut run = start(&f.socket, spec("echoer", cwd)).await.unwrap();
    let (lines, _) = collect(&mut run).await;
    assert_eq!(Path::new(&lines[2]), f.shared.join("sub"));
}

async fn refused(f: &Fixture, program: &str, cwd: EngineCwd) -> String {
    match start(&f.socket, spec(program, cwd)).await {
        Err(code) => code,
        Ok(_) => panic!("the start was accepted"),
    }
}

#[tokio::test]
async fn the_working_folder_is_decided_by_the_daemon() {
    let f = fixture(1).await;
    let root = |name: &str, rel: &str| EngineCwd::Root {
        name: name.into(),
        rel: rel.into(),
    };
    assert_eq!(
        refused(&f, "echoer", root("ro", "")).await,
        "engine_root_readonly"
    );
    assert_eq!(
        refused(&f, "echoer", root("nope", "")).await,
        "engine_bad_cwd"
    );
    assert_eq!(
        refused(&f, "echoer", root("shared", "../")).await,
        "engine_bad_cwd"
    );
    assert_eq!(
        refused(&f, "echoer", root("shared", "/etc")).await,
        "engine_bad_cwd"
    );
    assert_eq!(
        refused(&f, "echoer", root("shared", "missing")).await,
        "engine_bad_cwd"
    );
    // A symlink inside the root that points outside it.
    assert_eq!(
        refused(&f, "echoer", root("shared", "escape")).await,
        "engine_bad_cwd"
    );
    assert_eq!(refused(&f, "echoer", ws("../x")).await, "engine_bad_cwd");
    assert_eq!(refused(&f, "echoer", ws("")).await, "engine_bad_cwd");
}

#[tokio::test]
async fn only_a_bare_program_name_known_to_the_daemon_runs() {
    let f = fixture(1).await;
    for p in ["/bin/sh", "../bin/echoer", "a/b", ".hidden", ""] {
        assert_eq!(refused(&f, p, ws("p")).await, "engine_bad_request", "{p}");
    }
    assert_eq!(
        refused(&f, "does-not-exist", ws("p")).await,
        "engine_unknown_program"
    );
    // `LD_PRELOAD` and `PATH` cannot be injected.
    for k in ["LD_PRELOAD", "PATH", "HOME"] {
        let mut s = spec("echoer", ws("p"));
        s.env.insert(k.into(), "/x".into());
        assert_eq!(
            start(&f.socket, s).await.err().as_deref(),
            Some("engine_bad_request"),
            "{k}"
        );
    }
    let mut s = spec("echoer", ws("p"));
    s.limits.memory_max_bytes = 1;
    assert_eq!(
        start(&f.socket, s).await.err().as_deref(),
        Some("engine_bad_request")
    );
}

#[tokio::test]
async fn stopping_and_dropping_end_the_process() {
    let f = fixture(1).await;
    let mut run = start(&f.socket, spec("sleeper", ws("s"))).await.unwrap();
    assert_eq!(run.next().await, Some(EngineEvent::Line("started".into())));
    run.stop();
    let (_, end) = collect(&mut run).await;
    match end {
        EngineEvent::Exited(e) => assert!(e.signal.is_some() || e.code != Some(0), "{e:?}"),
        o => panic!("{o:?}"),
    }
    // The slot is free again: a second run starts, then dropping it frees the slot too.
    let mut again = None;
    for _ in 0..100 {
        match start(&f.socket, spec("sleeper", ws("s2"))).await {
            Ok(r) => {
                again = Some(r);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    let mut again = again.expect("the slot is freed after the first run");
    assert_eq!(
        again.next().await,
        Some(EngineEvent::Line("started".into()))
    );
    drop(again);
    let mut third = None;
    for _ in 0..100 {
        if let Ok(r) = start(&f.socket, spec("echoer", ws("s3"))).await {
            third = Some(r);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(third.is_some(), "dropping a run frees its slot");
}

#[tokio::test]
async fn the_wall_clock_limit_stops_the_run() {
    let f = fixture(1).await;
    let mut s = spec("sleeper", ws("t"));
    s.limits.timeout_secs = 1;
    let mut run = start(&f.socket, s).await.unwrap();
    let (_, end) = collect(&mut run).await;
    assert!(matches!(end, EngineEvent::Exited(e) if e.timed_out));
}

#[tokio::test]
async fn beyond_max_live_the_connection_is_refused() {
    let f = fixture(1).await;
    let _first = start(&f.socket, spec("sleeper", ws("a"))).await.unwrap();
    assert_eq!(
        start(&f.socket, spec("sleeper", ws("b")))
            .await
            .err()
            .as_deref(),
        Some("busy_connection")
    );
    let _ = (&f.dir, &f.bin);
}
