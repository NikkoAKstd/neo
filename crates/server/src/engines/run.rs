//! Un tour mené par un harnais externe : le processus, la lecture de sa sortie, les événements de tour, les lignes
//! d'historique et la reprise.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use neo_core::{
    AgentError, AgentEvent, NewHistoryMessage, SessionRepo, TurnOutcome, TurnUsage, UsageUpdate,
};
use neo_store::config::{read_secret, ProviderEntry};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;

use super::drivers::{
    launch, parse_claude, parse_codex, parse_copilot, parse_kimi, parse_opencode, Ev, Launch,
};
use neo_store::config::{
    PROVIDER_KIND_ENGINE_CLAUDE, PROVIDER_KIND_ENGINE_CODEX, PROVIDER_KIND_ENGINE_COPILOT,
    PROVIDER_KIND_ENGINE_KIMI, PROVIDER_KIND_ENGINE_OPENCODE,
};

/// Octets au plus d'une ligne de sortie lue (le reste est ignoré), de texte accumulé et de sortie d'outil montrée.
const MAX_LINE: usize = 4 * 1024 * 1024;
const MAX_TEXT: usize = 1024 * 1024;
const MAX_TOOL_OUTPUT: usize = 16 * 1024;
const MAX_CALLS: usize = 500;

/// Un seul harnais à la fois : un `claude` (Node) pèse plusieurs centaines de Mo, et le VPS n'en a que 1 Go. Les tours
/// suivants attendent leur place (ils restent annulables).
pub fn slot() -> &'static Semaphore {
    static S: std::sync::OnceLock<Semaphore> = std::sync::OnceLock::new();
    S.get_or_init(|| Semaphore::new(1))
}

/// Where a sandboxed harness runs: the engine daemon (`neo-toolrunner --engine`, uid `neo-engine`).
pub struct EngineSandbox<'a> {
    pub socket: &'a Path,
    /// The server's declared folders (`tools.roots`): only to name the session's folder to the daemon,
    /// which resolves the name against ITS OWN list and decides.
    pub roots: &'a [neo_core::roots::RootSpec],
}

pub struct EngineRequest<'a> {
    pub provider_name: &'a str,
    pub provider: &'a ProviderEntry,
    pub model: &'a str,
    /// The reasoning effort a person chose for the session.
    pub effort: Option<&'a str>,
    pub prompt: &'a str,
    pub session: &'a str,
    pub home: &'a Path,
    /// Dossier de travail souhaité (celui de la session), s'il existe.
    pub cwd: Option<&'a str>,
    /// `Some` : le harnais tourne dans le démon `--engine`, pas sous l'uid du serveur.
    pub sandbox: Option<EngineSandbox<'a>>,
}

/// The harness' variables that the server decides: `NODE_OPTIONS`, the provider's `env` and the
/// subscription token. The daemon adds `PATH`, `HOME`, `LANG` and `TMPDIR` itself.
fn sandbox_env(
    home: &Path,
    provider_name: &str,
    provider: &ProviderEntry,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let mut env = std::collections::BTreeMap::new();
    if !provider.env.contains_key("NODE_OPTIONS") {
        env.insert(
            "NODE_OPTIONS".to_owned(),
            format!("--max-old-space-size={}", provider.limits.memory()),
        );
    }
    for (k, v) in &provider.env {
        let Some(val) = neo_core::llm::expand_vars(v, &|n| read_secret(home, n)) else {
            return Err(format!("env.{k}: a variable is not set"));
        };
        env.insert(k.clone(), val);
    }
    if provider.kind == PROVIDER_KIND_ENGINE_CLAUDE
        && !provider.env.contains_key("CLAUDE_CODE_OAUTH_TOKEN")
    {
        if let Some(t) =
            read_secret(home, &token_secret(provider_name)).filter(|t| !t.trim().is_empty())
        {
            env.insert("CLAUDE_CODE_OAUTH_TOKEN".to_owned(), t.trim().to_owned());
        }
    }
    Ok(env)
}

/// The folder the daemon is asked for: a declared root (by name) when the session's folder is under
/// one, otherwise the daemon's private workspace of the session.
fn sandbox_cwd(
    roots: &[neo_core::roots::RootSpec],
    cwd: Option<&str>,
    session: &str,
) -> neo_tools::engine_client::EngineCwd {
    use neo_core::roots::{cwd_to_virtual, split_virtual, Virtual};
    use neo_tools::engine_client::EngineCwd;
    if let Some(v) = cwd.and_then(|c| cwd_to_virtual(roots, c)) {
        if let Virtual::Root { name, rel } = split_virtual(&v) {
            return EngineCwd::Root {
                name: name.to_owned(),
                rel: rel.to_owned(),
            };
        }
    }
    let key: String = session
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    EngineCwd::Workspace { session: key }
}

/// The process of a harness: a child of the server, or a run in the engine daemon.
#[allow(clippy::large_enum_variant)] // one value per turn, never stored in bulk
enum Proc {
    Local {
        child: tokio::process::Child,
        lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
        err_tail: tokio::task::JoinHandle<Vec<u8>>,
    },
    Remote {
        run: neo_tools::engine_client::EngineRun,
        exit: Option<neo_tools::engine_client::EngineExit>,
    },
}

/// How a process ended: its exit code, and whether the daemon dropped output lines.
struct Ended {
    code: Option<i32>,
    dropped: bool,
    timed_out: bool,
}

impl Proc {
    /// The next stdout line; `None` once the pipe ends.
    async fn next_line(&mut self) -> Option<String> {
        match self {
            Proc::Local { lines, .. } => lines.next_line().await.ok().flatten(),
            Proc::Remote { run, exit } => {
                use neo_tools::engine_client::EngineEvent;
                match run.next().await {
                    Some(EngineEvent::Line(l)) => Some(l),
                    Some(EngineEvent::Exited(e)) => {
                        *exit = Some(e);
                        None
                    }
                    Some(EngineEvent::Lost) | None => None,
                }
            }
        }
    }

    fn kill(&mut self) {
        match self {
            Proc::Local { child, .. } => {
                let _ = child.start_kill();
            }
            Proc::Remote { run, .. } => run.stop(),
        }
    }

    async fn finish(self) -> Ended {
        match self {
            Proc::Local {
                mut child,
                err_tail,
                ..
            } => {
                let status = child.wait().await.ok();
                // Its stderr stays out of every message: it may hold what the user typed or a token.
                let _ = err_tail.await;
                Ended {
                    code: status.and_then(|s| s.code()),
                    dropped: false,
                    timed_out: false,
                }
            }
            Proc::Remote { mut run, mut exit } => {
                use neo_tools::engine_client::EngineEvent;
                if exit.is_none() {
                    // Wait (bounded) for the daemon to report the end of a stopped run.
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(15), async {
                        while let Some(ev) = run.next().await {
                            if let EngineEvent::Exited(e) = ev {
                                exit = Some(e);
                                break;
                            }
                        }
                    })
                    .await;
                }
                match exit {
                    Some(e) => Ended {
                        code: e.code,
                        dropped: e.dropped_lines > 0,
                        timed_out: e.timed_out,
                    },
                    None => Ended {
                        code: None,
                        dropped: false,
                        timed_out: false,
                    },
                }
            }
        }
    }
}

fn thread_file(home: &Path, session: &str, provider: &str) -> PathBuf {
    let safe = |t: &str| {
        t.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
    };
    home.join("engine-threads")
        .join(format!("{}.{}", safe(session), safe(provider)))
}

fn cut(t: &str, max: usize) -> String {
    if t.len() <= max {
        return t.to_owned();
    }
    let mut end = max;
    while !t.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &t[..end])
}

/// Le secret du coffre qui porte le jeton d'abonnement d'un harnais (posé depuis l'interface, jamais dans
/// `config.yaml`).
pub fn token_secret(provider: &str) -> String {
    let id: String = provider
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("ENGINE_TOKEN_{id}")
}

/// L'environnement du processus d'un harnais : `PATH`, `HOME`, la locale, `env` du provider, et le jeton
/// d'abonnement de Claude Code s'il est dans le coffre (sans écraser un `env` explicite).
pub(super) fn apply_env(
    cmd: &mut Command,
    home: &Path,
    provider_name: &str,
    provider: &ProviderEntry,
) -> Result<(), String> {
    cmd.env_clear();
    if !provider.env.contains_key("NODE_OPTIONS") {
        cmd.env(
            "NODE_OPTIONS",
            format!("--max-old-space-size={}", provider.limits.memory()),
        );
    }
    for k in ["PATH", "HOME", "LANG", "LC_ALL", "TERM", "USER", "TMPDIR"] {
        if let Ok(v) = std::env::var(k) {
            cmd.env(k, v);
        }
    }
    // The CLI installed from the app lives in `<home>/engines/<type>/…`, outside the system `PATH`: put
    // it first, so the harness (and what it runs) finds `claude` by name.
    if let Some(bin) = super::install::bin_dir(home, &provider.kind) {
        let mut dirs = vec![bin];
        if let Some(p) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&p));
        }
        if let Ok(joined) = std::env::join_paths(dirs) {
            cmd.env("PATH", joined);
        }
    }
    for (k, v) in &provider.env {
        let Some(val) = neo_core::llm::expand_vars(v, &|n| read_secret(home, n)) else {
            return Err(format!("env.{k}: a variable is not set"));
        };
        cmd.env(k, val);
    }
    if provider.kind == PROVIDER_KIND_ENGINE_CLAUDE
        && !provider.env.contains_key("CLAUDE_CODE_OAUTH_TOKEN")
    {
        if let Some(t) =
            read_secret(home, &token_secret(provider_name)).filter(|t| !t.trim().is_empty())
        {
            cmd.env("CLAUDE_CODE_OAUTH_TOKEN", t.trim());
        }
    }
    Ok(())
}

struct Call {
    id: String,
    name: String,
    args: serde_json::Value,
    since: Instant,
    output: Option<(String, bool)>,
}

/// Starts the harness `l` for `req`: a child of the server, or a run in the engine daemon. The error is what
/// the person reads.
async fn start(req: &EngineRequest<'_>, l: Launch) -> Result<Proc, String> {
    if let Some(sb) = &req.sandbox {
        let env = sandbox_env(req.home, req.provider_name, req.provider)?;
        let limit = req.provider.limits.timeout_secs;
        let spec = neo_tools::engine_client::EngineSpec {
            run: format!("t{}", std::process::id()),
            program: l.program.clone(),
            args: l.args.clone(),
            env,
            cwd: sandbox_cwd(sb.roots, req.cwd, req.session),
            stdin: l.stdin.clone(),
            limits: neo_tools::engine_client::EngineLimits {
                // Node's heap is only part of what a harness weighs.
                memory_max_bytes: u64::from((req.provider.limits.memory() * 4).max(1024))
                    * 1024
                    * 1024,
                tasks_max: 512,
                timeout_secs: if limit == 0 { 7200 } else { limit.min(7200) },
                nice: i32::from(req.provider.limits.niceness()),
            },
        };
        match neo_tools::engine_client::start(sb.socket, spec).await {
            Ok(run) => Ok(Proc::Remote { run, exit: None }),
            Err(code) => {
                let m = match code.as_str() {
                    "engine_unavailable" | "busy_connection" => {
                        "the engine daemon does not answer (is neo-engine running?)".to_owned()
                    }
                    "engine_unknown_program" => format!(
                        "the engine daemon does not know the program {:?}: install the harness where it can run it",
                        l.program
                    ),
                    "engine_root_readonly" => {
                        "the session's folder is served read-only: a harness can only work in a read-write folder"
                            .to_owned()
                    }
                    c => format!("the engine daemon refused the harness ({c})"),
                };
                Err(m)
            }
        }
    } else {
        let work = match req
            .cwd
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir())
        {
            Some(p) => p,
            None => {
                let p = req.home.join("engine-workspace");
                let _ = std::fs::create_dir_all(&p);
                p
            }
        };
        let mut cmd = Command::new(&l.program);
        cmd.args(&l.args)
            .current_dir(&work)
            .stdin(if l.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        apply_env(&mut cmd, req.home, req.provider_name, req.provider)?;
        // Priorité basse : le harnais ne doit pas affamer le serveur (ni les autres tours natifs) sur 2 vCPU.
        #[cfg(unix)]
        {
            let nice = i32::from(req.provider.limits.niceness());
            unsafe {
                cmd.pre_exec(move || {
                    libc::setpriority(libc::PRIO_PROCESS, 0, nice);
                    Ok(())
                });
            }
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(_) => {
                return Err(format!(
                    "the harness {:?} could not be started (is it installed, and `command` right?)",
                    l.program
                ));
            }
        };
        if let (Some(text), Some(mut stdin)) = (l.stdin, child.stdin.take()) {
            tokio::spawn(async move {
                let _ = stdin.write_all(text.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }
        let mut stderr = child.stderr.take();
        let err_tail = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(s) = stderr.as_mut() {
                let _ = s.take(8192).read_to_end(&mut buf).await;
            }
            buf
        });
        let lines = BufReader::new(child.stdout.take().expect("piped")).lines();
        Ok(Proc::Local {
            child,
            lines,
            err_tail,
        })
    }
}

/// Launches `args` of the harness of `req` with `stdin`, and shows `wanted` each line of its output, then
/// `None` at the end, until it has its answer. The process is stopped then, or after `within`.
pub(super) async fn ask<T>(
    req: &EngineRequest<'_>,
    args: &[&str],
    stdin: Option<&str>,
    within: std::time::Duration,
    mut wanted: impl FnMut(Option<&str>) -> Option<T>,
) -> Option<T> {
    let l = Launch {
        program: program_of(req),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        stdin: stdin.map(str::to_owned),
    };
    let _permit = slot().acquire().await.ok()?;
    let mut proc = start(req, l).await.ok()?;
    let found = tokio::time::timeout(within, async {
        while let Some(line) = proc.next_line().await {
            if line.len() <= MAX_LINE {
                if let Some(v) = wanted(Some(&line)) {
                    return Some(v);
                }
            }
        }
        wanted(None)
    })
    .await
    .ok()
    .flatten();
    proc.kill();
    proc.finish().await;
    found
}

/// The program of a harness. Under the daemon it is a bare name it looks up in ITS directories: the CLI
/// installed from the app (under the server's data) is out of the engine uid's reach.
fn program_of(req: &EngineRequest<'_>) -> String {
    if req.sandbox.is_some() {
        req.provider.command.clone()
    } else {
        super::install::resolve(req.home, &req.provider.kind, &req.provider.command)
    }
}

/// Lance le tour. Les événements partent sur `events` comme ceux de l'agent natif ; les lignes d'historique
/// (appels d'outils, réponse) sont écrites à la fin.
pub async fn run_turn(
    req: EngineRequest<'_>,
    repo: &dyn SessionRepo,
    cancel: CancellationToken,
    events: mpsc::Sender<AgentEvent>,
) -> Result<TurnOutcome, AgentError> {
    let fail = |m: &str| AgentError::Blocked(m.to_owned());
    let tf = thread_file(req.home, req.session, req.provider_name);
    let thread = std::fs::read_to_string(&tf)
        .ok()
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty());
    let program = program_of(&req);
    let effort = match req.effort {
        Some(e) => tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(fail("interrupted while starting the harness")),
            a = super::levels::argument(&req, e) => a,
        },
        None => None,
    };
    let l = launch(
        &req.provider.kind,
        &program,
        &req.provider.args,
        req.model,
        effort.as_deref(),
        thread.as_deref(),
        req.prompt,
    );
    let _permit = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(fail("interrupted while waiting for the harness slot")),
        p = slot().acquire() => p.expect("semaphore never closed"),
    };
    let started = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(fail("interrupted while starting the harness")),
        r = start(&req, l) => r,
    };
    let mut proc = match started {
        Ok(p) => p,
        Err(m) => {
            let _ = events.send(AgentEvent::Error(m.clone())).await;
            return Err(fail(&m));
        }
    };

    let _ = events.send(AgentEvent::MessageStart).await;
    let mut text = String::new();
    let mut calls: Vec<Call> = Vec::new();
    let mut open: HashMap<String, usize> = HashMap::new();
    let mut usage: Option<(u32, u32)> = None;
    let mut error: Option<String> = None;
    let mut new_thread: Option<String> = None;
    let mut streamed = false;
    let mut interrupted = false;
    let mut done = false;
    let mut oversized = false;

    // Durée maximale d'un tour (0 : aucune) : au-delà, le processus est arrêté.
    let limit = req.provider.limits.timeout_secs;
    let deadline = tokio::time::sleep(if limit == 0 {
        std::time::Duration::from_secs(u64::from(u32::MAX))
    } else {
        std::time::Duration::from_secs(u64::from(limit))
    });
    tokio::pin!(deadline);
    let mut timed_out = false;
    loop {
        let line = tokio::select! {
            biased;
            _ = cancel.cancelled() => { interrupted = true; break; }
            _ = &mut deadline => { timed_out = true; break; }
            l = proc.next_line() => l,
        };
        let Some(line) = line else { break };
        if line.len() > MAX_LINE {
            oversized = true;
            continue;
        }
        let evs = match req.provider.kind.as_str() {
            PROVIDER_KIND_ENGINE_CODEX => parse_codex(&line),
            PROVIDER_KIND_ENGINE_KIMI => parse_kimi(&line),
            PROVIDER_KIND_ENGINE_COPILOT => parse_copilot(&line),
            PROVIDER_KIND_ENGINE_OPENCODE => parse_opencode(&line),
            _ => parse_claude(&line, &mut streamed),
        };
        for ev in evs {
            match ev {
                Ev::Thread(t) => new_thread = Some(t),
                Ev::Text(t) => {
                    if text.len() + t.len() <= MAX_TEXT {
                        text.push_str(&t);
                        let _ = events.send(AgentEvent::MessageDelta(t)).await;
                    }
                }
                Ev::Thinking(t) => {
                    let _ = events.send(AgentEvent::ReasoningDelta(t)).await;
                }
                Ev::ToolStart { id, name, args } => {
                    if calls.len() < MAX_CALLS && !open.contains_key(&id) {
                        let _ = events
                            .send(AgentEvent::ToolStart {
                                tool_id: id.clone(),
                                name: name.clone(),
                                args: args.clone(),
                            })
                            .await;
                        open.insert(id.clone(), calls.len());
                        calls.push(Call {
                            id,
                            name,
                            args,
                            since: Instant::now(),
                            output: None,
                        });
                    }
                }
                Ev::ToolEnd {
                    id,
                    name,
                    output,
                    error: is_err,
                } => {
                    let idx = match open.get(&id) {
                        Some(i) => *i,
                        None if calls.len() < MAX_CALLS => {
                            // A call that only reports its end (Codex file changes): show it whole.
                            let _ = events
                                .send(AgentEvent::ToolStart {
                                    tool_id: id.clone(),
                                    name: name.clone(),
                                    args: serde_json::Value::Null,
                                })
                                .await;
                            open.insert(id.clone(), calls.len());
                            calls.push(Call {
                                id: id.clone(),
                                name,
                                args: serde_json::Value::Null,
                                since: Instant::now(),
                                output: None,
                            });
                            calls.len() - 1
                        }
                        None => continue,
                    };
                    let c = &mut calls[idx];
                    let shown = cut(&output, MAX_TOOL_OUTPUT);
                    let _ = events
                        .send(AgentEvent::ToolComplete {
                            tool_id: c.id.clone(),
                            name: c.name.clone(),
                            args: c.args.clone(),
                            duration_s: c.since.elapsed().as_secs_f64(),
                            result: shown.clone(),
                            error: is_err,
                        })
                        .await;
                    c.output = Some((shown, is_err));
                }
                Ev::Usage(i, o) => {
                    let (pi, po) = usage.unwrap_or((0, 0));
                    usage = Some((pi.saturating_add(i), po.saturating_add(o)));
                }
                Ev::Done { usage: u, error: e } => {
                    usage = u;
                    error = e;
                    done = true;
                }
            }
        }
        if done {
            break;
        }
    }
    if interrupted || done || timed_out {
        proc.kill();
    }
    let ended = proc.finish().await;
    let timed_out = timed_out || ended.timed_out;
    oversized |= ended.dropped;
    if timed_out {
        error.get_or_insert_with(|| {
            format!("the harness took longer than {limit} s and was stopped")
        });
    }
    if oversized {
        error.get_or_insert_with(|| "the harness sent a line that is too large".into());
    }
    if !interrupted && !done && !timed_out && error.is_none() && text.is_empty() && calls.is_empty()
    {
        // Nothing came out: the program failed before answering. Its stderr stays in the server log only.
        error = Some(match ended.code {
            Some(c) => format!("the harness exited with status {c} without answering"),
            None => "the harness stopped without answering".to_owned(),
        });
    }

    // History: each call, then the reply.
    let id = req.session;
    let anchor = repo.history(id).await.map(|h| h.len()).unwrap_or(0);
    let mut row_ids = Vec::new();
    for c in &calls {
        let tc = json!([{"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.args.to_string()}}]);
        let a = repo
            .append(
                id,
                NewHistoryMessage {
                    role: "assistant".into(),
                    content: String::new(),
                    interrupted: false,
                    display_kind: None,
                    tool_calls_json: Some(tc.to_string()),
                    tool_call_id: None,
                },
            )
            .await?;
        row_ids.push(a);
        let (out, _) = c
            .output
            .clone()
            .unwrap_or_else(|| ("[no result]".into(), true));
        let t = repo
            .append(
                id,
                NewHistoryMessage {
                    role: "tool".into(),
                    content: out,
                    interrupted: false,
                    display_kind: None,
                    tool_calls_json: None,
                    tool_call_id: Some(c.id.clone()),
                },
            )
            .await?;
        row_ids.push(t);
    }
    if let Some(t) = &new_thread {
        if let Some(dir) = tf.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&tf, t);
    }
    let usage_out = usage.map(|(p, c)| TurnUsage {
        prompt: p,
        completion: c,
        calls: 1,
        last_prompt: p,
        cost_nusd: 0,
        cached: 0,
    });
    if let Some((p, c)) = usage {
        let _ = repo
            .record_usage(
                id,
                UsageUpdate {
                    model: None,
                    tier: None,
                    prompt: p.into(),
                    completion: c.into(),
                    cost_nusd: 0,
                    cached: 0,
                    anchor_rows: anchor,
                    own_key: false,
                },
            )
            .await;
    }

    if interrupted {
        let last = if text.is_empty() {
            None
        } else {
            Some(
                repo.append(
                    id,
                    NewHistoryMessage {
                        role: "assistant".into(),
                        content: text,
                        interrupted: true,
                        display_kind: None,
                        tool_calls_json: None,
                        tool_call_id: None,
                    },
                )
                .await?,
            )
        };
        row_ids.extend(last);
        let _ = events.try_send(AgentEvent::Interrupted);
        return Ok(TurnOutcome::Interrupted {
            assistant_row_id: last.or_else(|| row_ids.last().copied()),
            row_ids,
            usage: usage_out,
        });
    }
    if let Some(m) = error {
        let _ = events.send(AgentEvent::Error(cut(&m, 500))).await;
        return Err(AgentError::Blocked(cut(&m, 500)));
    }
    if text.trim().is_empty() {
        let _ = events
            .send(AgentEvent::Error("empty reply from the harness".into()))
            .await;
        return Err(AgentError::EmptyReply);
    }
    let row = repo
        .append(
            id,
            NewHistoryMessage {
                role: "assistant".into(),
                content: text.clone(),
                interrupted: false,
                display_kind: None,
                tool_calls_json: None,
                tool_call_id: None,
            },
        )
        .await?;
    row_ids.push(row);
    let _ = events
        .send(AgentEvent::MessageComplete {
            text,
            usage,
            cut: false,
        })
        .await;
    Ok(TurnOutcome::Completed {
        assistant_row_id: row,
        row_ids,
        usage: usage_out,
        cut: false,
    })
}

#[cfg(test)]
mod path_tests {
    use super::*;

    fn path_of(cmd: &Command) -> Option<String> {
        cmd.as_std()
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn the_installed_cli_comes_first_in_the_path_of_the_harness() {
        let home = tempfile::tempdir().unwrap();
        let bin = home
            .path()
            .join("engines/engine-claude-code/node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("claude"), "#!/bin/sh\n").unwrap();
        let p = ProviderEntry {
            kind: PROVIDER_KIND_ENGINE_CLAUDE.into(),
            command: "claude".into(),
            ..ProviderEntry::default()
        };
        let mut cmd = Command::new("claude");
        apply_env(&mut cmd, home.path(), "claude", &p).unwrap();
        let path = path_of(&cmd).expect("PATH is set");
        assert!(
            path.starts_with(bin.to_str().unwrap()),
            "the local CLI is first: {path}"
        );
    }

    #[test]
    fn without_a_local_install_the_path_is_the_servers() {
        let home = tempfile::tempdir().unwrap();
        let p = ProviderEntry {
            kind: PROVIDER_KIND_ENGINE_CLAUDE.into(),
            command: "claude".into(),
            ..ProviderEntry::default()
        };
        let mut cmd = Command::new("claude");
        apply_env(&mut cmd, home.path(), "claude", &p).unwrap();
        assert_eq!(path_of(&cmd), std::env::var("PATH").ok());
    }
}
