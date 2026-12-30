//! `execute_code`: one `python3 -I` process per call, confined like
//! `shell_exec` (its own sub-cgroup, with the limits of `tools.limits`; the
//! whole cgroup is killed and removed when the call ends), with the module
//! [`neo_tools`](MODULE_SOURCE) to call tools back through the server.
//!
//! The child is set up exactly like the shell's (cgroup joined before exec,
//! own session, workspace as working directory, environment `PATH`, `HOME`
//! = the session workspace, `LANG`; stdin `/dev/null`; stdout and stderr
//! share one pipe; `close_range` above the channel), plus one descriptor:
//! **3, one end of a `socketpair`**, the callback channel. Nothing else is
//! inherited, nothing is written to disk.
//!
//! Delivery of the script: the `-c` argument is a fixed bootstrap
//! ([`BOOTSTRAP`]). It reads one JSON line from descriptor 3, `{"module",
//! "script"}`, executes the module source into a fresh `neo_tools`
//! module registered in `sys.modules`, then runs the script in a fresh
//! global namespace. `PYTHONPATH` is not used (`-I` ignores it and leaves
//! the working directory off `sys.path`), so a file planted in the
//! workspace is never imported as a module, and no other Neo code exists
//! for the script to import: `neo_tools` is the whole interface.
//!
//! Channel protocol, one JSON object per line: the script sends `{"id",
//! "tool", "args"}`, the daemon answers `{"id", "ok": true, "content"}` or
//! `{"id", "ok": false, "error"}`. The daemon does not trust the module: it
//! enforces the tool allowlist ([`SCRIPT_TOOLS`]) and the cap of
//! [`MAX_TOOL_CALLS`] itself, without contacting the server. Every allowed
//! call becomes a `callback` to the server, which alone decides approvals.
//!
//! Time: `timeout_s` (default and maximum 300 s) bounds the script twice.
//! - **CPU time** of the call cgroup (`cpu.stat` `usage_usec`, polled every
//!   [`CPU_POLL_MS`]): reaching `timeout_s` seconds kills the call. Nested
//!   tool calls run in other cgroups and a script blocked on an approval
//!   uses no CPU, so neither counts; a thread that keeps a callback
//!   outstanding while another spins gains nothing. A `cpu.stat` that
//!   cannot be read makes the call fail before the script starts.
//! - **Elapsed time outside callbacks**, a [`crate::clock::ComputeClock`]
//!   that stops while a callback waits for the server (an approval may take
//!   minutes): it bounds a script that sleeps instead of computing. Each
//!   wait is bounded by the callback timeout and the whole call by the
//!   daemon's wall ceiling (`max_call_wall`).

// The bridge and the bootstrap are only driven by the Linux runner (the
// bridge is unit tested everywhere).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use super::cgroup::{CallCaps, Delegation};
use super::server::{CallCtx, CallbackPort, ExecCall};
#[cfg(target_os = "linux")]
use super::shell::ShellExit;
use super::workspace::WorkspaceRoot;
use super::Output;
use crate::wire::{read_frame, MAX_FRAME};

/// Output kept for the model: the beginning and the end, footers included.
pub const CODE_OUTPUT_MAX: usize = 50 * 1024;
/// Default and largest compute time, seconds.
pub const CODE_DEFAULT_TIMEOUT_S: u64 = 300;
pub const CODE_MAX_TIMEOUT_S: u64 = 300;
/// Tool calls one script may make.
pub const MAX_TOOL_CALLS: usize = 50;
/// The tools a script may call. Not `execute_code`, `delegate_task`,
/// `clarify`.
pub const SCRIPT_TOOLS: [&str; 7] = [
    "read_file",
    "write_file",
    "patch_file",
    "search_files",
    "shell_exec",
    "web_search",
    "web_fetch",
];
/// A MCP tool name (`mcp__<server>__<tool>`, at most 64 ASCII `[A-Za-z0-9_]` characters).
fn is_mcp_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with("mcp__")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The `neo_tools` module, sent to the script over its channel.
pub const MODULE_SOURCE: &str = include_str!("neo_tools.py");
/// The state helper (see `kernel_state.py`): sent with a call that keeps state between calls.
pub const STATE_SOURCE: &str = include_str!("kernel_state.py");
/// How often the CPU time of a running script is read.
pub const CPU_POLL_MS: u64 = 250;
/// Where `python3` is looked for (the script's own `PATH`).
const PYTHON_DIRS: [&str; 3] = ["/usr/local/bin", "/usr/bin", "/bin"];

/// The `-c` program: reads the module and the script from descriptor 3 (see
/// the module documentation), or from the one given as an argument, then runs the script.
pub const BOOTSTRAP: &str = r#"import sys
def _boot():
    import json, linecache, socket, types
    s = socket.socket(fileno=int(sys.argv[1]) if len(sys.argv) > 1 else 3)
    del sys.argv[1:]
    r = s.makefile("rb")
    init = json.loads(r.readline())
    m = types.ModuleType("neo_tools")
    exec(compile(init["module"], "<neo_tools>", "exec"), m.__dict__)
    m._attach(s, r)
    sys.modules["neo_tools"] = m
    src = init["script"]
    linecache.cache["<execute_code>"] = (len(src), None, src.splitlines(True), "<execute_code>")
    st = None
    if init.get("state_key"):
        st = types.ModuleType("_neo_state")
        exec(compile(init["state_module"], "<neo_state>", "exec"), st.__dict__)
    return compile(src, "<execute_code>", "exec"), init, st, m
_code, _init, _st, _tools = _boot()
del _boot
_g = {"__name__": "__main__", "__builtins__": __builtins__}
if _st:
    import os
    _key = bytes.fromhex(_init["state_key"])
    _home = _init.get("state_dir") or os.environ["HOME"]
    def _say(m):
        print(m, file=sys.stderr)
    if _init.get("reset"):
        _st.forget(_home)
        _prev = {}
        _say("[state forgotten]")
    else:
        _st.load(_g, _home, _key, _say)
        _prev = _st.previous_defs(_home, _key)
try:
    exec(_code, _g)
finally:
    if _st:
        _st.save(_g, _home, _key, _init["script"], _prev, _say)
    if _init.get("say_end"):
        _tools._finish()
"#;

const NO_CGROUP: &str = "execute_code is unavailable: the tool daemon has no usable delegated \
                         cgroup v2 to confine scripts, so the script was not run";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeArgs {
    pub code: String,
    pub timeout_s: Option<u64>,
    /// Folder the script starts in: `@name[/rel]` of a host root. Absent: the workspace.
    pub cwd: Option<String>,
    /// The server's network policy (`tools.network`); the daemon applies the stricter of this
    /// and its own ceiling.
    pub net: Option<neo_core::netpolicy::NetSettings>,
    /// The host roots the server grants this call (`hroots`); see `ShellCall`.
    pub hroots: Option<Vec<neo_core::profile_policy::RootGrant>>,
    /// Keep state between calls of this session (set by the server from `tools.code_state`, never
    /// by the model): the variables, imports, functions and classes are saved at the end of a call
    /// and restored at the start of the next (see `kernel_state.py`).
    pub state: Option<bool>,
    /// Forget the saved state first (`reset` of upstream).
    pub reset: Option<bool>,
    /// What the server allows this script (`tools.limits`); absent: the daemon's own choice.
    pub caps: Option<neo_core::call_limits::CallLimits>,
}

/// `python3` in [`PYTHON_DIRS`], the directories of the script's `PATH`.
pub fn find_python() -> Option<PathBuf> {
    PYTHON_DIRS
        .iter()
        .map(|d| Path::new(d).join("python3"))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub struct CodeRunner {
    root: Arc<WorkspaceRoot>,
    workspaces: PathBuf,
    cgroups: Option<Delegation>,
    caps: CallCaps,
    python: Option<PathBuf>,
    net_ceiling: neo_core::netpolicy::NetSettings,
    /// The seal key of each session's saved state (memory only: a daemon restart forgets them, and
    /// with them every saved state, which then no longer verifies).
    state_keys: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

/// 32 random bytes as hex, from the system.
pub(crate) fn random_key() -> Option<String> {
    use std::io::Read;
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .ok()?;
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl CodeRunner {
    /// The seal key of `session`'s state (created on first use).
    fn state_key(&self, session: &str) -> Option<String> {
        let mut g = self.state_keys.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(k) = g.get(session) {
            return Some(k.clone());
        }
        if g.len() >= 4096 {
            g.clear();
        }
        let k = random_key()?;
        g.insert(session.to_owned(), k.clone());
        Some(k)
    }
}

impl CodeRunner {
    /// `python: None` (or a path that is not an executable file) makes every
    /// call fail with `python_unavailable`; `cgroups: None` makes every call
    /// a refusal, never an unconfined run.
    pub fn new(
        root: Arc<WorkspaceRoot>,
        workspaces: PathBuf,
        cgroups: Option<Delegation>,
        python: Option<PathBuf>,
    ) -> CodeRunner {
        let workspaces = std::fs::canonicalize(&workspaces).unwrap_or(workspaces);
        CodeRunner {
            root,
            workspaces,
            cgroups,
            caps: CallCaps::default(),
            python: python.filter(|p| is_executable(p)),
            net_ceiling: Default::default(),
            state_keys: Default::default(),
        }
    }

    /// With the limits of the calls (default: the least a call gets).
    pub fn with_caps(mut self, caps: CallCaps) -> CodeRunner {
        self.caps = caps;
        self
    }

    /// Sets the daemon's own network policy (default: `open`).
    pub fn with_network_ceiling(mut self, c: neo_core::netpolicy::NetSettings) -> CodeRunner {
        self.net_ceiling = c;
        self
    }

    /// The interpreter used, when there is one.
    pub fn python(&self) -> Option<&Path> {
        self.python.as_deref()
    }

    /// The `execute_code` tool of the daemon. `Err("python_unavailable")`
    /// when there is no interpreter; refusals and failures are `ok: false`.
    pub async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        if call.tool != "execute_code" {
            return Err("unknown_tool".to_string());
        }
        let Some(system_python) = &self.python else {
            return Err("python_unavailable".to_string());
        };
        // The venv of the profile's project, when the daemon prepared one: its interpreter sees
        // what was installed there; the variables of the environment go to the script.
        let venv_python = call
            .env_secrets
            .get(super::envs::PYTHON_VAR)
            .map(PathBuf::from)
            .filter(|p| is_executable(p));
        let env_vars: Vec<(String, String)> = call
            .env_secrets
            .iter()
            .filter(|(k, _)| super::envs::is_env_var(k))
            // Not `HOME`: the state kept between the scripts of a session lives there.
            .chain(call.env_vars.iter().filter(|(k, _)| *k != "HOME"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let python = venv_python.as_ref().unwrap_or(system_python);
        let refused = |content: String| Output {
            ok: false,
            content,
            truncated: false,
        };
        let args: CodeArgs = match serde_json::from_value(call.args) {
            Ok(a) => a,
            Err(e) => return Ok(refused(format!("invalid arguments: {e}"))),
        };
        if args.code.trim().is_empty() {
            return Ok(refused(
                "invalid arguments: `code` must not be empty".to_string(),
            ));
        }
        if let Err(e) = self
            .root
            .check_cwd_grants(args.cwd.as_deref(), args.hroots.as_deref())
        {
            return Ok(refused(format!("cannot use that folder: {e}")));
        }
        let Some(cgroups) = &self.cgroups else {
            return Ok(refused(NO_CGROUP.to_string()));
        };
        let timeout_s = args
            .timeout_s
            .unwrap_or(CODE_DEFAULT_TIMEOUT_S)
            .clamp(1, CODE_MAX_TIMEOUT_S)
            .min(call.limits.timeout_s.max(1));
        let cap = CODE_OUTPUT_MAX.min(call.limits.max_output);
        let state = if args.state == Some(true) {
            match self.state_key(&call.session_id) {
                Some(k) => Some((k, args.reset == Some(true))),
                None => {
                    return Ok(refused(
                        "cannot keep state: no source of randomness".to_string(),
                    ))
                }
            }
        } else {
            None
        };
        let init = init_line(&args.code, state);
        #[cfg(target_os = "linux")]
        {
            let r = linux::run(
                self,
                python,
                &env_vars,
                cgroups,
                &call.session_id,
                self.caps.limits(args.caps.as_ref()),
                init,
                args.cwd.as_deref(),
                super::net::plan(&super::net::effective(&self.net_ceiling, args.net.as_ref())),
                timeout_s,
                cap,
                ctx,
            )
            .await?;
            Ok(Output {
                ok: r.exit == ShellExit::Code(0) && r.contained,
                content: r.content,
                truncated: r.truncated,
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                python,
                &env_vars,
                cgroups,
                timeout_s,
                cap,
                init,
                ctx,
                call.limits,
            );
            Ok(refused("execute_code only runs on Linux".to_string()))
        }
    }
}

/// The first line on the channel: the module and the script, and (state kept between calls) the
/// seal key, whether to forget first, and the state helper.
fn init_line(code: &str, state: Option<(String, bool)>) -> Vec<u8> {
    line_of(&init(code, state))
}

/// What [`BOOTSTRAP`] reads first. Outside the daemon, `state_dir` says where the state is kept (else `HOME`)
/// and `say_end` asks the script for [`END`] when it is over.
pub(crate) fn init(code: &str, state: Option<(String, bool)>) -> Value {
    let mut v = json!({"module": MODULE_SOURCE, "script": code});
    if let Some((key, reset)) = state {
        v["state_key"] = json!(key);
        v["reset"] = json!(reset);
        v["state_module"] = json!(STATE_SOURCE);
    }
    v
}

pub(crate) fn line_of(v: &Value) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).unwrap_or_default();
    b.push(b'\n');
    b
}

#[derive(Deserialize)]
struct ScriptReq {
    id: u64,
    tool: String,
    args: Value,
}

fn reply(id: Option<u64>, r: Result<String, String>) -> Vec<u8> {
    let v = match r {
        Ok(content) => json!({"id": id, "ok": true, "content": content}),
        Err(error) => json!({"id": id, "ok": false, "error": error}),
    };
    line_of(&v)
}

/// The script is over and waits for an answer before it leaves: what it started is still under it.
pub(crate) const END: &[u8] = br#"{"end": true}"#;

/// Where the tool calls of a script go: the server, or the agent of this process.
#[async_trait::async_trait]
pub(crate) trait Relay: Send + Sync {
    async fn request(&self, tool: &str, args: Value) -> Result<String, String>;
    /// The script said [`END`].
    fn ending(&self) {}
}

#[async_trait::async_trait]
impl Relay for CallbackPort {
    async fn request(&self, tool: &str, args: Value) -> Result<String, String> {
        CallbackPort::request(self, tool, args).await
    }
}

/// Answers one request of the script: refused here (malformed, tool not
/// allowed, cap reached) or relayed to the server as a callback.
async fn answer(line: &[u8], port: &impl Relay, calls: &AtomicUsize) -> Vec<u8> {
    if line == END {
        port.ending();
        return reply(None, Ok(String::new()));
    }
    let Ok(req) = serde_json::from_slice::<ScriptReq>(line) else {
        return reply(None, Err("bad_request".to_string()));
    };
    // `mcp__…` tools are relayed whatever the name: the server alone decides (frozen tool set of
    // the session and `tools.mcp_code_mode`), and refuses them when Code Mode is off.
    let allowed = SCRIPT_TOOLS.contains(&req.tool.as_str()) || is_mcp_name(&req.tool);
    let r = if !allowed {
        let (tool, _) = super::server::clamp(req.tool, 64);
        Err(format!("tool_not_allowed: {tool}"))
    } else if calls.load(Ordering::Relaxed) >= MAX_TOOL_CALLS {
        Err("tool_call_limit".to_string())
    } else {
        calls.fetch_add(1, Ordering::Relaxed);
        port.request(&req.tool, req.args).await
    };
    reply(Some(req.id), r)
}

/// Serves the script's channel: sends the init line, then answers requests
/// one at a time until the script closes its end (or a frame is too long).
/// `calls` counts the requests relayed to the server.
pub(crate) async fn bridge<R, W>(
    rd: R,
    mut wr: W,
    init: Vec<u8>,
    port: &impl Relay,
    calls: &AtomicUsize,
) where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    if wr.write_all(&init).await.is_err() {
        return;
    }
    drop(init);
    let mut rd = BufReader::with_capacity(8192, rd);
    let mut buf = Vec::new();
    while let Ok(true) = read_frame(&mut rd, &mut buf, MAX_FRAME).await {
        let out = answer(&buf, port, calls).await;
        if wr.write_all(&out).await.is_err() {
            return;
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::process::ExitStatusExt;
    use std::path::Path;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::AsyncReadExt;

    use super::super::cgroup::{CallCaps, CgroupLimits, Delegation};
    use super::super::net::NetPlan;
    use super::super::netns;
    use super::super::server::CallCtx;
    use super::super::shell::linux::{child_setup, Guard, CALLS, DRAIN_MAX, WAIT_MAX};
    use super::super::shell::{
        Capture, Progress, ShellExit, PROGRESS_EVERY_MS, SHELL_LANG, SHELL_PATH,
    };
    use super::{bridge, CodeRunner};
    use crate::clock::ComputeClock;

    pub(super) struct CodeResult {
        pub content: String,
        pub truncated: bool,
        pub exit: ShellExit,
        pub contained: bool,
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run(
        runner: &CodeRunner,
        python: &Path,
        env_vars: &[(String, String)],
        cgroups: &Delegation,
        session: &str,
        limits: CgroupLimits,
        init: Vec<u8>,
        cwd: Option<&str>,
        net: NetPlan,
        timeout_s: u64,
        cap: usize,
        ctx: CallCtx,
    ) -> Result<CodeResult, String> {
        let ws = runner
            .root
            .workspace(session)
            .map_err(|e| format!("cannot open the workspace: {e}"))?;
        let start = runner
            .root
            .cwd_dir(session, cwd)
            .map_err(|e| format!("cannot use that folder: {e}"))?;
        let name = format!(
            "{}-{}",
            std::process::id(),
            CALLS.fetch_add(1, Ordering::Relaxed)
        );
        let cg = Arc::new(
            cgroups
                .create(&name, &limits)
                .map_err(|e| format!("cannot create the cgroup of the call: {e}"))?,
        );
        let mut guard = Guard {
            cg: Some(cg.clone()),
            pgid: None,
            fault: false,
        };
        let procs = std::fs::OpenOptions::new()
            .write(true)
            .open(cg.procs_file())
            .map_err(|e| format!("cannot open the cgroup of the call: {e}"))?;
        // The CPU budget must be enforceable, or the script does not start.
        let cpu_budget_usec = timeout_s.saturating_mul(1_000_000);
        if cg.cpu_usage_usec().is_none() {
            return Err("cannot read the CPU time of the call cgroup (cpu.stat)".to_string());
        }

        // Output pipe (stdout and stderr) and the callback channel; every
        // descriptor is close-on-exec here, `child_setup` passes the
        // channel on as descriptor 3.
        let (rd, wr) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
            .map_err(|e| format!("cannot create a pipe: {e}"))?;
        let wr2: OwnedFd = wr
            .try_clone()
            .map_err(|e| format!("cannot create a pipe: {e}"))?;
        let (ours, theirs) = std::os::unix::net::UnixStream::pair()
            .map_err(|e| format!("cannot create the callback channel: {e}"))?;
        let isolation = netns::Isolation::new(&net)?;
        let mut cmd = tokio::process::Command::new(python);
        cmd.arg("-I")
            .arg("-u")
            .arg("-c")
            .arg(super::BOOTSTRAP)
            .env_clear()
            .env("PATH", SHELL_PATH)
            .env("HOME", runner.workspaces.join(session))
            .env("LANG", SHELL_LANG)
            // Marque le bac à sable : `neo plugins install` y refuse d'écrire.
            .env(neo_core::SANDBOX_ENV, "1");
        for (k, v) in env_vars {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(wr))
            .stderr(Stdio::from(wr2))
            .kill_on_drop(true);
        for (k, v) in isolation.env() {
            cmd.env(k, v);
        }
        let (procs_fd, ws_fd, ch_fd) = (procs.as_raw_fd(), start.as_raw_fd(), theirs.as_raw_fd());
        let child_net = isolation.child();
        // SAFETY: `child_setup` only makes async-signal-safe system calls.
        unsafe {
            cmd.pre_exec(move || child_setup(procs_fd, ws_fd, Some(ch_fd), child_net));
        }
        let spawned = cmd.spawn();
        // Our copies of the child's ends must go, or neither ever ends.
        drop(cmd);
        drop(procs);
        drop(theirs);
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err("python_unavailable".to_string())
            }
            Err(e) => return Err(isolation.spawn_error("python3", &e)),
        };
        guard.pgid = child.id().and_then(|p| i32::try_from(p).ok());
        // The filtering proxy of the call (`allowlist`), alive until the call ends.
        let _proxy = isolation.started()?;
        let mut reader = tokio::net::unix::pipe::Receiver::from_owned_fd(rd)
            .map_err(|e| format!("cannot read the output: {e}"))?;
        ours.set_nonblocking(true)
            .map_err(|e| format!("cannot use the callback channel: {e}"))?;
        let channel = tokio::net::UnixStream::from_std(ours)
            .map_err(|e| format!("cannot use the callback channel: {e}"))?;
        let (ch_rd, ch_wr) = channel.into_split();

        let calls = AtomicUsize::new(0);
        let clock = ComputeClock::new(Duration::from_secs(timeout_s));
        let mut out = Capture::new(cap);
        let mut prog = Progress::new(ctx.progress.clone());
        let mut tick = tokio::time::interval(Duration::from_millis(PROGRESS_EVERY_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut cpu_tick = tokio::time::interval(Duration::from_millis(super::CPU_POLL_MS));
        cpu_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut cpu_out = false;
        let mut buf = vec![0u8; 16 * 1024];
        let mut eof = false;
        let mut status = None;
        let mut stopped = None;
        {
            let mut channel = Box::pin(bridge(ch_rd, ch_wr, init, &ctx.callbacks, &calls));
            let mut channel_done = false;
            let deadline = clock.run_out(ctx.callbacks.watch());
            tokio::pin!(deadline);
            while status.is_none() && stopped.is_none() {
                tokio::select! {
                    biased;
                    _ = ctx.cancel.cancelled() => {
                        // The server's own limit (the same compute clock)
                        // cancels the token too.
                        stopped = Some(
                            if clock.used() + Duration::from_secs(1) >= clock.budget() {
                                ShellExit::TimedOut
                            } else {
                                ShellExit::Cancelled
                            },
                        );
                    }
                    () = &mut deadline => stopped = Some(ShellExit::TimedOut),
                    r = reader.read(&mut buf), if !eof => match r {
                        Ok(0) | Err(_) => eof = true,
                        Ok(n) => {
                            out.push(&buf[..n]);
                            prog.push(&buf[..n]);
                        }
                    },
                    () = &mut channel, if !channel_done => channel_done = true,
                    s = child.wait() => status = Some(s),
                    _ = tick.tick() => prog.flush(),
                    _ = cpu_tick.tick() => {
                        // Unreadable now (it was readable at the start):
                        // treated as spent, the call fails closed.
                        if cg.cpu_usage_usec().is_none_or(|u| u >= cpu_budget_usec) {
                            cpu_out = true;
                            stopped = Some(ShellExit::TimedOut);
                        }
                    }
                }
            }
            // Dropping the bridge closes our end of the channel and abandons
            // a callback still waiting (the server is told).
        }

        // The call is over: nothing of it may keep running.
        let ended = guard.stop().await;
        if !eof {
            let drain = async {
                loop {
                    match reader.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => out.push(&buf[..n]),
                    }
                }
            };
            let _ = tokio::time::timeout(DRAIN_MAX, drain).await;
        }
        let status = match status {
            Some(s) => s.ok(),
            None => match tokio::time::timeout(WAIT_MAX, child.wait()).await {
                Ok(s) => s.ok(),
                Err(_) => {
                    let _ = child.start_kill();
                    None
                }
            },
        };
        let oom = cg.oom_kills();
        let pids = cg.pids_limit_hits();
        guard.remove().await;
        ws.invalidate_usage();

        let exit = match (stopped, status) {
            (Some(e), _) => e,
            (None, Some(s)) => match (s.code(), s.signal()) {
                (Some(c), _) => ShellExit::Code(c),
                (None, Some(sig)) => ShellExit::Signal(sig),
                (None, None) => ShellExit::Signal(0),
            },
            (None, None) => ShellExit::Signal(0),
        };
        let (mut content, truncated) = out.finish();
        let mut notes = Vec::new();
        if oom > 0 {
            notes.push(runner.caps.over_memory(&limits, "script"));
        }
        if pids > 0 {
            notes.push(CallCaps::over_processes(&limits));
        }
        notes.push(match exit {
            ShellExit::Code(c) => format!("[exit code {c}]"),
            ShellExit::Signal(s) => format!("[killed by signal {s}]"),
            ShellExit::TimedOut if cpu_out => {
                format!("[killed: CPU time limit of {timeout_s} s reached]")
            }
            ShellExit::TimedOut => {
                format!("[killed: compute time limit of {timeout_s} s reached]")
            }
            ShellExit::Cancelled => "[killed: the call was cancelled]".to_string(),
        });
        notes.push(format!("[tool calls: {}]", calls.load(Ordering::Relaxed)));
        let contained = ended.confirmed && !ended.kill_failed;
        if !ended.confirmed {
            notes.push(
                "[could not stop every process of the script: some may still be running]"
                    .to_string(),
            );
        } else if ended.kill_failed {
            notes.push(
                "[could not stop every process through its cgroup (cgroup.kill failed): they \
                 were killed one by one]"
                    .to_string(),
            );
        }
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&notes.join("\n"));
        Ok(CodeResult {
            content,
            truncated,
            exit,
            contained,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    #[test]
    fn mcp_names_are_relayed_and_nothing_else_looks_like_one() {
        assert!(is_mcp_name("mcp__github__create_issue"));
        assert!(!is_mcp_name("mcp_github"));
        assert!(!is_mcp_name("mcp__a/b"));
        assert!(!is_mcp_name(&format!("mcp__{}", "a".repeat(64))));
        assert!(MODULE_SOURCE.contains("def mcp_call("));
    }

    #[test]
    fn the_module_offers_exactly_the_script_tools() {
        for t in SCRIPT_TOOLS {
            assert!(
                MODULE_SOURCE.contains(&format!("def {t}(")),
                "{t} missing from neo_tools"
            );
        }
        for t in ["execute_code", "delegate_task", "clarify"] {
            assert!(!SCRIPT_TOOLS.contains(&t));
            assert!(!MODULE_SOURCE.contains(&format!("def {t}(")), "{t}");
        }
        assert!(MODULE_SOURCE.contains(&format!("MAX_CALLS = {MAX_TOOL_CALLS}")));
    }

    #[test]
    fn the_init_line_is_one_json_line() {
        let b = init_line("print('a')\nprint(\"b\")", None);
        assert_eq!(b.iter().filter(|c| **c == b'\n').count(), 1);
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["module"], MODULE_SOURCE);
        assert_eq!(v["script"], "print('a')\nprint(\"b\")");
    }

    /// The bridge against a fake script, with a port connected to nothing
    /// (every relayed request fails with `no_server`).
    #[tokio::test]
    async fn the_bridge_enforces_the_allowlist_and_the_cap() {
        let (ours, theirs) = tokio::net::UnixStream::pair().unwrap();
        let (rd, wr) = ours.into_split();
        let calls = AtomicUsize::new(0);
        let port = CallbackPort::detached();
        let script = async {
            let (r, mut w) = theirs.into_split();
            let mut r = tokio::io::BufReader::new(r);
            let mut line = String::new();
            r.read_line(&mut line).await.unwrap();
            let init: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(init["script"], "code");
            let mut ask = async |l: String| {
                w.write_all(l.as_bytes()).await.unwrap();
                let mut a = String::new();
                r.read_line(&mut a).await.unwrap();
                serde_json::from_str::<Value>(&a).unwrap()
            };
            let a = ask("not json\n".into()).await;
            assert_eq!(a, json!({"id": null, "ok": false, "error": "bad_request"}));
            let a = ask(r#"{"id":1,"tool":"execute_code","args":{}}"#.to_string() + "\n").await;
            assert_eq!(a["error"], "tool_not_allowed: execute_code");
            assert_eq!(a["id"], 1);
            for i in 0..MAX_TOOL_CALLS {
                let a = ask(format!(
                    "{{\"id\":{},\"tool\":\"read_file\",\"args\":{{\"path\":\"x\"}}}}\n",
                    i + 2
                ))
                .await;
                assert_eq!(a["error"], "no_server", "{a}");
            }
            let a = ask(r#"{"id":99,"tool":"read_file","args":{}}"#.to_string() + "\n").await;
            assert_eq!(
                a,
                json!({"id": 99, "ok": false, "error": "tool_call_limit"})
            );
        };
        let served = bridge(rd, wr, init_line("code", None), &port, &calls);
        tokio::select! {
            () = script => {}
            () = served => panic!("the bridge stopped early"),
        }
        assert_eq!(calls.load(Ordering::Relaxed), MAX_TOOL_CALLS);
    }

    #[tokio::test]
    async fn the_bridge_ends_when_the_script_closes_its_end() {
        let (ours, theirs) = tokio::net::UnixStream::pair().unwrap();
        let (rd, wr) = ours.into_split();
        drop(theirs);
        let calls = AtomicUsize::new(0);
        let port = CallbackPort::detached();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            bridge(rd, wr, init_line("x", None), &port, &calls),
        )
        .await
        .expect("the bridge kept running");
    }

    #[test]
    fn find_python_only_returns_an_executable() {
        if let Some(p) = find_python() {
            assert!(is_executable(&p));
        }
        assert!(!is_executable(Path::new("/nonexistent/python3")));
    }
}
