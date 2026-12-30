//! `execute_code` without the tool daemon: a `python3 -I` of this machine, in the folder of the session, under
//! the account of the person. The same script, module and protocol as in the daemon (`daemon/code.rs`).
//!
//! What the daemon does with a cgroup is done here with what every Unix has:
//! - **everything the script started is stopped** when it ends, reaches its limit or is cancelled, what left
//!   its process group included (see [`super::proc`]). A script says when it is over and waits for an answer,
//!   so its children are looked up while they are still under it;
//! - **time**: the limit counts the time spent outside tool calls, as in the daemon (an approval may take
//!   minutes), and each process may use that much processor time; the whole call has a ceiling.
//!
//! What cannot be done here, and is said on the card: **nothing is isolated**. The script itself reads, writes
//! and connects as the person; only what it asks through `neo_tools` goes through the approvals.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;

use super::disk::{without_keys, Ends};
use super::proc::{own_session, Family, LOOK_EVERY};
use super::{lock, Local, NO_FOLDER};
use crate::clock::ComputeClock;
use crate::code::{code_arg, schema_of, state_args, Nested, MAX_TRANSCRIPT_BYTES, NAME};
use crate::daemon::code::{
    bridge, init, line_of, random_key, Relay, BOOTSTRAP, CODE_MAX_TIMEOUT_S, CODE_OUTPUT_MAX,
};
use crate::proxy::display_code;

/// The whole call, approvals included.
const CEILING: Duration = Duration::from_secs(3600);
/// Room for the notes at the end of an output.
const NOTES: usize = 512;
/// What is still in the pipe once everything is stopped.
const DRAIN: Duration = Duration::from_secs(1);

/// How scripts run on this machine.
#[derive(Debug, Clone)]
pub struct Scripts {
    pub python: PathBuf,
    /// Variables a script does not get, beside `NEO_*`.
    pub hidden: Vec<String>,
    /// Time outside tool calls, and processor time of each process.
    pub limit: Duration,
}

impl Scripts {
    /// With the `python3` of the `PATH`; `None`: there is none.
    pub fn find(hidden: Vec<String>) -> Option<Scripts> {
        let path = std::env::var_os("PATH")?;
        let python = std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("python3"))
            .find(|p| usable(p))?;
        Some(Scripts {
            python,
            hidden,
            limit: Duration::from_secs(CODE_MAX_TIMEOUT_S),
        })
    }
}

fn usable(python: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runs =
        std::fs::metadata(python).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    runs && !(cfg!(target_os = "macos")
        && python == Path::new("/usr/bin/python3")
        && !apple_tools())
}

/// Without Apple's developer tools, `/usr/bin/python3` only opens a window that offers to install them.
fn apple_tools() -> bool {
    std::process::Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The state kept between the scripts of a session, as long as this process lives.
struct Kept {
    dir: tempfile::TempDir,
    /// Session: the key that seals its state.
    keys: Mutex<std::collections::HashMap<String, (String, PathBuf)>>,
}

impl Kept {
    /// The key and the folder of a session.
    fn of(&self, session: &str) -> Option<(String, PathBuf)> {
        let mut keys = lock(&self.keys);
        if let Some(k) = keys.get(session) {
            return Some(k.clone());
        }
        let dir = self.dir.path().join(keys.len().to_string());
        std::fs::create_dir(&dir).ok()?;
        let made = (random_key()?, dir);
        keys.insert(session.to_owned(), made.clone());
        Some(made)
    }
}

pub(super) struct LocalCode {
    local: Arc<Local>,
    scripts: Scripts,
    kept: Option<Kept>,
    mcp: bool,
}

impl LocalCode {
    /// `state`: keep the variables of a session between its scripts (`tools.code_state`); `mcp`: a script may
    /// call MCP tools (`tools.mcp_code_mode`).
    pub(super) fn new(local: Arc<Local>, scripts: Scripts, state: bool, mcp: bool) -> LocalCode {
        let kept = state
            .then(|| tempfile::Builder::new().prefix("neo-code-").tempdir().ok())
            .flatten();
        LocalCode {
            local,
            scripts,
            kept: kept.map(|dir| Kept {
                dir,
                keys: Mutex::default(),
            }),
            mcp,
        }
    }
}

/// The tool calls of a running script, which stop its clock.
struct Calls<'a> {
    nested: &'a Nested,
    waiting: watch::Sender<usize>,
    family: &'a Family,
}

struct Waiting<'a>(&'a watch::Sender<usize>);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

#[async_trait::async_trait]
impl Relay for Calls<'_> {
    async fn request(&self, tool: &str, args: Value) -> Result<String, String> {
        self.waiting.send_modify(|n| *n += 1);
        let _waiting = Waiting(&self.waiting);
        self.nested.call(tool, args).await
    }

    fn ending(&self) {
        self.family.look();
    }
}

/// Stops the script, and what it started, if its call is dropped.
struct Stop(Arc<Family>);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.stop_now();
    }
}

/// In the child: keeps the descriptor of the channel, and limits the processor time of each process.
fn prepare(command: &mut std::process::Command, channel: i32, seconds: u64) {
    use std::os::unix::process::CommandExt;
    let setup = move || {
        // SAFETY: system calls on a descriptor that is open and on a structure of this frame.
        unsafe {
            if libc::fcntl(channel, libc::F_SETFD, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut now: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_CPU, &mut now) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let limit = libc::rlimit {
                rlim_cur: (seconds as libc::rlim_t).min(now.rlim_cur),
                rlim_max: (seconds as libc::rlim_t + 1).min(now.rlim_max),
            };
            if libc::setrlimit(libc::RLIMIT_CPU, &limit) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    };
    // SAFETY: the closure only makes system calls.
    unsafe { command.pre_exec(setup) };
}

enum End {
    Code(i32),
    Signal(i32),
    TimedOut,
    Cancelled,
}

impl LocalCode {
    /// The output with its notes, whether it was cut, and whether the script succeeded.
    async fn run(
        &self,
        ctx: &ToolCtx,
        nested: &Nested,
        first: Vec<u8>,
        folder: &Path,
    ) -> Result<(String, bool, bool), String> {
        use std::os::fd::{AsRawFd, OwnedFd};
        let broken = |e: std::io::Error| format!("the script could not start: {e}");
        let seconds = self.scripts.limit.as_secs().max(1);
        let (output, theirs) = std::io::pipe().map_err(broken)?;
        let (ours, channel) = std::os::unix::net::UnixStream::pair().map_err(broken)?;
        let mut command = tokio::process::Command::new(&self.scripts.python);
        without_keys(command.as_std_mut(), &self.scripts.hidden);
        command
            .args(["-I", "-u", "-c", BOOTSTRAP])
            .arg(channel.as_raw_fd().to_string())
            .current_dir(folder)
            .stdin(Stdio::null())
            .stdout(theirs.try_clone().map_err(broken)?)
            .stderr(theirs)
            .kill_on_drop(true);
        own_session(command.as_std_mut());
        prepare(command.as_std_mut(), channel.as_raw_fd(), seconds);
        let family = Family::mark(command.as_std_mut());
        let child = command.spawn();
        // The ends of the child: neither the output nor the channel ends while they are open here.
        drop(command);
        drop(channel);
        let mut child = child.map_err(broken)?;
        family.started(child.id());
        let _stop = Stop(family.clone());

        let mut output = tokio::net::unix::pipe::Receiver::from_owned_fd(OwnedFd::from(output))
            .map_err(broken)?;
        ours.set_nonblocking(true).map_err(broken)?;
        let ours = tokio::net::UnixStream::from_std(ours).map_err(broken)?;
        let (from_script, to_script) = ours.into_split();

        let (waiting, watched) = watch::channel(0usize);
        let relay = Calls {
            nested,
            waiting,
            family: &family,
        };
        let count = AtomicUsize::new(0);
        let clock = ComputeClock::new(self.scripts.limit);
        let mut out = Ends::new(CODE_OUTPUT_MAX - NOTES);
        let mut buf = vec![0u8; 16 * 1024];
        let mut open = true;
        let end = {
            let served = bridge(from_script, to_script, first, &relay, &count);
            let limit = clock.run_out(Some(watched));
            let ceiling = tokio::time::sleep(CEILING);
            tokio::pin!(served, limit, ceiling);
            let mut serving = true;
            let mut look = tokio::time::interval(LOOK_EVERY);
            look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = ctx.cancel.cancelled() => break End::Cancelled,
                    () = &mut limit => break End::TimedOut,
                    () = &mut ceiling => break End::TimedOut,
                    _ = look.tick() => family.look(),
                    n = output.read(&mut buf), if open => match n {
                        Ok(0) | Err(_) => open = false,
                        Ok(n) => {
                            out.push(&buf[..n]);
                            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                            let _ = ctx.progress.try_send(text);
                        }
                    },
                    () = &mut served, if serving => serving = false,
                    status = child.wait() => {
                        use std::os::unix::process::ExitStatusExt;
                        let status = status.map_err(|e| e.to_string())?;
                        break match (status.code(), status.signal()) {
                            (Some(c), _) => End::Code(c),
                            (None, Some(libc::SIGXCPU)) => End::TimedOut,
                            (None, s) => End::Signal(s.unwrap_or(0)),
                        };
                    }
                }
            }
        };
        let stopped = family.stop().await;
        let _ = tokio::time::timeout(DRAIN, async {
            while open {
                match output.read(&mut buf).await {
                    Ok(0) | Err(_) => open = false,
                    Ok(n) => out.push(&buf[..n]),
                }
            }
        })
        .await;

        let (mut text, cut) = out.finish();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&match end {
            End::Code(c) => format!("[exit code {c}]"),
            End::Signal(s) => format!("[killed by signal {s}]"),
            End::TimedOut => format!("[killed: time limit of {seconds} s reached]"),
            End::Cancelled => "[killed: the call was cancelled]".to_owned(),
        });
        text.push_str(&format!(
            "\n[tool calls: {}]",
            count.load(Ordering::Relaxed)
        ));
        if !stopped {
            text.push_str(
                "\n[could not stop every process of the script: some may still be running]",
            );
        }
        Ok((text, cut, matches!(end, End::Code(0)) && stopped))
    }
}

#[async_trait::async_trait]
impl Tool for LocalCode {
    fn name(&self) -> &str {
        NAME
    }

    fn schema(&self) -> Value {
        let place = format!(
            "in the project folder, on the person's own machine, as them and without isolation ({} s outside \
             tool calls, output capped at 50 KiB, start and end kept; whatever it started is stopped when it \
             ends).",
            self.scripts.limit.as_secs()
        );
        schema_of(&place, self.kept.is_some(), self.mcp)
    }

    fn prepare_args(&self, _session: &str, mut args: Value) -> Value {
        if let Value::Object(m) = &mut args {
            state_args(m, self.kept.is_some());
        }
        args
    }

    fn max_output_bytes(&self) -> usize {
        CODE_OUTPUT_MAX + MAX_TRANSCRIPT_BYTES
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        let code = code_arg(args).ok()?;
        Some(ApprovalSpec {
            command: display_code(code),
            description: "Run this Python script on your machine, as you, without isolation. The tools it calls \
                          ask one by one; what it does by itself does not ask again"
                .to_owned(),
            pattern_key: NAME.to_owned(),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let code = code_arg(&args)?;
        let nested = Nested::of(&ctx)?;
        let folder = self.local.folder(&ctx.session_id).ok_or(NO_FOLDER)?;
        let kept = match &self.kept {
            Some(k) => Some(
                k.of(&ctx.session_id)
                    .ok_or("cannot keep the state of the scripts of this session")?,
            ),
            None => None,
        };
        let reset = args["reset"].as_bool() == Some(true);
        let mut first = init(code, kept.as_ref().map(|(key, _)| (key.clone(), reset)));
        first["say_end"] = json!(true);
        if let Some((_, dir)) = &kept {
            first["state_dir"] = json!(dir);
        }
        let (text, truncated, ok) = self.run(&ctx, &nested, line_of(&first), &folder).await?;
        let content = text + &nested.footer();
        if ok {
            Ok(ToolOutput { content, truncated })
        } else {
            Err(content)
        }
    }
}
