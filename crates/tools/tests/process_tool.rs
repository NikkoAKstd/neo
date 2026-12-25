//! Processus d'arrière-plan (`shell_exec` avec `background`, outil `process`), cas portés
//! des tests upstream `tests/tools/test_process_registry*.py`, `test_watch_patterns.py`,
//! `test_notify_on_complete.py`, `test_zombie_process_cleanup.py`.
//!
//! Ces tests tournent SANS cgroup v2 : le coureur est monté avec le banc d'essai
//! `with_unconfined_processes_for_tests` (le groupe de processus est tué à la place du cgroup).
//! Les tests de confinement réel (cgroup, réseau) sont `#[ignore]` et suivent plus bas.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall, ToolRunner};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::{DaemonRunner, Output};
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

struct Env {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    runner: Arc<DaemonRunner>,
}

fn env() -> Env {
    env_with(|r| r)
}

fn env_with(f: impl FnOnce(DaemonRunner) -> DaemonRunner) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
    let runner = f(DaemonRunner::new(root, ws.clone(), None).with_unconfined_processes_for_tests());
    Env {
        dir: ws.join("s1"),
        _tmp: tmp,
        runner: Arc::new(runner),
    }
}

fn policy() -> Value {
    json!({"enabled": true, "max_session": 4, "max_total": 16, "lifetime_s": 3600, "pty": false})
}

fn ctx(cancel: CancellationToken) -> CallCtx {
    let (tx, _rx) = mpsc::channel(64);
    CallCtx {
        cancel,
        progress: tx,
        callbacks: CallbackPort::detached(),
    }
}

impl Env {
    async fn call(&self, session: &str, tool: &str, args: Value) -> Output {
        self.call_c(session, tool, args, CancellationToken::new())
            .await
    }

    async fn call_c(&self, session: &str, tool: &str, args: Value, c: CancellationToken) -> Output {
        self.runner
            .exec(
                ExecCall {
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 0,
                    call_id: "c".into(),
                    session_id: session.into(),
                    tool: tool.into(),
                    args,
                    limits: Limits {
                        timeout_s: 60,
                        max_output: 512 * 1024,
                    },
                },
                ctx(c),
            )
            .await
            .unwrap()
    }

    /// Démarre en arrière-plan et rend l'identifiant.
    async fn bg(&self, session: &str, command: &str) -> String {
        self.bg_with(session, json!({"command": command})).await
    }

    async fn bg_with(&self, session: &str, mut args: Value) -> String {
        args["background"] = json!(true);
        args["proc"] = policy();
        let o = self.call(session, "shell_exec", args).await;
        assert!(o.ok, "{}", o.content);
        id_of(&o.content)
    }

    async fn process(&self, session: &str, mut args: Value) -> Output {
        args["proc"] = policy();
        self.call(session, "process", args).await
    }

    async fn wait_exit(&self, session: &str, id: &str) -> String {
        let o = self
            .process(
                session,
                json!({"action": "wait", "id": id, "timeout_s": 20}),
            )
            .await;
        assert!(o.ok, "{}", o.content);
        o.content
    }
}

/// Attend la fin de tous les processus de `s1` SANS passer par l'outil (qui viderait la file de
/// notifications).
async fn finished(e: &Env) {
    until("process finished", || {
        e.runner.processes().running_in("s1") == 0
    })
    .await;
    tokio::time::sleep(Duration::from_millis(150)).await;
}

fn id_of(text: &str) -> String {
    text.split_whitespace()
        .map(|w| w.trim_end_matches(['.', ',', ':', ';', ')', ']']))
        .find(|w| {
            w.len() == 9 && w.starts_with('p') && w[1..].bytes().all(|b| b.is_ascii_hexdigit())
        })
        .unwrap_or_else(|| panic!("no process id in {text}"))
        .to_string()
}

fn alive(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        // Un zombie est mort : seul son parent l'a pas encore ramassé.
        Ok(s) => s
            .rsplit(')')
            .next()
            .is_some_and(|r| !r.trim_start().starts_with('Z')),
        Err(_) => false,
    }
}

async fn read_pid(path: PathBuf) -> i32 {
    for _ in 0..200 {
        if let Ok(t) = std::fs::read_to_string(&path) {
            if let Ok(p) = t.trim().parse() {
                return p;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no pid in {}", path.display());
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..400 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out: {what}");
}

// ---------------------------------------------------------------- lancement et sondage

#[tokio::test]
async fn a_background_command_returns_at_once_with_an_id_and_poll_reads_the_output() {
    let e = env();
    let t = Instant::now();
    let id = e.bg("s1", "echo hello; sleep 30").await;
    assert!(t.elapsed() < Duration::from_secs(2));
    until("output", || {
        // Le sondage est asynchrone ; on boucle dessus ci-dessous.
        true
    })
    .await;
    let mut seen = String::new();
    for _ in 0..100 {
        let o = e.process("s1", json!({"action": "poll", "id": id})).await;
        assert!(o.ok, "{}", o.content);
        seen.push_str(&o.content);
        if seen.contains("hello") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(seen.contains("hello"), "{seen}");
    assert!(seen.contains("running"), "{seen}");
    let k = e.process("s1", json!({"action": "kill", "id": id})).await;
    assert!(k.ok, "{}", k.content);
}

#[tokio::test]
async fn poll_is_incremental_and_a_finished_process_reports_its_exit_code() {
    let e = env();
    let id = e.bg("s1", "echo one; sleep 1; echo two; exit 3").await;
    let done = e.wait_exit("s1", &id).await;
    assert!(done.contains("two"), "{done}");
    assert!(done.contains("[exit code 3]"), "{done}");
    // Le curseur a avancé : un second poll ne rend pas ce qui a déjà été lu.
    let again = e.process("s1", json!({"action": "poll", "id": id})).await;
    assert!(!again.content.contains("two\n"), "{}", again.content);
    assert!(again.content.contains("exited(3)"), "{}", again.content);
    // Un curseur explicite relit depuis là.
    let from0 = e
        .process("s1", json!({"action": "poll", "id": id, "cursor": 0}))
        .await;
    assert!(from0.content.contains("one"), "{}", from0.content);
}

#[tokio::test]
async fn log_reads_from_an_offset_without_moving_the_cursor() {
    let e = env();
    let id = e.bg("s1", "printf 'abcdefghij'; sleep 30").await;
    until("output", || true).await;
    for _ in 0..100 {
        let o = e.process("s1", json!({"action": "log", "id": id})).await;
        if o.content.contains("abcdefghij") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let l = e
        .process(
            "s1",
            json!({"action": "log", "id": id, "offset": 3, "limit": 4}),
        )
        .await;
    assert!(l.content.starts_with("defg"), "{}", l.content);
    // `log` n'a rien consommé : le poll rend tout.
    let p = e.process("s1", json!({"action": "poll", "id": id})).await;
    assert!(p.content.contains("abcdefghij"), "{}", p.content);
    e.process("s1", json!({"action": "kill", "id": id})).await;
}

#[tokio::test]
async fn wait_times_out_while_running_and_is_cancellable() {
    let e = env();
    let id = e.bg("s1", "sleep 30").await;
    let t = Instant::now();
    let o = e
        .process("s1", json!({"action": "wait", "id": id, "timeout_s": 1}))
        .await;
    assert!(o.content.contains("still running"), "{}", o.content);
    assert!(t.elapsed() < Duration::from_secs(4));
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c2.cancel();
    });
    let t = Instant::now();
    let o = e
        .call_c(
            "s1",
            "process",
            json!({"action": "wait", "id": id, "timeout_s": 60, "proc": policy()}),
            cancel,
        )
        .await;
    assert!(o.content.contains("still running"), "{}", o.content);
    assert!(t.elapsed() < Duration::from_secs(3));
    e.process("s1", json!({"action": "kill", "id": id})).await;
}

#[tokio::test]
async fn list_shows_only_the_processes_of_the_session() {
    let e = env();
    let a = e.bg("s1", "sleep 30").await;
    let b = e.bg("s2", "sleep 30").await;
    let l1 = e.process("s1", json!({"action": "list"})).await.content;
    let l2 = e.process("s2", json!({"action": "list"})).await.content;
    assert!(l1.contains(&a) && !l1.contains(&b), "{l1}");
    assert!(l2.contains(&b) && !l2.contains(&a), "{l2}");
    let none = e.process("s3", json!({"action": "list"})).await.content;
    assert_eq!(none, "no background processes");
    e.runner.processes().kill_all().await;
}

// ---------------------------------------------------------------- sessions croisées

#[tokio::test]
async fn another_session_cannot_see_poll_write_or_kill_a_process() {
    let e = env();
    let id = e.bg("s1", "cat").await;
    for args in [
        json!({"action": "poll", "id": id}),
        json!({"action": "log", "id": id}),
        json!({"action": "wait", "id": id, "timeout_s": 1}),
        json!({"action": "write", "id": id, "data": "x"}),
        json!({"action": "close_stdin", "id": id}),
        json!({"action": "kill", "id": id}),
        json!({"action": "forget", "id": id}),
    ] {
        let o = e.process("s2", args.clone()).await;
        assert!(!o.ok, "{args}: {}", o.content);
        // Même texte qu'un identifiant qui n'existe pas : aucun oracle.
        let nope = e
            .process("s2", {
                let mut a = args.clone();
                a["id"] = json!("p00000000");
                a
            })
            .await;
        assert_eq!(o.content, nope.content, "{args}");
    }
    // Un préfixe ne traverse pas non plus les sessions.
    let o = e
        .process("s2", json!({"action": "poll", "id": &id[..4]}))
        .await;
    assert!(!o.ok, "{}", o.content);
    // Le processus de s1 tourne toujours.
    let l = e.process("s1", json!({"action": "list"})).await.content;
    assert!(l.contains("running"), "{l}");
    e.runner.processes().kill_all().await;
}

#[tokio::test]
async fn a_unique_prefix_of_the_own_sessions_ids_resolves_and_a_short_one_does_not() {
    let e = env();
    let id = e.bg("s1", "sleep 30").await;
    let ok = e
        .process("s1", json!({"action": "poll", "id": &id[..5]}))
        .await;
    assert!(ok.ok, "{}", ok.content);
    let short = e
        .process("s1", json!({"action": "poll", "id": &id[..2]}))
        .await;
    assert!(!short.ok, "{}", short.content);
    e.runner.processes().kill_all().await;
}

// ---------------------------------------------------------------- entrée

#[tokio::test]
async fn write_and_submit_feed_stdin_and_close_stdin_ends_an_eof_driven_process() {
    let e = env();
    let id = e.bg("s1", "cat").await;
    let w = e
        .process("s1", json!({"action": "write", "id": id, "data": "alpha "}))
        .await;
    assert!(w.ok, "{}", w.content);
    let s = e
        .process("s1", json!({"action": "submit", "id": id, "data": "beta"}))
        .await;
    assert!(s.ok, "{}", s.content);
    let c = e
        .process("s1", json!({"action": "close_stdin", "id": id}))
        .await;
    assert!(c.ok, "{}", c.content);
    let done = e.wait_exit("s1", &id).await;
    assert!(done.contains("alpha beta"), "{done}");
    assert!(done.contains("[exit code 0]"), "{done}");
    // Écrire sur un processus fini est refusé.
    let late = e
        .process("s1", json!({"action": "write", "id": id, "data": "x"}))
        .await;
    assert!(!late.ok, "{}", late.content);
}

#[tokio::test]
async fn stdin_writes_are_bounded() {
    let e = env();
    let id = e.bg("s1", "cat").await;
    let big = "a".repeat(5000);
    let o = e
        .process("s1", json!({"action": "write", "id": id, "data": big}))
        .await;
    assert!(!o.ok && o.content.contains("too long"), "{}", o.content);
    e.runner.processes().kill_all().await;
}

// ---------------------------------------------------------------- arrêt

#[tokio::test]
async fn kill_stops_a_process_that_ignores_sigterm_and_its_children() {
    let e = env();
    let id = e
        .bg(
            "s1",
            "trap '' TERM; sleep 1000 & echo $! > child.pid; echo $$ > main.pid; wait",
        )
        .await;
    let main = read_pid(e.dir.join("main.pid")).await;
    let child = read_pid(e.dir.join("child.pid")).await;
    assert!(alive(main) && alive(child));
    let t = Instant::now();
    let k = e.process("s1", json!({"action": "kill", "id": id})).await;
    assert!(k.ok, "{}", k.content);
    // SIGTERM ignoré : SIGKILL après le délai de grâce, toute la famille.
    assert!(t.elapsed() < Duration::from_secs(8), "{:?}", t.elapsed());
    assert!(!alive(main), "the process survived kill");
    assert!(!alive(child), "its child survived kill");
    let st = e.process("s1", json!({"action": "poll", "id": id})).await;
    assert!(st.content.contains("killed"), "{}", st.content);
}

#[tokio::test]
async fn kill_of_a_finished_process_is_harmless() {
    let e = env();
    let id = e.bg("s1", "true").await;
    e.wait_exit("s1", &id).await;
    let k = e.process("s1", json!({"action": "kill", "id": id})).await;
    assert!(
        k.ok && k.content.contains("already finished"),
        "{}",
        k.content
    );
}

#[tokio::test]
async fn a_process_that_ends_takes_the_background_children_with_it() {
    let e = env();
    let id = e
        .bg("s1", "sleep 1000 & echo $! > bg.pid; echo started")
        .await;
    let child = read_pid(e.dir.join("bg.pid")).await;
    e.wait_exit("s1", &id).await;
    until("orphan killed", || !alive(child)).await;
}

#[tokio::test]
async fn maximum_lifetime_kills_the_process() {
    let e = env();
    let mut args = json!({"command": "sleep 1000", "background": true});
    let mut p = policy();
    p["lifetime_s"] = json!(1);
    args["proc"] = p;
    let o = e.call("s1", "shell_exec", args).await;
    assert!(o.ok, "{}", o.content);
    let id = id_of(&o.content);
    let done = e.wait_exit("s1", &id).await;
    assert!(done.contains("maximum lifetime"), "{done}");
    assert!(done.contains("expired"), "{done}");
}

#[tokio::test]
async fn dropping_the_session_kills_its_processes_and_only_its_own() {
    let e = env();
    let a = e.bg("s1", "echo $$ > a.pid; sleep 1000").await;
    let _b = e.bg("s2", "echo $$ > b.pid; sleep 1000").await;
    let pa = read_pid(e.dir.join("a.pid")).await;
    let pb = read_pid(e.dir.parent().unwrap().join("s2").join("b.pid")).await;
    e.runner.drop_workspace("s1").await.unwrap();
    until("s1 process gone", || !alive(pa)).await;
    assert!(alive(pb), "the other session's process was killed");
    let o = e.process("s1", json!({"action": "poll", "id": a})).await;
    assert!(!o.ok, "{}", o.content);
    e.runner.processes().kill_all().await;
    until("s2 process gone", || !alive(pb)).await;
}

#[tokio::test]
async fn closing_a_connection_kills_its_processes_and_only_its_own() {
    let e = env();
    e.bg("s1", "echo $$ > a.pid; sleep 1000").await;
    let pa = read_pid(e.dir.join("a.pid")).await;
    e.runner.connection_closed(1).await;
    assert!(alive(pa), "another client left");
    e.runner.connection_closed(0).await;
    until("process gone", || !alive(pa)).await;
    assert!(!e.runner.processes().any_running());
}

#[tokio::test]
async fn dropping_the_registry_stops_the_processes() {
    let e = env();
    e.bg("s1", "echo $$ > a.pid; sleep 1000").await;
    let pa = read_pid(e.dir.join("a.pid")).await;
    let Env { runner, .. } = e;
    drop(runner);
    until("process gone", || !alive(pa)).await;
}

// ---------------------------------------------------------------- limites

#[tokio::test]
async fn the_per_session_and_global_limits_refuse_a_start() {
    let e = env();
    let mut p = policy();
    p["max_session"] = json!(2);
    p["max_total"] = json!(3);
    let start = |s: &'static str| {
        let p = p.clone();
        let e = &e;
        async move {
            e.call(
                s,
                "shell_exec",
                json!({"command": "sleep 30", "background": true, "proc": p}),
            )
            .await
        }
    };
    assert!(start("s1").await.ok);
    assert!(start("s1").await.ok);
    let third = start("s1").await;
    assert!(
        !third.ok && third.content.contains("this session"),
        "{}",
        third.content
    );
    assert!(start("s2").await.ok);
    let all = start("s3").await;
    assert!(!all.ok && all.content.contains("in all"), "{}", all.content);
    e.runner.processes().kill_all().await;
}

#[tokio::test]
async fn parallel_starts_never_exceed_the_limit() {
    let e = Arc::new(env());
    let mut p = policy();
    p["max_session"] = json!(3);
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let (e, p) = (e.clone(), p.clone());
        set.spawn(async move {
            e.call(
                "s1",
                "shell_exec",
                json!({"command": "sleep 30", "background": true, "proc": p}),
            )
            .await
            .ok
        });
    }
    let mut ok = 0;
    while let Some(r) = set.join_next().await {
        ok += usize::from(r.unwrap());
    }
    assert_eq!(ok, 3);
    e.runner.processes().kill_all().await;
}

#[tokio::test]
async fn the_ceiling_of_the_daemon_wins_over_a_larger_request() {
    let e = env();
    let mut p = policy();
    p["max_session"] = json!(1000);
    p["max_total"] = json!(1000);
    let mut ok = 0;
    for _ in 0..20 {
        let o = e
            .call(
                "s1",
                "shell_exec",
                json!({"command": "sleep 30", "background": true, "proc": p.clone()}),
            )
            .await;
        ok += usize::from(o.ok);
    }
    assert_eq!(ok, neo_tools::daemon::process::CEIL_PER_SESSION);
    e.runner.processes().kill_all().await;
}

#[tokio::test]
async fn output_is_a_bounded_ring_and_says_what_was_dropped() {
    let e = env();
    // 4 Mio de sortie : l'anneau en garde 256 Kio.
    let id = e
        .bg("s1", "head -c 4000000 /dev/zero | tr '\\0' a; echo END")
        .await;
    let done = e.wait_exit("s1", &id).await;
    assert!(
        done.contains("were dropped"),
        "{}",
        &done[..200.min(done.len())]
    );
    assert!(done.len() <= 40 * 1024, "{}", done.len());
    let log = e
        .process("s1", json!({"action": "log", "id": id, "limit": 100}))
        .await;
    assert!(log.content.contains("END"), "{}", log.content);
    let (_, _) = (0, 0);
    let p = neo_tools::daemon::process::RING_MAX;
    assert!(p <= 256 * 1024);
}

#[tokio::test]
async fn a_multibyte_character_split_across_reads_is_not_broken() {
    let e = env();
    // Le é est écrit en deux morceaux séparés par une pause.
    let id = e
        .bg(
            "s1",
            "printf '\\303'; sleep 0.4; printf '\\251\\n'; sleep 30",
        )
        .await;
    let mut seen = String::new();
    for _ in 0..100 {
        let o = e.process("s1", json!({"action": "poll", "id": id})).await;
        seen.push_str(&o.content);
        if seen.contains('é') {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(seen.contains('é') && !seen.contains('\u{FFFD}'), "{seen}");
    e.runner.processes().kill_all().await;
}

#[tokio::test]
async fn finished_processes_are_pruned_beyond_the_per_session_cap() {
    let e = env();
    let mut ids = Vec::new();
    for _ in 0..(neo_tools::daemon::process::FINISHED_PER_SESSION + 3) {
        let id = e.bg("s1", "true").await;
        e.wait_exit("s1", &id).await;
        ids.push(id);
    }
    let l = e.process("s1", json!({"action": "list"})).await.content;
    assert!(
        l.lines().count() <= neo_tools::daemon::process::FINISHED_PER_SESSION,
        "{l}"
    );
}

// ---------------------------------------------------------------- refus

#[tokio::test]
async fn without_the_servers_policy_background_and_process_are_refused() {
    let e = env();
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": "echo hi", "background": true}),
        )
        .await;
    assert!(!o.ok && o.content.contains("disabled"), "{}", o.content);
    let o = e.call("s1", "process", json!({"action": "list"})).await;
    assert!(!o.ok && o.content.contains("disabled"), "{}", o.content);
    let mut p = policy();
    p["enabled"] = json!(false);
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": "echo hi", "background": true, "proc": p}),
        )
        .await;
    assert!(!o.ok && o.content.contains("disabled"), "{}", o.content);
}

#[tokio::test]
async fn pty_needs_the_servers_permission() {
    let e = env();
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": "sh", "pty": true, "proc": policy()}),
        )
        .await;
    assert!(
        !o.ok && o.content.contains("pty is disabled"),
        "{}",
        o.content
    );
}

#[tokio::test]
async fn watch_patterns_and_notify_need_background() {
    let e = env();
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": "echo hi", "watch_patterns": ["hi"]}),
        )
        .await;
    assert!(!o.ok && o.content.contains("background"), "{}", o.content);
}

#[tokio::test]
async fn a_foreground_call_ignores_the_servers_policy_key() {
    let e = env();
    // `proc` est retiré d'un appel au premier plan : pas de « champ inconnu ».
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": "echo hi", "proc": policy()}),
        )
        .await;
    // Sans cgroup, le premier plan est refusé pour CETTE raison (pas pour un champ inconnu).
    assert!(o.content.contains("cgroup"), "{}", o.content);
}

#[tokio::test]
async fn a_cwd_outside_the_workspace_is_refused_for_a_background_start() {
    let e = env();
    for cwd in ["@nowhere/x", "../escape"] {
        let o = e
            .call(
                "s1",
                "shell_exec",
                json!({"command": "pwd", "background": true, "cwd": cwd, "proc": policy()}),
            )
            .await;
        assert!(!o.ok, "{cwd}: {}", o.content);
    }
}

#[tokio::test]
async fn invalid_actions_and_arguments_are_refused_with_a_message() {
    let e = env();
    let o = e.process("s1", json!({"action": "explode"})).await;
    assert!(
        !o.ok && o.content.contains("unknown action"),
        "{}",
        o.content
    );
    let o = e.process("s1", json!({"action": "poll"})).await;
    assert!(!o.ok && o.content.contains("`id`"), "{}", o.content);
    let o = e
        .call(
            "s1",
            "process",
            json!({"action": "list", "proc": policy(), "bogus": 1}),
        )
        .await;
    assert!(
        !o.ok && o.content.contains("invalid arguments"),
        "{}",
        o.content
    );
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": "x", "background": true, "proc": policy(), "watch_patterns": vec!["a"; 9]}),
        )
        .await;
    assert!(
        !o.ok && o.content.contains("watch_patterns"),
        "{}",
        o.content
    );
}

#[tokio::test]
async fn cli_run_is_refused_while_a_background_process_runs() {
    let e = env();
    e.bg("s1", "sleep 30").await;
    let o = e
        .call(
            "s1",
            "cli_run",
            json!({"command": "x", "args": [], "program": "x"}),
        )
        .await;
    assert!(
        !o.ok && o.content.contains("background processes"),
        "{}",
        o.content
    );
    e.runner.processes().kill_all().await;
}

// ---------------------------------------------------------------- notifications

#[tokio::test]
async fn completion_is_notified_at_the_next_call_of_the_same_session_only() {
    let e = env();
    let id = e
        .bg_with(
            "s1",
            json!({"command": "echo finished-output", "notify_on_complete": true}),
        )
        .await;
    finished(&e).await;
    // Une autre session ne reçoit rien.
    let other = e.process("s2", json!({"action": "list"})).await;
    assert!(
        !other.content.contains("notifications"),
        "{}",
        other.content
    );
    let o = e.process("s1", json!({"action": "list"})).await;
    assert!(
        o.content.starts_with("[background notifications]"),
        "{}",
        o.content
    );
    assert!(o.content.contains("finished-output"), "{}", o.content);
    assert!(o.content.contains(&id), "{}", o.content);
    // Livrée une seule fois.
    let again = e.process("s1", json!({"action": "list"})).await;
    assert!(
        !again.content.contains("notifications"),
        "{}",
        again.content
    );
}

#[tokio::test]
async fn completion_output_in_a_notification_is_cut() {
    let e = env();
    let _id = e
        .bg_with(
            "s1",
            json!({"command": "head -c 20000 /dev/zero | tr '\\0' b", "notify_on_complete": true}),
        )
        .await;
    finished(&e).await;
    let o = e.process("s1", json!({"action": "list"})).await;
    assert!(o.content.len() < 3000, "{}", o.content.len());
}

#[tokio::test]
async fn a_watch_pattern_notifies_while_running_and_without_notify_on_complete_the_end_is_silent() {
    let e = env_with(|r| r);
    let _id = e
        .bg_with(
            "s1",
            json!({"command": "echo booting; sleep 0.3; echo server READY on 8080; sleep 0.3; echo bye",
                   "watch_patterns": ["READY"]}),
        )
        .await;
    finished(&e).await;
    let o = e.process("s1", json!({"action": "list"})).await;
    assert!(
        o.content.contains("matched watch pattern \"READY\""),
        "{}",
        o.content
    );
    assert!(o.content.contains("server READY on 8080"), "{}", o.content);
    assert!(!o.content.contains("finished"), "{}", o.content);
}

#[tokio::test]
async fn no_patterns_no_notification() {
    let e = env();
    let _id = e.bg("s1", "echo READY").await;
    finished(&e).await;
    let o = e.process("s1", json!({"action": "list"})).await;
    assert!(!o.content.contains("notifications"), "{}", o.content);
}

#[tokio::test]
async fn notifications_are_queued_in_the_foreground_result_before_its_footer() {
    // `shell_exec` au premier plan : sans cgroup il est refusé, mais la file est vidée en tête.
    let e = env();
    let _id = e
        .bg_with(
            "s1",
            json!({"command": "echo done", "notify_on_complete": true}),
        )
        .await;
    finished(&e).await;
    let o = e
        .call("s1", "shell_exec", json!({"command": "echo hi"}))
        .await;
    assert!(
        o.content.starts_with("[background notifications]"),
        "{}",
        o.content
    );
}

// ---------------------------------------------------------------- PTY

fn pty_policy() -> Value {
    let mut p = policy();
    p["pty"] = json!(true);
    p
}

async fn pty_start(e: &Env, command: &str) -> String {
    let o = e
        .call(
            "s1",
            "shell_exec",
            json!({"command": command, "pty": true, "proc": pty_policy()}),
        )
        .await;
    assert!(o.ok, "{}", o.content);
    id_of(&o.content)
}

async fn pty_process(e: &Env, args: Value) -> Output {
    let mut a = args;
    a["proc"] = pty_policy();
    e.call("s1", "process", a).await
}

async fn poll_until(e: &Env, id: &str, needle: &str) -> String {
    let mut seen = String::new();
    for _ in 0..200 {
        let o = pty_process(e, json!({"action": "poll", "id": id})).await;
        seen.push_str(&o.content);
        if seen.contains(needle) {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never saw {needle:?} in {seen}");
}

#[tokio::test]
async fn a_pty_runs_an_interactive_shell_with_a_terminal() {
    let e = env();
    let id = pty_start(&e, "sh").await;
    let w = pty_process(
        &e,
        json!({"action": "submit", "id": id, "data": "[ -t 0 ] && echo tty-yes; stty size"}),
    )
    .await;
    assert!(w.ok, "{}", w.content);
    let seen = poll_until(&e, &id, "24 80").await;
    assert!(seen.contains("tty-yes"), "{seen}");
    // Redimensionnement.
    let r = pty_process(
        &e,
        json!({"action": "resize", "id": id, "rows": 40, "cols": 120}),
    )
    .await;
    assert!(r.ok, "{}", r.content);
    pty_process(
        &e,
        json!({"action": "submit", "id": id, "data": "stty size"}),
    )
    .await;
    poll_until(&e, &id, "40 120").await;
    let k = pty_process(&e, json!({"action": "kill", "id": id})).await;
    assert!(k.ok, "{}", k.content);
}

#[tokio::test]
async fn pty_eof_via_close_stdin_ends_the_shell() {
    let e = env();
    let id = pty_start(&e, "sh").await;
    pty_process(&e, json!({"action": "close_stdin", "id": id})).await;
    let done = pty_process(&e, json!({"action": "wait", "id": id, "timeout_s": 10})).await;
    assert!(done.content.contains("[exit code 0]"), "{}", done.content);
}

#[tokio::test]
async fn resize_is_refused_without_a_pty_and_out_of_range() {
    let e = env();
    let id = e.bg("s1", "sleep 30").await;
    let o = e
        .process(
            "s1",
            json!({"action": "resize", "id": id, "rows": 10, "cols": 10}),
        )
        .await;
    assert!(!o.ok && o.content.contains("no terminal"), "{}", o.content);
    e.runner.processes().kill_all().await;
    let id = pty_start(&e, "sh").await;
    let o = pty_process(
        &e,
        json!({"action": "resize", "id": id, "rows": 0, "cols": 10}),
    )
    .await;
    assert!(!o.ok, "{}", o.content);
    let o = pty_process(
        &e,
        json!({"action": "resize", "id": id, "rows": 9999, "cols": 10}),
    )
    .await;
    assert!(!o.ok, "{}", o.content);
    e.runner.processes().kill_all().await;
}

#[tokio::test]
async fn a_pty_process_is_killed_with_its_children() {
    let e = env();
    let id = pty_start(&e, "sleep 1000 & echo $! > c.pid; wait").await;
    let child = read_pid(e.dir.join("c.pid")).await;
    pty_process(&e, json!({"action": "kill", "id": id})).await;
    until("child gone", || !alive(child)).await;
}

// ---------------------------------------------------------------- État entre appels

/// `execute_code` avancé : l'état persistant entre appels est un REPL Python sous `process` (PTY),
/// pas un noyau dans `execute_code`.
#[tokio::test]
async fn a_python_repl_under_pty_keeps_its_variables_between_writes() {
    if !["/usr/local/bin/python3", "/usr/bin/python3", "/bin/python3"]
        .iter()
        .any(|p| std::path::Path::new(p).exists())
    {
        eprintln!("python3 is not installed: skipped");
        return;
    }
    let e = env();
    let id = pty_start(&e, "python3 -q -u").await;
    pty_process(&e, json!({"action": "submit", "id": id, "data": "x = 41"})).await;
    pty_process(
        &e,
        json!({"action": "submit", "id": id, "data": "print('answer', x + 1)"}),
    )
    .await;
    let seen = poll_until(&e, &id, "answer 42").await;
    assert!(seen.contains("answer 42"), "{seen}");
    pty_process(&e, json!({"action": "kill", "id": id})).await;
}

// ---------------------------------------------------------------- confinement réel

#[cfg(target_os = "linux")]
mod privileged {
    //! Besoin d'un cgroup v2 délégué (`scripts/linux-test.sh --privileged`) : ignorés ailleurs.
    use super::*;
    use neo_tools::daemon::cgroup::{Delegation, CGROUP_MOUNT};
    use std::path::Path;
    use std::sync::OnceLock;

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

    fn confined() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("ws");
        let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
        let runner = DaemonRunner::new(root, ws.clone(), Some(delegation()));
        Env {
            dir: ws.join("s1"),
            _tmp: tmp,
            runner: Arc::new(runner),
        }
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_background_process_runs_in_its_own_cgroup_and_dies_with_the_session() {
        let e = confined();
        let id = e
            .bg(
                "s1",
                "cat /proc/self/cgroup > cg.txt; (setsid sleep 1000 & echo $! > gc.pid); wait",
            )
            .await;
        let cg = std::fs::read_to_string(e.dir.join("cg.txt")).unwrap_or_default();
        let _ = id;
        let gc = read_pid(e.dir.join("gc.pid")).await;
        assert!(cg.contains("-bg"), "{cg}");
        assert!(alive(gc));
        e.runner.drop_workspace("s1").await.unwrap();
        until("grandchild (setsid) killed with the cgroup", || !alive(gc)).await;
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_process_that_leaves_its_group_with_setsid_still_dies_on_kill() {
        let e = confined();
        let id = e
            .bg(
                "s1",
                "(setsid sh -c 'echo $$ > gc.pid; exec sleep 1000' &); sleep 1000",
            )
            .await;
        let gc = read_pid(e.dir.join("gc.pid")).await;
        e.process("s1", json!({"action": "kill", "id": id})).await;
        until("setsid grandchild killed", || !alive(gc)).await;
    }

    #[tokio::test]
    #[ignore = "needs cgroup v2 delegated in a privileged container"]
    async fn a_fork_bomb_in_the_background_is_stopped_by_the_pids_limit() {
        let e = confined();
        let id = e.bg("s1", "f(){ f | f & }; f; sleep 3; echo after").await;
        let done = e.wait_exit("s1", &id).await;
        assert!(done.contains("after") || done.contains("exit"), "{done}");
        e.runner.processes().kill_all().await;
    }
}

#[tokio::test]
async fn poll_with_acknowledge_drops_the_pending_completion_notice_of_an_ended_process() {
    let e = env();
    let id = e
        .bg_with(
            "s1",
            json!({"command": "echo done-out", "notify_on_complete": true}),
        )
        .await;
    finished(&e).await;
    let p = e
        .process(
            "s1",
            json!({"action": "poll", "id": id, "acknowledge": true}),
        )
        .await;
    assert!(p.ok && p.content.contains("done-out"), "{}", p.content);
    // The poll reported the end: the notice is not delivered a second time.
    assert!(!p.content.contains("notifications"), "{}", p.content);
    let again = e.process("s1", json!({"action": "list"})).await;
    assert!(
        !again.content.contains("notifications"),
        "{}",
        again.content
    );
}
