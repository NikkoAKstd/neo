//! `cli_run`: one declared program (`gh`, …) run WITHOUT a shell, with the secrets the server
//! sends in its environment and nowhere else.
//!
//! Why this is not `shell_exec` with extra variables: the model reads everything a shell prints,
//! so a token in the shell's environment is a token the model can read (`env`, `echo`). Here the
//! program is fixed by the server's policy, its arguments are an array (nothing is interpreted),
//! and the output is scrubbed of the secret values before it leaves the daemon.
//!
//! Same-uid processes could read `/proc/<pid>/environ` of the running program, so a `cli_run`
//! call runs ALONE: it waits (bounded) for every other call to finish and holds every new one
//! back until it ends. No process outlives its call (cgroup kill), so nothing else of this uid
//! is alive while the secret is in a process environment.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use neo_core::cli::{
    check_args, check_env_name, check_program, redact, MAX_ENV_VALUE_BYTES, MAX_ENV_VARS,
};
use serde::Deserialize;
use tokio::sync::{mpsc, Notify};

use super::server::{CallCtx, ExecCall};
use super::shell::{ShellExit, ShellRunner, Spawn, SHELL_PATH};
use super::Output;

/// Longest a `cli_run` call waits for the other calls to finish before it is refused.
pub const GATE_WAIT: Duration = Duration::from_secs(30);

/// The exclusivity of `cli_run`. Ordinary calls enter SHARED and are held back only while a
/// `cli_run` is actually running; a `cli_run` waits until no ordinary call is in flight.
///
/// Not a `RwLock`: `execute_code` calls tools back through the server, so a call can need a
/// second shared entry while it holds the first. A writer-preferring lock would stall that
/// nested entry behind a waiting `cli_run` (which waits for the first to end). Here a waiting
/// `cli_run` blocks nobody; an active one has no other call alive, so nothing can be nested.
#[derive(Default)]
pub struct Gate {
    state: Mutex<GateState>,
    changed: Notify,
}

#[derive(Default)]
struct GateState {
    shared: usize,
    exclusive: bool,
}

/// Released on drop.
pub struct GateGuard {
    gate: Arc<Gate>,
    exclusive: bool,
}

impl Drop for GateGuard {
    fn drop(&mut self) {
        let mut st = self
            .gate
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.exclusive {
            st.exclusive = false;
        } else {
            st.shared -= 1;
        }
        drop(st);
        self.gate.changed.notify_waiters();
    }
}

impl Gate {
    pub fn new() -> Arc<Gate> {
        Arc::new(Gate::default())
    }

    /// Waits while a `cli_run` runs.
    pub async fn shared(self: &Arc<Self>) -> GateGuard {
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            // Registered before the state is read: no wakeup is lost between the two.
            notified.as_mut().enable();
            {
                let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if !st.exclusive {
                    st.shared += 1;
                    return GateGuard {
                        gate: self.clone(),
                        exclusive: false,
                    };
                }
            }
            notified.await;
        }
    }

    /// Waits until nothing else runs; `None` after `wait`.
    pub async fn exclusive(self: &Arc<Self>, wait: Duration) -> Option<GateGuard> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if !st.exclusive && st.shared == 0 {
                    st.exclusive = true;
                    return Some(GateGuard {
                        gate: self.clone(),
                        exclusive: true,
                    });
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliArgs {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Variables of the program, secrets included. Never logged.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    pub timeout_s: Option<u64>,
    /// What the server allows (`tools.limits`); absent: the daemon's own choice.
    pub caps: Option<neo_core::call_limits::CallLimits>,
}

/// The checks the daemon repeats whatever the server did (the server is trusted, a bug is not).
pub fn validate(a: &CliArgs) -> Result<(), String> {
    check_program(&a.program)?;
    check_args(&a.args)?;
    if a.env.len() > MAX_ENV_VARS {
        return Err(format!("at most {MAX_ENV_VARS} environment variables"));
    }
    for (k, v) in &a.env {
        check_env_name(k)?;
        if v.len() > MAX_ENV_VALUE_BYTES || v.contains('\0') {
            return Err(format!(
                "environment variable {k}: value too long or invalid"
            ));
        }
    }
    Ok(())
}

/// The program as installed for the daemon: the first executable regular file named `program`
/// in the daemon's fixed `PATH`. Never a path given by the caller.
pub fn find_program(program: &str) -> Option<PathBuf> {
    SHELL_PATH
        .split(':')
        .map(|dir| PathBuf::from(dir).join(program))
        .find(|p| {
            std::fs::metadata(p).is_ok_and(|m| {
                use std::os::unix::fs::PermissionsExt;
                m.is_file() && m.permissions().mode() & 0o111 != 0
            })
        })
}

/// The values to scrub from the output.
pub fn secrets_of(a: &CliArgs) -> Vec<String> {
    a.env.values().cloned().collect()
}

fn refused(content: impl Into<String>) -> Output {
    Output {
        ok: false,
        content: content.into(),
        truncated: false,
    }
}

/// The `cli_run` tool. `Err` only for a call that cannot run at all.
pub async fn exec(shell: &ShellRunner, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
    let args: CliArgs = match serde_json::from_value(call.args) {
        Ok(a) => a,
        // Not `{e}`: serde errors may quote the offending value.
        Err(_) => return Ok(refused("invalid arguments for cli_run")),
    };
    if let Err(e) = validate(&args) {
        return Ok(refused(format!("invalid arguments: {e}")));
    }
    let Some(path) = find_program(&args.program) else {
        return Ok(refused(format!(
            "`{}` is not installed for the tool daemon",
            args.program
        )));
    };
    let Some(path_str) = path.to_str() else {
        return Ok(refused("invalid program path"));
    };
    let secrets = secrets_of(&args);
    let env: Vec<(String, String)> = args.env.clone().into_iter().collect();
    let mut limits = call.limits;
    if let Some(t) = args.timeout_s {
        limits.timeout_s = limits.timeout_s.min(t.max(1));
    }
    // Progress would stream raw output (a secret split across two chunks escapes the scrub):
    // nothing is streamed, the final output is scrubbed whole.
    let (quiet, mut drain) = mpsc::channel::<String>(8);
    let sink = tokio::spawn(async move { while drain.recv().await.is_some() {} });
    let result = shell
        .run_program(
            &call.session_id,
            Spawn::Program {
                program: path_str,
                args: &args.args,
                env: &env,
            },
            args.caps.as_ref(),
            limits,
            ctx.cancel,
            quiet,
        )
        .await;
    sink.abort();
    Ok(match result {
        Ok(r) => Output {
            ok: r.exit == ShellExit::Code(0) && r.contained,
            content: redact(&r.content, &secrets),
            truncated: r.truncated,
        },
        // Refusals are fixed texts of the runner; scrubbed anyway.
        Err(m) => refused(redact(&m, &secrets)),
    })
}
