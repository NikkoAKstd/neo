//! `shell_exec`: `/bin/sh -c` in the session workspace, confined by a cgroup
//! v2 sub-cgroup per call ([`super::cgroup`]).
//!
//! The child, between fork and exec: joins the call cgroup (so every
//! descendant is confined from its first instruction), starts a new session,
//! enters the workspace by descriptor, lowers `RLIMIT_NOFILE` and
//! `RLIMIT_CORE`, and closes every descriptor above 2. Its environment is
//! exactly `PATH`, `HOME`, `LANG`; stdin is `/dev/null`; stdout and stderr
//! share one pipe.
//!
//! The call ends when `sh` exits, on the time limit, or on cancel. In every
//! case the whole cgroup is then killed (`cgroup.kill`): no process outlives
//! its call, background ones included, and a call whose future is dropped
//! kills its cgroup too. Output keeps its beginning and its end; bytes that
//! are not UTF-8 are replaced, never passed through.

// The capture and progress helpers are only driven by the Linux runner (they
// are unit tested everywhere).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use neo_core::call_limits::CallLimits;
use neo_core::netpolicy::NetSettings;

use super::cgroup::{CallCaps, CgroupLimits, Delegation};
use super::compact::Compactor;
use super::net::{self, NetPlan};
use super::server::{CallCtx, ExecCall};
use super::workspace::WorkspaceRoot;
use super::Output;
use crate::wire::Limits;

/// Output kept for the model: the beginning and the end.
pub const SHELL_OUTPUT_MAX: usize = 64 * 1024;
/// Default and largest time limit, seconds.
pub const SHELL_DEFAULT_TIMEOUT_S: u64 = 60;
pub const SHELL_MAX_TIMEOUT_S: u64 = 300;
/// Largest progress chunk, and the pace of progress (10 per second at most).
pub const PROGRESS_CHUNK_MAX: usize = 4096;
pub const PROGRESS_EVERY_MS: u64 = 100;
/// Room kept in the output for the omission marker and the footers.
const FOOTER_RESERVE: usize = 512;
/// The whole environment of the shell, besides `HOME`.
pub(super) const SHELL_PATH: &str = "/usr/local/bin:/usr/bin:/bin";
pub(super) const SHELL_LANG: &str = "C.UTF-8";

const NO_CGROUP: &str = "shell_exec is unavailable: the tool daemon has no usable delegated \
                         cgroup v2 to confine commands, so the command was not run";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellArgs {
    pub command: String,
    pub timeout_s: Option<u64>,
}

/// The arguments of the `shell_exec` tool on the wire: [`ShellArgs`] plus the folder to start in
/// (`@name[/rel]`: a host root; absent: the session workspace).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShellCall {
    command: String,
    timeout_s: Option<u64>,
    cwd: Option<String>,
    /// The server's network policy (`tools.network`). The daemon applies the stricter of this
    /// and its own ceiling; absent means "open" from the server's side.
    net: Option<NetSettings>,
    /// The host roots the server grants this call (`hroots`): the daemon's own list is
    /// intersected with it. Absent: the daemon's list as it is.
    hroots: Option<Vec<neo_core::profile_policy::RootGrant>>,
    /// Set by the server for a command of the model alone: its output may be shortened.
    #[serde(default)]
    compact: bool,
    /// What the server allows this command (`tools.limits`); absent: the daemon's own choice.
    caps: Option<CallLimits>,
}

/// What a confined call runs: a shell command line, or one program with its arguments and
/// extra environment variables (no shell: nothing is interpreted, nothing can be injected).
#[derive(Debug, Clone, Copy)]
pub enum Spawn<'a> {
    Shell(&'a str),
    /// The same, its output shortened when rtk knows how ([`super::compact`]).
    Compact(&'a str, &'a Compactor),
    Program {
        program: &'a str,
        args: &'a [String],
        /// Added to `PATH`, `HOME`, `LANG`: the only variables the program sees besides them.
        env: &'a [(String, String)],
    },
}

/// How the command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellExit {
    /// `sh` exited with this code.
    Code(i32),
    /// `sh` was killed by this signal (the memory limit kills with SIGKILL).
    Signal(i32),
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct ShellResult {
    pub content: String,
    pub truncated: bool,
    pub exit: ShellExit,
    /// Every process of the call was confirmed stopped through the cgroup.
    /// `false` makes the call fail whatever its exit code.
    pub contained: bool,
}

pub struct ShellRunner {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    root: Arc<WorkspaceRoot>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    workspaces: PathBuf,
    cgroups: Option<Delegation>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    caps: CallCaps,
    /// Test seam: the write to `cgroup.kill` fails, as if the cgroup file
    /// system refused it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    kill_fault: bool,
    /// The daemon's own network policy: a ceiling the server's request can only tighten.
    net_ceiling: NetSettings,
    compactor: Option<Compactor>,
}

impl ShellRunner {
    /// `workspaces` is the directory `root` was opened from (the shell's
    /// `HOME` is the session directory in it). `cgroups: None` means no
    /// usable delegated cgroup: every call is refused, never run unconfined.
    pub fn new(
        root: Arc<WorkspaceRoot>,
        workspaces: PathBuf,
        cgroups: Option<Delegation>,
    ) -> ShellRunner {
        let workspaces = std::fs::canonicalize(&workspaces).unwrap_or(workspaces);
        ShellRunner {
            root,
            workspaces,
            cgroups,
            caps: CallCaps::default(),
            kill_fault: false,
            net_ceiling: NetSettings::default(),
            compactor: None,
        }
    }

    /// With the limits of the calls (default: the least a call gets).
    pub fn with_caps(mut self, caps: CallCaps) -> ShellRunner {
        self.caps = caps;
        self
    }

    /// With the rtk that shortens the output of the calls marked `compact`.
    pub fn with_compactor(mut self, rtk: Option<Compactor>) -> ShellRunner {
        self.compactor = rtk;
        self
    }

    /// Sets the daemon's own network policy (default: `open`, the historical behaviour).
    pub fn with_network_ceiling(mut self, ceiling: NetSettings) -> ShellRunner {
        self.net_ceiling = ceiling;
        self
    }

    /// Test seam only: makes every write to `cgroup.kill` fail, to exercise
    /// the fallback that stops the processes one by one.
    #[doc(hidden)]
    pub fn inject_cgroup_kill_failure(&mut self) {
        self.kill_fault = true;
    }

    /// Runs one command. `Err` is a refusal for the model: nothing ran.
    pub async fn run(
        &self,
        session: &str,
        args: ShellArgs,
        limits: Limits,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
    ) -> Result<ShellResult, String> {
        self.run_in(session, args, None, limits, cancel, progress)
            .await
    }

    /// Like [`ShellRunner::run`], starting in `cwd` (`@name[/rel]`) instead of the workspace.
    pub async fn run_in(
        &self,
        session: &str,
        args: ShellArgs,
        cwd: Option<&str>,
        limits: Limits,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
    ) -> Result<ShellResult, String> {
        self.run_in_net(
            session,
            args,
            cwd,
            None,
            limits,
            cancel,
            progress,
            &std::collections::BTreeMap::new(),
        )
        .await
    }

    /// Like [`ShellRunner::run_in`], with the network policy the server asked for: the
    /// effective policy is the stricter of it and the daemon's ceiling.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_in_net(
        &self,
        session: &str,
        args: ShellArgs,
        cwd: Option<&str>,
        net: Option<&NetSettings>,
        limits: Limits,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
        env_secrets: &std::collections::BTreeMap<String, String>,
    ) -> Result<ShellResult, String> {
        self.run_command(
            session,
            args,
            cwd,
            net,
            None,
            limits,
            cancel,
            progress,
            env_secrets,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_command(
        &self,
        session: &str,
        args: ShellArgs,
        cwd: Option<&str>,
        net: Option<&NetSettings>,
        caps: Option<&CallLimits>,
        limits: Limits,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
        env_secrets: &std::collections::BTreeMap<String, String>,
        compact: bool,
    ) -> Result<ShellResult, String> {
        if args.command.trim().is_empty() {
            return Err("invalid arguments: `command` must not be empty".to_string());
        }
        if args.command.contains('\0') {
            return Err("invalid arguments: `command` contains a NUL byte".to_string());
        }
        let Some(cgroups) = &self.cgroups else {
            return Err(NO_CGROUP.to_string());
        };
        let timeout_s = args
            .timeout_s
            .unwrap_or(SHELL_DEFAULT_TIMEOUT_S)
            .clamp(1, SHELL_MAX_TIMEOUT_S)
            .min(limits.timeout_s.max(1));
        let cap = SHELL_OUTPUT_MAX.min(limits.max_output);
        let rtk = self.compactor.as_ref().filter(|_| compact);
        // Nobody was asked about this one: it is our rtk that runs, or nothing.
        let recall = super::compact::recall(&args.command).filter(|_| compact);
        let (program, quiet);
        let spawn = match (rtk, &recall) {
            (Some(rtk), Some(argv)) => {
                program = rtk.program();
                quiet = [("RTK_TELEMETRY_DISABLED".to_string(), "1".to_string())];
                Spawn::Program {
                    program: &program,
                    args: argv,
                    env: &quiet,
                }
            }
            (None, Some(_)) => {
                return Err("rtk is not installed here: no output was shortened".to_string())
            }
            (Some(rtk), None) => Spawn::Compact(&args.command, rtk),
            (None, None) => Spawn::Shell(&args.command),
        };
        self.run_confined(
            cgroups,
            session,
            spawn,
            cwd,
            net::plan(&net::effective(&self.net_ceiling, net)),
            self.caps.limits(caps),
            timeout_s,
            cap,
            cancel,
            progress,
            env_secrets,
        )
        .await
    }

    /// Runs one program with its arguments in the same confinement as `shell_exec` (call cgroup,
    /// workspace, `RLIMIT`s, whole cgroup killed at the end). `Err` is a refusal: nothing ran.
    pub async fn run_program(
        &self,
        session: &str,
        spawn: Spawn<'_>,
        caps: Option<&CallLimits>,
        limits: Limits,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
    ) -> Result<ShellResult, String> {
        let Some(cgroups) = &self.cgroups else {
            return Err(NO_CGROUP.to_string());
        };
        let timeout_s = limits.timeout_s.clamp(1, SHELL_MAX_TIMEOUT_S);
        let cap = SHELL_OUTPUT_MAX.min(limits.max_output);
        // `cli_run` programs (declared by a human, they need their API) are not under
        // `tools.network`: see the network threat model.
        self.run_confined(
            cgroups,
            session,
            spawn,
            None,
            NetPlan::Open,
            self.caps.limits(caps),
            timeout_s,
            cap,
            cancel,
            progress,
            &std::collections::BTreeMap::new(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    async fn run_confined(
        &self,
        cgroups: &Delegation,
        session: &str,
        spawn: Spawn<'_>,
        cwd: Option<&str>,
        net: NetPlan,
        limits: CgroupLimits,
        timeout_s: u64,
        cap: usize,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
        env_secrets: &std::collections::BTreeMap<String, String>,
    ) -> Result<ShellResult, String> {
        #[cfg(target_os = "linux")]
        {
            linux::run(
                self,
                cgroups,
                session,
                spawn,
                cwd,
                net,
                limits,
                timeout_s,
                cap,
                cancel,
                progress,
                env_secrets,
            )
            .await
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                cgroups, session, spawn, cwd, net, limits, timeout_s, cap, cancel, progress,
            );
            Err("shell_exec only runs on Linux".to_string())
        }
    }

    /// The `shell_exec` tool of the daemon.
    pub async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        if call.tool != "shell_exec" {
            return Err("unknown_tool".to_string());
        }
        let refused = |content: String| Output {
            ok: false,
            content,
            truncated: false,
        };
        let mut env = call.env_secrets;
        env.extend(call.env_vars);
        let parsed: ShellCall = match serde_json::from_value(call.args) {
            Ok(a) => a,
            Err(e) => return Ok(refused(format!("invalid arguments: {e}"))),
        };
        if let Err(e) = self
            .root
            .check_cwd_grants(parsed.cwd.as_deref(), parsed.hroots.as_deref())
        {
            return Ok(refused(format!("cannot use that folder: {e}")));
        }
        let args = ShellArgs {
            command: parsed.command,
            timeout_s: parsed.timeout_s,
        };
        Ok(
            match self
                .run_command(
                    &call.session_id,
                    args,
                    parsed.cwd.as_deref(),
                    parsed.net.as_ref(),
                    parsed.caps.as_ref(),
                    call.limits,
                    ctx.cancel,
                    ctx.progress,
                    &env,
                    parsed.compact,
                )
                .await
            {
                Ok(r) => Output {
                    ok: r.exit == ShellExit::Code(0) && r.contained,
                    content: r.content,
                    truncated: r.truncated,
                },
                Err(m) => refused(m),
            },
        )
    }
}

/// Takes the keys of `shell_exec` that belong to background mode out of `args` and says whether
/// the call is one: `None` for an ordinary foreground call (the keys are gone; `proc`, set by the
/// server, is dropped too); `Some(Ok)` for a background or `pty` call (the arguments keep
/// `pty`, `watch_patterns`, `notify_on_complete` and `proc` for the process runner); `Some(Err)`
/// for options that make no sense in the foreground (the call is refused with a teaching text).
pub(super) fn split_background(args: &mut serde_json::Value) -> Option<Result<(), String>> {
    let serde_json::Value::Object(m) = args else {
        return None;
    };
    let truthy = |m: &serde_json::Map<String, serde_json::Value>, k: &str| {
        m.get(k)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    let background = truthy(m, "background");
    let pty = truthy(m, "pty");
    let notify = truthy(m, "notify_on_complete");
    let heartbeat = m
        .get("heartbeat_s")
        .and_then(serde_json::Value::as_u64)
        .is_some_and(|n| n > 0);
    let watch = m
        .get("watch_patterns")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|a| !a.is_empty());
    m.remove("background");
    if background || pty {
        return Some(Ok(()));
    }
    m.remove("pty");
    m.remove("notify_on_complete");
    m.remove("watch_patterns");
    m.remove("heartbeat_s");
    m.remove("proc");
    if notify || watch || heartbeat {
        return Some(Err(
            "`notify_on_complete`, `watch_patterns` and `heartbeat` need `background: true`: a foreground \
             command already returns when it ends"
                .to_string(),
        ));
    }
    None
}

/// Number of bytes at the end of `b` that start a character whose end is
/// missing (0 when `b` ends on a boundary or on invalid bytes).
pub(super) fn incomplete_tail(b: &[u8]) -> usize {
    let n = b.len();
    for back in 1..=3.min(n) {
        let c = b[n - back];
        if c & 0xC0 == 0x80 {
            continue;
        }
        let len = match c {
            0xC2..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF4 => 4,
            _ => 1,
        };
        return if len > back { back } else { 0 };
    }
    0
}

/// Cuts `s` to its last `max` bytes on a character boundary.
fn clamp_front(s: String, max: usize) -> String {
    if s.len() <= max {
        return s;
    }
    let mut start = s.len() - max;
    while !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

/// The output of a command: the first and the last bytes, and a count.
pub(super) struct Capture {
    half: usize,
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    total: u64,
}

impl Capture {
    /// Keeps at most `cap` bytes of text in all, footers included.
    pub(super) fn new(cap: usize) -> Capture {
        let half = cap.saturating_sub(FOOTER_RESERVE) / 2;
        Capture {
            half,
            head: Vec::new(),
            tail: std::collections::VecDeque::new(),
            total: 0,
        }
    }

    pub(super) fn push(&mut self, mut b: &[u8]) {
        self.total += b.len() as u64;
        let room = self.half - self.head.len();
        let n = room.min(b.len());
        self.head.extend_from_slice(&b[..n]);
        b = &b[n..];
        if b.len() >= self.half {
            self.tail.clear();
            self.tail.extend(&b[b.len() - self.half..]);
            return;
        }
        let over = (self.tail.len() + b.len()).saturating_sub(self.half);
        self.tail.drain(..over);
        self.tail.extend(b);
    }

    /// The text (lossy UTF-8) and whether anything was left out.
    pub(super) fn finish(self) -> (String, bool) {
        let tail: Vec<u8> = self.tail.into();
        let kept = (self.head.len() + tail.len()) as u64;
        if kept == self.total {
            let mut all = self.head.clone();
            all.extend_from_slice(&tail);
            let text = String::from_utf8_lossy(&all).into_owned();
            if text.len() <= 2 * self.half {
                return (text, false);
            }
        }
        // Do not cut characters at the seams.
        let head = &self.head[..self.head.len() - incomplete_tail(&self.head)];
        let skip = tail
            .iter()
            .take(3)
            .take_while(|c| **c & 0xC0 == 0x80)
            .count();
        let head = super::server::clamp(String::from_utf8_lossy(head).into_owned(), self.half).0;
        let tail = clamp_front(
            String::from_utf8_lossy(&tail[skip..]).into_owned(),
            self.half,
        );
        // The seams must not show half a token (a secret is masked after this cut, by its shape).
        let head = crate::wire::drop_partial_tail(head);
        let tail = crate::wire::drop_partial_head(tail);
        let omitted = self.total - kept;
        let marker = if omitted > 0 {
            format!("\n[... {omitted} bytes of output omitted ...]\n")
        } else {
            "\n[... output shortened ...]\n".to_string()
        };
        (format!("{head}{marker}{tail}"), true)
    }
}

/// Progress for the server: at most [`PROGRESS_CHUNK_MAX`] bytes every
/// [`PROGRESS_EVERY_MS`]; what does not fit in a window is dropped (the
/// final output keeps the beginning and the end anyway).
pub(super) struct Progress {
    tx: mpsc::Sender<String>,
    pending: Vec<u8>,
}

impl Progress {
    pub(super) fn new(tx: mpsc::Sender<String>) -> Progress {
        Progress {
            tx,
            pending: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, b: &[u8]) {
        let room = PROGRESS_CHUNK_MAX.saturating_sub(self.pending.len());
        self.pending.extend_from_slice(&b[..room.min(b.len())]);
    }

    pub(super) fn flush(&mut self) {
        let keep = incomplete_tail(&self.pending);
        let ready = self.pending.len() - keep;
        if ready == 0 {
            return;
        }
        let text = String::from_utf8_lossy(&self.pending[..ready]).into_owned();
        self.pending.drain(..ready);
        let (text, _) = super::server::clamp(text, PROGRESS_CHUNK_MAX);
        // Never block the reader on a slow consumer.
        let _ = self.tx.try_send(text);
    }
}

/// Process plumbing shared with [`super::code`]: the call cgroup guard, the
/// bounded stop, and the set-up of the child between fork and exec.
#[cfg(target_os = "linux")]
pub(super) mod linux {
    use std::io;
    use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd};
    use std::os::unix::process::ExitStatusExt;
    use std::process::Stdio;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use tokio::io::AsyncReadExt;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use super::super::cgroup::{CallCaps, Cgroup, CgroupLimits, Delegation};
    use super::super::net::NetPlan;
    use super::super::netns::{self, ChildNet};
    use super::{
        Capture, Progress, ShellExit, ShellResult, ShellRunner, PROGRESS_EVERY_MS, SHELL_LANG,
        SHELL_PATH,
    };

    /// Numbers the call cgroups (`shell_exec` and `execute_code` alike).
    pub(in crate::daemon) static CALLS: AtomicU64 = AtomicU64::new(0);
    /// Descriptors the shell may open.
    const SHELL_NOFILE: u64 = 1024;
    /// How long the pipe is drained once the group is killed.
    pub(in crate::daemon) const DRAIN_MAX: Duration = Duration::from_secs(2);
    /// How long the processes get to be gone once killed.
    const STOP_MAX: Duration = Duration::from_secs(3);
    /// How long `sh` is waited for once everything was killed.
    pub(in crate::daemon) const WAIT_MAX: Duration = Duration::from_secs(2);
    /// Where the callback channel of `execute_code` lands in the child.
    pub(in crate::daemon) const CHANNEL_FD: RawFd = 3;

    /// Kills and removes the call cgroup when the call ends in any way,
    /// including when its future is dropped mid-run.
    pub(in crate::daemon) struct Guard {
        pub(in crate::daemon) cg: Option<Arc<Cgroup>>,
        /// Process group of `sh` (its pid: `setsid` made it a leader).
        pub(in crate::daemon) pgid: Option<i32>,
        pub(in crate::daemon) fault: bool,
    }

    /// `cgroup.kill`, or the injected failure of the test seam.
    fn kill_cgroup(cg: &Cgroup, fault: bool) -> io::Result<()> {
        if fault {
            return Err(io::Error::other("injected cgroup.kill failure"));
        }
        cg.kill_all()
    }

    /// How a call's processes were stopped.
    #[derive(Clone, Copy)]
    pub(in crate::daemon) struct Stopped {
        /// `cgroup.kill` failed; the fallback killed the processes one by one.
        pub(in crate::daemon) kill_failed: bool,
        /// The cgroup was seen empty within [`STOP_MAX`].
        pub(in crate::daemon) confirmed: bool,
    }

    /// Stops every process of the call, bounded by [`STOP_MAX`] (blocking).
    ///
    /// `cgroup.kill` takes the whole sub-tree at once. Should it fail, the
    /// error is logged and the fallback kills the process group of `sh`,
    /// freezes the cgroup (no new fork) and kills every pid it lists until
    /// it is empty. A process that left the group by `setsid` is still in
    /// the cgroup, so it is reached too.
    fn stop_all(cg: &Cgroup, pgid: Option<i32>, fault: bool) -> Stopped {
        use rustix::process::{kill_process, kill_process_group, Pid, Signal};
        let kill_failed = match kill_cgroup(cg, fault) {
            Ok(()) => false,
            Err(e) => {
                eprintln!(
                    "neo-toolrunner: cgroup.kill failed ({e}); killing the processes of the \
                     call one by one"
                );
                true
            }
        };
        if kill_failed {
            if let Some(p) = pgid.and_then(Pid::from_raw) {
                let _ = kill_process_group(p, Signal::KILL);
            }
            let _ = cg.freeze();
        }
        let deadline = Instant::now() + STOP_MAX;
        loop {
            if !cg.populated() {
                return Stopped {
                    kill_failed,
                    confirmed: true,
                };
            }
            if Instant::now() >= deadline {
                eprintln!("neo-toolrunner: processes of a call could not be stopped");
                return Stopped {
                    kill_failed,
                    confirmed: false,
                };
            }
            if kill_failed {
                for pid in cg.pids().unwrap_or_default() {
                    if let Some(p) = Pid::from_raw(pid) {
                        let _ = kill_process(p, Signal::KILL);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    impl Guard {
        /// Normal end: stop everything (bounded), then remove the cgroup.
        pub(in crate::daemon) async fn stop(&mut self) -> Stopped {
            let Some(cg) = self.cg.clone() else {
                return Stopped {
                    kill_failed: false,
                    confirmed: true,
                };
            };
            let (pgid, fault) = (self.pgid, self.fault);
            let stopped = tokio::task::spawn_blocking(move || stop_all(&cg, pgid, fault))
                .await
                .unwrap_or(Stopped {
                    kill_failed: true,
                    confirmed: false,
                });
            stopped
        }

        pub(in crate::daemon) async fn remove(mut self) {
            let Some(cg) = self.cg.take() else { return };
            let _ = tokio::task::spawn_blocking(move || {
                if let Err(e) = cg.remove() {
                    eprintln!("neo-toolrunner: cannot remove a call cgroup: {e}");
                }
            })
            .await;
        }
    }

    impl Drop for Guard {
        /// The call was abandoned mid-run: stop and remove on a thread (both
        /// wait for the processes to exit).
        fn drop(&mut self) {
            if let Some(cg) = self.cg.take() {
                let (pgid, fault) = (self.pgid, self.fault);
                std::thread::spawn(move || {
                    stop_all(&cg, pgid, fault);
                    let _ = cg.remove();
                });
            }
        }
    }

    /// Between fork and exec: only async-signal-safe system calls, no
    /// allocation. `channel`, when given, becomes descriptor [`CHANNEL_FD`]
    /// in the child and is the only one above 2 to cross exec.
    pub(in crate::daemon) fn child_setup(
        procs: RawFd,
        workspace: RawFd,
        channel: Option<RawFd>,
        net: ChildNet,
    ) -> io::Result<()> {
        use rustix::process::{setrlimit, Resource, Rlimit};
        // SAFETY: both descriptors are open in the parent until `spawn`
        // returns, so they are open in the child.
        let (procs, workspace) = unsafe {
            (
                BorrowedFd::borrow_raw(procs),
                BorrowedFd::borrow_raw(workspace),
            )
        };
        // Join the call cgroup first: everything below runs confined.
        rustix::io::write(procs, b"0")?;
        // Own session and process group, no controlling terminal.
        rustix::process::setsid()?;
        rustix::process::fchdir(workspace)?;
        setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(SHELL_NOFILE),
                maximum: Some(SHELL_NOFILE),
            },
        )?;
        setrlimit(
            Resource::Core,
            Rlimit {
                current: Some(0),
                maximum: Some(0),
            },
        )?;
        // Own network namespace, before any descriptor is replaced: `net` may name one.
        netns::child_net(net)?;
        // `procs` and `workspace` are no longer needed: either may be
        // replaced by the channel here.
        let first_closed = match channel {
            None => 3u32,
            Some(fd) => {
                // SAFETY: plain descriptor calls. `dup2` leaves the copy
                // without close-on-exec; a descriptor already at its place
                // has the flag cleared instead.
                let r = unsafe {
                    if fd == CHANNEL_FD {
                        libc::fcntl(CHANNEL_FD, libc::F_SETFD, 0)
                    } else {
                        libc::dup2(fd, CHANNEL_FD)
                    }
                };
                if r < 0 {
                    return Err(io::Error::last_os_error());
                }
                CHANNEL_FD as u32 + 1
            }
        };
        // Nothing but 0, 1, 2 (and the channel) crosses exec, whatever the
        // daemon left open.
        // SAFETY: close_range takes plain integers; Linux 5.9 or later.
        let r = unsafe { libc::syscall(libc::SYS_close_range, first_closed, u32::MAX, 0u32) };
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run(
        runner: &ShellRunner,
        cgroups: &Delegation,
        session: &str,
        spawn: super::Spawn<'_>,
        cwd: Option<&str>,
        net: NetPlan,
        limits: CgroupLimits,
        timeout_s: u64,
        cap: usize,
        cancel: CancellationToken,
        progress: mpsc::Sender<String>,
        env_secrets: &std::collections::BTreeMap<String, String>,
    ) -> Result<ShellResult, String> {
        let ws = runner
            .root
            .workspace(session)
            .map_err(|e| format!("cannot open the workspace: {e}"))?;
        // The folder the command starts in: the workspace, or one of a host root (`@name/...`,
        // refused when sensitive, outside the root, a link, or a `ro` root not mounted read-only).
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
            fault: runner.kill_fault,
        };
        let procs = std::fs::OpenOptions::new()
            .write(true)
            .open(cg.procs_file())
            .map_err(|e| format!("cannot open the cgroup of the call: {e}"))?;

        let (rd, wr) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
            .map_err(|e| format!("cannot create a pipe: {e}"))?;
        let wr2: OwnedFd = wr
            .try_clone()
            .map_err(|e| format!("cannot create a pipe: {e}"))?;
        let program_name = match spawn {
            super::Spawn::Shell(_) | super::Spawn::Compact(..) => "/bin/sh".to_string(),
            super::Spawn::Program { program, .. } => program.to_string(),
        };
        let isolation = netns::Isolation::new(&net)?;
        let mut cmd = match spawn {
            super::Spawn::Shell(command) => {
                let mut c = tokio::process::Command::new("/bin/sh");
                c.arg("-c").arg(command);
                c
            }
            super::Spawn::Compact(command, rtk) => {
                let mut c = tokio::process::Command::new("/bin/sh");
                c.args(["-c", super::super::compact::SCRIPT, "sh", command])
                    .arg(rtk.config());
                c
            }
            super::Spawn::Program { program, args, .. } => {
                let mut c = tokio::process::Command::new(program);
                c.args(args);
                c
            }
        };
        cmd.env_clear()
            .env("PATH", SHELL_PATH)
            .env("HOME", runner.workspaces.join(session))
            .env("LANG", SHELL_LANG)
            // Marque le bac à sable : `neo plugins install` y refuse d'écrire.
            .env(neo_core::SANDBOX_ENV, "1");
        // Inject secrets from server (tools.secrets_passthrough)
        for (k, v) in env_secrets {
            cmd.env(k, v);
        }
        if let super::Spawn::Program { env, .. } = spawn {
            for (k, v) in env {
                cmd.env(k, v);
            }
        }
        if let super::Spawn::Compact(_, rtk) = spawn {
            // After the environment of the profile, which may have its own `PATH`.
            let path = env_secrets.get("PATH").map_or(SHELL_PATH, String::as_str);
            cmd.envs(rtk.env(path));
        }
        for (k, v) in isolation.env() {
            cmd.env(k, v);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(wr))
            .stderr(Stdio::from(wr2))
            .kill_on_drop(true);
        let (procs_fd, ws_fd) = (procs.as_raw_fd(), start.as_raw_fd());
        let child_net = isolation.child();
        // SAFETY: `child_setup` only makes async-signal-safe system calls.
        unsafe {
            cmd.pre_exec(move || child_setup(procs_fd, ws_fd, None, child_net));
        }
        let spawned = cmd.spawn();
        // Our copies of the write end must go, or the pipe never ends.
        drop(cmd);
        drop(procs);
        let mut child = spawned.map_err(|e| isolation.spawn_error(&program_name, &e))?;
        guard.pgid = child.id().and_then(|p| i32::try_from(p).ok());
        // The filtering proxy of the call (`allowlist`), alive until the call ends.
        let _proxy = isolation.started()?;
        let mut reader = tokio::net::unix::pipe::Receiver::from_owned_fd(rd)
            .map_err(|e| format!("cannot read the output: {e}"))?;

        let start = Instant::now();
        let timeout = Duration::from_secs(timeout_s);
        let mut out = Capture::new(cap);
        let mut prog = Progress::new(progress);
        let mut tick = tokio::time::interval(Duration::from_millis(PROGRESS_EVERY_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let mut buf = vec![0u8; 16 * 1024];
        let mut eof = false;
        let mut status = None;
        let mut stopped = None;
        while status.is_none() && stopped.is_none() {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    // The server's own time limit cancels the token too.
                    stopped = Some(if start.elapsed() + Duration::from_secs(1) >= timeout {
                        ShellExit::TimedOut
                    } else {
                        ShellExit::Cancelled
                    });
                }
                _ = &mut deadline => stopped = Some(ShellExit::TimedOut),
                r = reader.read(&mut buf), if !eof => match r {
                    Ok(0) | Err(_) => eof = true,
                    Ok(n) => {
                        out.push(&buf[..n]);
                        prog.push(&buf[..n]);
                    }
                },
                s = child.wait() => status = Some(s),
                _ = tick.tick() => prog.flush(),
            }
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
            // Bounded: `sh` may be out of reach when nothing could be killed.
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
            notes.push(runner.caps.over_memory(&limits, "command"));
        }
        if pids > 0 {
            notes.push(CallCaps::over_processes(&limits));
        }
        notes.push(match exit {
            ShellExit::Code(c) => format!("[exit code {c}]"),
            ShellExit::Signal(s) => format!("[killed by signal {s}]"),
            ShellExit::TimedOut => format!("[killed: time limit of {timeout_s} s reached]"),
            ShellExit::Cancelled => "[killed: the call was cancelled]".to_string(),
        });
        let contained = ended.confirmed && !ended.kill_failed;
        if !ended.confirmed {
            notes.push(
                "[could not stop every process of the command: some may still be running]"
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
        Ok(ShellResult {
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

    #[test]
    fn capture_keeps_everything_that_fits() {
        let mut c = Capture::new(4096);
        c.push(b"hello ");
        c.push("wörld".as_bytes());
        assert_eq!(c.finish(), ("hello wörld".to_string(), false));
    }

    #[test]
    fn capture_keeps_start_and_end_within_the_cap() {
        let mut c = Capture::new(2048);
        let text: String = (0..2000).map(|i| format!("{i}é\n")).collect();
        for chunk in text.as_bytes().chunks(7) {
            c.push(chunk);
        }
        let (t, cut) = c.finish();
        assert!(cut);
        assert!(t.len() <= 2048);
        assert!(t.starts_with("0é\n1é\n"), "{t}");
        assert!(t.ends_with("1998é\n1999é\n"), "{t}");
        assert!(t.contains("bytes of output omitted"));
        assert!(!t.contains('\u{FFFD}'), "a seam cut a character");
    }

    #[test]
    fn capture_replaces_invalid_bytes_within_the_cap() {
        let mut c = Capture::new(1024);
        c.push(&[0xFF; 5000]);
        let (t, cut) = c.finish();
        assert!(cut);
        assert!(t.len() <= 1024);
        assert!(t.starts_with('\u{FFFD}'));
    }

    #[test]
    fn progress_chunks_are_bounded_and_keep_characters_whole() {
        let (tx, mut rx) = mpsc::channel(8);
        let mut p = Progress {
            tx,
            pending: Vec::new(),
        };
        p.push(&[b'a'; 10_000]);
        p.flush();
        assert_eq!(rx.try_recv().unwrap().len(), PROGRESS_CHUNK_MAX);
        p.push(&"é".as_bytes()[..1]);
        p.flush();
        assert!(rx.try_recv().is_err(), "half a character was sent");
        p.push(&"é".as_bytes()[1..]);
        p.flush();
        assert_eq!(rx.try_recv().unwrap(), "é");
    }
}
