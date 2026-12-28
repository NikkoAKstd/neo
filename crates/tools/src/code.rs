//! `execute_code`, server side: the tool the model calls to run a Python
//! script in the daemon (`daemon/code.rs`), and the relay of the script's
//! tool calls.
//!
//! One decision point. The script's own card shows the code,
//! exactly and in full (laid out as written, only invisible/control characters escaped, see
//! [`crate::proxy::display_code`]; code
//! longer than [`MAX_DISPLAY_BYTES`] is refused). Every tool call of the
//! script comes back from the daemon as a `callback` and is run here through
//! [`ToolCtx::host`], i.e. by the agent under the policy of a model call: the
//! session's tool set, required arguments, approval (its card's description
//! starts with `via execute_code: `) and its `session`/`always` memory,
//! output cap. A refused or failed call is answered `ok:false` with its text,
//! which the script sees as a `ToolError`; the script goes on.
//!
//! Remembering. The script's card is keyed `execute_code` (the recorded
//! key), which cannot tell one script from another, so it offers only
//! `once`/`deny`: unlike `shell_exec`, whose `session`/`always` cover one
//! exact command, a remembered `execute_code` would let any later code run
//! unseen. A user who wants that anyway lists `execute_code` in
//! `tools.allow.always` (exact key).
//!
//! Visibility. Nested calls are not calls of the model (no `tool.*` events
//! of their own, no history rows): each one is shown as a progress line of
//! the `execute_code` call (name, bounded and escaped arguments, outcome) and
//! listed in a footer of its result, bounded by [`MAX_TRANSCRIPT_BYTES`].
//!
//! Time: the daemon counts CPU time against `timeout_s` (300 s) and pauses
//! its wall clock while a callback waits for us; the client does the same
//! (`ClientCaps::max_call_wall` bounds the whole call). Cancel (turn
//! interrupted): the client drops the callback being served (its card is
//! withdrawn) and tells the daemon, which kills the script.

use std::sync::{Arc, Mutex};

use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use crate::client::{BoxFuture, CallbackAnswer, CallbackReq, ToolClient, ToolError};
use crate::daemon::code::{CODE_MAX_TIMEOUT_S, CODE_OUTPUT_MAX};
use crate::proxy::{display, display_code, MAX_DISPLAY_BYTES};
use crate::wire::Limits;

pub const NAME: &str = "execute_code";
/// Footer listing the nested calls, at most this many bytes.
pub const MAX_TRANSCRIPT_BYTES: usize = 16 * 1024;
/// Arguments (compact JSON) or error text shown per nested call.
const SUMMARY_BYTES: usize = 160;
const PYTHON_UNAVAILABLE: &str = "execute_code is unavailable: the tool daemon has no python3 \
                                  interpreter, so the script was not run";

/// The arguments the daemon receives: the code, the folder, and the server's network policy (never
/// anything else the model wrote).
fn daemon_args(code: &str, cwd: Option<&str>, net: &neo_core::netpolicy::NetSettings) -> Value {
    let mut a = match cwd {
        Some(c) => json!({ "code": code, "cwd": c }),
        None => json!({ "code": code }),
    };
    crate::proxy::net_arg(&mut a, net);
    a
}

#[cfg(test)]
mod net_tests {
    use super::*;
    use neo_core::netpolicy::{NetMode, NetSettings};

    #[test]
    fn the_daemon_gets_the_server_policy_only() {
        let open = daemon_args("print(1)", None, &NetSettings::default());
        assert_eq!(open, json!({"code": "print(1)"}));
        let deny = NetSettings {
            mode: NetMode::Deny,
            allow: vec![],
        };
        let a = daemon_args("x", Some("@p"), &deny);
        assert_eq!(a["net"]["mode"], "deny");
        assert_eq!(a["cwd"], "@p");
        let list = NetSettings {
            mode: NetMode::Allowlist,
            allow: vec!["@pypi".into()],
        };
        assert_eq!(daemon_args("x", None, &list)["net"]["allow"][0], "@pypi");
    }
}

pub struct ExecuteCodeTool {
    client: Arc<ToolClient>,
    roots: Option<Arc<dyn crate::proxy::RootsView>>,
    net: neo_core::netpolicy::NetSettings,
    caps: neo_core::call_limits::CallLimits,
    /// Keep state between calls of a session (`tools.code_state`).
    state: bool,
    /// Code Mode for MCP (`tools.mcp_code_mode`): the script may call MCP tools.
    mcp: bool,
    /// The per-profile, per-project environment of scripts.
    env_scope: Option<Arc<dyn crate::proxy::EnvScope>>,
}

impl ExecuteCodeTool {
    pub fn new(client: Arc<ToolClient>) -> ExecuteCodeTool {
        ExecuteCodeTool {
            client,
            roots: None,
            net: Default::default(),
            caps: Default::default(),
            state: false,
            mcp: false,
            env_scope: None,
        }
    }

    /// With the environments of profiles and projects: scripts run the project's venv.
    pub fn with_env_scope(mut self, scope: Arc<dyn crate::proxy::EnvScope>) -> ExecuteCodeTool {
        self.env_scope = Some(scope);
        self
    }

    /// With state kept between the calls of a session: the variables that can be saved, the
    /// imports, and the functions and classes defined at the top level survive from one call to
    /// the next, and `reset: true` forgets them. A saved snapshot, never a resident process.
    pub fn with_state(mut self, on: bool) -> ExecuteCodeTool {
        self.state = on;
        self
    }

    /// With Code Mode for MCP: the script can call the session's MCP tools with
    /// `neo_tools.mcp_call(name, **args)`; the server still applies its policy to each call.
    pub fn with_mcp_code(mut self, on: bool) -> ExecuteCodeTool {
        self.mcp = on;
        self
    }

    /// With what one script may use (`tools.limits`).
    pub fn with_caps(mut self, caps: neo_core::call_limits::CallLimits) -> ExecuteCodeTool {
        self.caps = caps;
        self
    }

    /// With the network policy of the scripts (`tools.network`): sent with every call; the
    /// daemon takes the stricter of this and its own ceiling.
    pub fn with_net(mut self, net: neo_core::netpolicy::NetSettings) -> ExecuteCodeTool {
        self.net = net;
        self
    }

    /// With the server's view of the host roots: a session whose folder is a root runs its
    /// scripts there.
    pub fn with_roots(mut self, roots: Arc<dyn crate::proxy::RootsView>) -> ExecuteCodeTool {
        self.roots = Some(roots);
        self
    }
}

/// The code to run, checked: a non-blank string short enough to be shown in
/// full on the card.
fn code_arg(args: &Value) -> Result<&str, String> {
    match args.get("code").and_then(Value::as_str) {
        Some(c) if c.trim().is_empty() => {
            Err("invalid arguments: `code` must be a non-empty string".into())
        }
        Some(c) if c.len() > MAX_DISPLAY_BYTES => Err(format!(
            "invalid arguments: `code` is too long ({} bytes, at most {MAX_DISPLAY_BYTES}); \
             write a shorter script",
            c.len()
        )),
        Some(c) => Ok(c),
        None => Err("invalid arguments: `code` must be a non-empty string".into()),
    }
}

/// `s` cut to at most `max` bytes (char boundary), escaped for display,
/// `…` when cut.
fn bounded(s: &str, max: usize) -> String {
    let mut cut = max.min(s.len());
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = display(&s[..cut]);
    if cut < s.len() {
        out.push('…');
    }
    out
}

/// The nested calls of one script, for the result footer.
#[derive(Default)]
struct Transcript {
    lines: String,
    calls: usize,
    omitted: usize,
}

impl Transcript {
    /// Records one call; returns its progress line.
    fn record(&mut self, tool: &str, args: &Value, outcome: &Result<ToolOutput, String>) -> String {
        self.calls += 1;
        let args = serde_json::to_string(args).unwrap_or_default();
        let outcome = match outcome {
            Ok(o) => format!("ok ({} bytes)", o.content.len()),
            Err(e) => format!("error: {}", bounded(e, SUMMARY_BYTES)),
        };
        let line = format!(
            "{} {} → {outcome}",
            bounded(tool, 64),
            bounded(&args, SUMMARY_BYTES)
        );
        if self.lines.len() + line.len() < MAX_TRANSCRIPT_BYTES - 64 {
            self.lines.push_str(&line);
            self.lines.push('\n');
        } else {
            self.omitted += 1;
        }
        format!("[tool call {}] {line}\n", self.calls)
    }

    fn footer(&self) -> String {
        if self.calls == 0 {
            return String::new();
        }
        let mut f = format!(
            "\n[tool calls made by the script: {}]\n{}",
            self.calls, self.lines
        );
        if self.omitted > 0 {
            f.push_str(&format!("… ({} more not listed)\n", self.omitted));
        }
        f.pop();
        f
    }
}

#[async_trait::async_trait]
impl Tool for ExecuteCodeTool {
    fn name(&self) -> &str {
        NAME
    }

    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        // `hroots` and `net` are set in `call` from the session's policy; whatever the model wrote
        // under those names is dropped here already.
        crate::proxy::grants_arg(&mut args, None);
        if let Value::Object(m) = &mut args {
            m.remove("net");
            // Whether state is kept is the server's decision (`tools.code_state`), never the
            // model's: `state` is set here, and `reset` only means something when it is.
            m.remove("state");
            m.remove("envk");
            if self.state {
                m.insert("state".into(), Value::Bool(true));
                if !matches!(m.get("reset"), Some(Value::Bool(_))) {
                    m.remove("reset");
                }
            } else {
                m.remove("reset");
            }
        }
        match self.roots.as_ref().and_then(|r| r.root_cwd(session)) {
            Some(base) => crate::proxy::with_default_cwd(args, &base),
            None => args,
        }
    }

    fn schema(&self) -> Value {
        let mut properties = json!({
            "code": {"type": "string", "description": "The Python script to run."}
        });
        if self.state {
            properties["reset"] = json!({"type": "boolean", "description": "Forget the variables, imports, functions and classes kept from the previous calls of this session, then run."});
        }
        if self.roots.as_ref().is_some_and(|r| r.has_roots()) {
            properties["cwd"] = json!({"type": "string", "description": "Folder to run in: `@name[/subfolder]` of an available host folder (default: the session folder)."});
        }
        let mcp = if self.mcp {
            " Code Mode: it can also call MCP tools with \
                neo_tools.mcp_call(\"mcp__server__tool\", **args) (names and parameters from \
                tool_search); chain several calls, filter their results in code and print only \
                what you need."
        } else {
            ""
        };
        json!({
            "name": NAME,
            "description": format!("Run a Python 3 script in the sandbox of the session workspace (300 s \
                of CPU time, output capped at 50 KiB, start and end kept). \
                The script can call tools with `import neo_tools` (upstream's names and \
                signatures): read_file(path, offset=1, limit=2000), write_file(path, content), \
                patch(path, old_string, new_string, replace_all=False), \
                search_files(pattern, target=\"content\", path=None, file_glob=None, limit=50, \
                context=0), terminal(command, timeout=None, workdir=None), \
                web_search(query, limit=5), web_extract(urls), web_fetch(url), plus json_parse, \
                shell_quote, retry. Each result is text that also reads like upstream's dict \
                (`read_file(p)[\"content\"]`, `terminal(c)[\"exit_code\"]`); a refused or failed \
                call raises neo_tools.ToolError. At most 50 tool calls. Variables, imports and top-level functions and classes are kept from one call to the next when the server allows it (`reset` forgets them; open files, sockets and threads never survive). The \
                script itself and each sensitive tool call it makes require user approval. \
                Print what you need to see.{mcp}"),
            "parameters": {
                "type": "object",
                "properties": properties,
                "required": ["code"],
                "additionalProperties": false
            }
        })
    }

    fn max_output_bytes(&self) -> usize {
        CODE_OUTPUT_MAX + MAX_TRANSCRIPT_BYTES
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // Malformed arguments get no card: `call` refuses them.
        let code = code_arg(args).ok()?;
        crate::proxy::check_cwd(args).ok()?;
        let place = match args.get("cwd").and_then(Value::as_str) {
            Some(c) if !c.trim().is_empty() => format!("the host folder `{}`", display(c)),
            _ => "the sandbox of the session workspace".to_string(),
        };
        Some(ApprovalSpec {
            command: display_code(code),
            description: format!(
                "Run this Python script in {place}; its tool calls are approved one by one"
            ),
            pattern_key: NAME.to_string(),
            allow_session: false,
            allow_permanent: false,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let code = code_arg(&args)?.to_owned();
        crate::proxy::check_cwd(&args)?;
        let cwd = args
            .get("cwd")
            .and_then(Value::as_str)
            .filter(|c| !c.trim().is_empty())
            .map(str::to_owned);
        let host = ctx
            .host
            .clone()
            .ok_or("execute_code cannot be called from a tool")?;
        let transcript = Arc::new(Mutex::new(Transcript::default()));
        let handler = {
            let (session, cancel, progress, transcript) = (
                ctx.session_id.clone(),
                ctx.cancel.clone(),
                ctx.progress.clone(),
                transcript.clone(),
            );
            move |req: CallbackReq| -> BoxFuture<'static, CallbackAnswer> {
                let (host, session, cancel, progress, transcript) = (
                    host.clone(),
                    session.clone(),
                    cancel.clone(),
                    progress.clone(),
                    transcript.clone(),
                );
                Box::pin(async move {
                    let shown = req.args.clone();
                    let r = host
                        .call_nested(&session, &req.tool, req.args, &cancel)
                        .await;
                    let line = transcript
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .record(&req.tool, &shown, &r);
                    let _ = progress.send(line).await;
                    match r {
                        Ok(o) => CallbackAnswer {
                            ok: true,
                            content: o.content,
                        },
                        Err(e) => CallbackAnswer {
                            ok: false,
                            content: e,
                        },
                    }
                })
            }
        };
        // The session's own policy (its profile's, which may be looser than the tool's) replaces the
        // tool's; the daemon still applies its own ceiling to whatever it receives.
        let net = match self.roots.as_ref().and_then(|r| r.net_for(&ctx.session_id)) {
            Some(own) => own,
            None => self.net.clone(),
        };
        let grants = self
            .roots
            .as_ref()
            .and_then(|r| r.grants_for(&ctx.session_id));
        let r = self
            .client
            .exec_with_callbacks(
                &ctx.session_id,
                &ctx.call_id,
                NAME,
                {
                    let mut a = daemon_args(&code, cwd.as_deref(), &net);
                    crate::proxy::caps_arg(&mut a, &self.caps);
                    crate::proxy::grants_arg(&mut a, grants);
                    // The server's decisions (set in `prepare_args`): state kept between calls and
                    // whether to forget it first, and the environment of the profile's project.
                    if args.get("state").and_then(Value::as_bool) == Some(true) {
                        a["state"] = Value::Bool(true);
                        if args.get("reset").and_then(Value::as_bool) == Some(true) {
                            a["reset"] = Value::Bool(true);
                        }
                    }
                    if let Some(scope) = &self.env_scope {
                        if let Some(c) = scope.choice(&ctx.session_id).await {
                            a["envk"] = c.to_value();
                        }
                    }
                    a
                },
                Limits {
                    timeout_s: CODE_MAX_TIMEOUT_S,
                    max_output: CODE_OUTPUT_MAX,
                },
                ctx.progress.clone(),
                &ctx.cancel,
                handler,
            )
            .await;
        let footer = transcript
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .footer();
        match r {
            Ok(out) => Ok(ToolOutput {
                content: out.content + &footer,
                truncated: out.truncated,
            }),
            Err(ToolError::Daemon(code)) if code == "python_unavailable" => {
                Err(PYTHON_UNAVAILABLE.to_string())
            }
            Err(ToolError::Failed(text)) => Err(text + &footer),
            Err(e) => Err(format!("{e}{footer}")),
        }
    }
}
