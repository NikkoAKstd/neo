//! `cli_run`: the model runs a declared command (`gh`, …) that needs credentials.
//!
//! The model never sees the credentials and never writes a shell line: it names a configured
//! command and gives an array of arguments, which must start with an allowed prefix. The server
//! reads the secrets ([`CliSecrets`]) at each call and sends them to the daemon, which runs the
//! program alone, without a shell, with them in its environment only (`daemon::cli`). The output
//! is scrubbed of the secret values here as well as in the daemon.
//!
//! Approval pattern key: `cli_run:<command>:<arguments joined by U+001F>`, so an approval covers
//! that exact call and nothing else.

use std::collections::BTreeMap;
use std::sync::Arc;

use neo_core::cli::{args_allowed, args_denied_for, check_args, redact};
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use crate::client::ToolClient;
use crate::proxy::display;
use crate::wire::Limits;

pub const TOOL_NAME: &str = "cli_run";
const OUTPUT_MAX: usize = neo_core::MAX_TOOL_OUTPUT_BYTES;

/// One command the model may run with credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSpec {
    /// The name the model uses (`github`).
    pub name: String,
    /// The program in the daemon's `PATH` (`gh`).
    pub program: String,
    /// Allowed argument prefixes, word by word.
    pub allow: Vec<Vec<String>>,
    /// Words refused anywhere in the arguments (`neo_core::cli::args_denied`).
    pub deny: Vec<String>,
    /// Read-only prefixes: not subject to `deny_write`.
    pub read: Vec<Vec<String>>,
    /// Words refused anywhere in the arguments of a call that is not a `read` one.
    pub deny_write: Vec<String>,
    pub timeout_s: u64,
}

/// What happened to a `cli_run` call, for the audit log. Carries the command's configured name and
/// the matched `allow` prefix only: never an argument, a secret or any output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliEvent {
    /// Refused by the policy before any card or run. `reason`: `"not_allowed"`, `"denied"`,
    /// `"invalid"` or `"unknown_command"`.
    Refused {
        command: String,
        reason: &'static str,
    },
    /// The call ran (approved) and ended: `ok` is the program's success.
    Done {
        command: String,
        prefix: String,
        ok: bool,
    },
    /// The call could not run (secrets missing, daemon unreachable, cancelled…).
    Failed { command: String, prefix: String },
}

pub type CliAudit = Arc<dyn Fn(&CliEvent) + Send + Sync>;

/// Where the secrets come from. Read at each call, never kept; an `Err` names the missing
/// variable, never a value.
#[async_trait::async_trait]
pub trait CliSecrets: Send + Sync {
    /// The forges whose sign-in of the person `command` runs with, for the approval card to say so.
    fn personal(&self, _session: &str, _command: &str) -> Vec<&'static str> {
        Vec::new()
    }

    fn env(&self, command: &str) -> Result<BTreeMap<String, String>, String>;

    /// Like [`CliSecrets::env`] for a command of the profile of `session` (its own declaration).
    /// The default is the global one.
    async fn env_for(
        &self,
        _session: &str,
        command: &str,
    ) -> Result<BTreeMap<String, String>, String> {
        self.env(command)
    }
}

/// The commands of a session's profile (`tools.credentials` of its own `config.yaml`). `None`: the
/// session has no declaration of its own, the global commands apply (an absent section inherits).
/// `Some(list)` REPLACES the global list (an empty list: no command).
pub trait CliProfiles: Send + Sync {
    fn commands(&self, session: &str) -> Option<Vec<CliSpec>>;
}

/// The argument the server sets with the session id before the approval and the call; whatever the
/// model wrote under this name is dropped (see `Tool::prepare_args`).
const SESSION_ARG: &str = "_session";

pub struct CliTool {
    client: Arc<ToolClient>,
    specs: Vec<CliSpec>,
    secrets: Arc<dyn CliSecrets>,
    audit: Option<CliAudit>,
    profiles: Option<Arc<dyn CliProfiles>>,
    caps: neo_core::call_limits::CallLimits,
}

impl CliTool {
    /// `None` without any command: the tool then does not exist at all.
    pub fn new(
        client: Arc<ToolClient>,
        specs: Vec<CliSpec>,
        secrets: Arc<dyn CliSecrets>,
    ) -> Option<CliTool> {
        (!specs.is_empty()).then_some(CliTool {
            client,
            specs,
            secrets,
            audit: None,
            profiles: None,
            caps: Default::default(),
        })
    }

    /// Like [`CliTool::new`] but the tool exists even without a global command: some profile
    /// declares its own (`profiles` gives them, per session).
    pub fn new_with_profiles(
        client: Arc<ToolClient>,
        specs: Vec<CliSpec>,
        secrets: Arc<dyn CliSecrets>,
        profiles: Arc<dyn CliProfiles>,
    ) -> CliTool {
        CliTool {
            client,
            specs,
            secrets,
            audit: None,
            profiles: Some(profiles),
            caps: Default::default(),
        }
    }

    /// With what one command may use (`tools.limits`).
    pub fn with_caps(mut self, caps: neo_core::call_limits::CallLimits) -> CliTool {
        self.caps = caps;
        self
    }

    /// Receives an event for every call that is refused, run or failed.
    pub fn with_audit(mut self, audit: CliAudit) -> CliTool {
        self.audit = Some(audit);
        self
    }

    fn note(&self, event: CliEvent) {
        if let Some(a) = &self.audit {
            a(&event);
        }
    }

    /// The allowed prefix `words` starts with, as one string (`issue list`).
    fn matched_prefix(spec: &CliSpec, words: &[String]) -> String {
        spec.allow
            .iter()
            .filter(|p| !p.is_empty() && words.len() >= p.len() && words[..p.len()] == p[..])
            .max_by_key(|p| p.len())
            .map(|p| p.join(" "))
            .unwrap_or_default()
    }

    /// The session the server stamped on the arguments (`prepare_args`), if any.
    fn session_of(args: &Value) -> Option<&str> {
        args.get(SESSION_ARG).and_then(Value::as_str)
    }

    /// The commands this call may name: those of the session's profile when it declares its own,
    /// otherwise the global ones.
    fn specs_for(&self, args: &Value) -> Vec<CliSpec> {
        let own =
            Self::session_of(args).and_then(|s| self.profiles.as_ref().and_then(|p| p.commands(s)));
        own.unwrap_or_else(|| self.specs.clone())
    }

    /// The command and the arguments of a call, checked against the policy. The error is what the
    /// model sees: it lists what is allowed, never anything secret.
    fn parse(&self, args: &Value) -> Result<(CliSpec, Vec<String>), String> {
        self.check(args).map_err(|(reason, command, message)| {
            self.note(CliEvent::Refused { command, reason });
            message
        })
    }

    /// `parse` without the audit: `approval` also checks the policy, and must not count a call twice.
    fn check(
        &self,
        args: &Value,
    ) -> Result<(CliSpec, Vec<String>), (&'static str, String, String)> {
        let invalid = |m: &str| ("invalid", String::new(), m.to_string());
        let name = args
            .get("cli")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("invalid arguments: `cli` must be a string"))?;
        let specs = self.specs_for(args);
        let Some(spec) = specs.iter().find(|s| s.name == name) else {
            let available = specs
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            // The name the model typed is not recorded: only that the call named an unknown command.
            return Err((
                "unknown_command",
                String::new(),
                format!("unknown command {name:?}; available: {available}"),
            ));
        };
        let in_spec = |reason: &'static str, m: String| (reason, spec.name.clone(), m);
        let words = match args.get("args") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| {
                    in_spec(
                        "invalid",
                        "invalid arguments: `args` must be an array of strings".into(),
                    )
                })?,
            Some(_) => {
                return Err(in_spec(
                    "invalid",
                    "invalid arguments: `args` must be an array of strings".into(),
                ))
            }
        };
        check_args(&words).map_err(|e| in_spec("invalid", format!("invalid arguments: {e}")))?;
        if !args_allowed(&spec.allow, &words) {
            // The other commands of this session, by name only: a refused `gh repo clone` points to
            // the `git` command (which may clone) instead of leaving the model to improvise.
            let others = specs
                .iter()
                .filter(|s| s.name != spec.name)
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let hint = if others.is_empty() {
                String::new()
            } else {
                format!(". Other commands available: {others}; the operation you want may be allowed there")
            };
            return Err(in_spec(
                "not_allowed",
                format!(
                    "not allowed: `{}` calls must start with one of: {}{hint}",
                    spec.name,
                    spec.allow
                        .iter()
                        .map(|p| p.join(" "))
                        .collect::<Vec<_>>()
                        .join(" | ")
                ),
            ));
        }
        if let Some(word) = args_denied_for(&spec.deny, &spec.deny_write, &spec.read, &words) {
            return Err(in_spec(
                "denied",
                format!(
                    "refused: `{word}` is not permitted in `{}` calls",
                    spec.name
                ),
            ));
        }
        Ok((spec.clone(), words))
    }
}

#[async_trait::async_trait]
impl Tool for CliTool {
    fn name(&self) -> &str {
        TOOL_NAME
    }

    fn schema(&self) -> Value {
        let names: Vec<&str> = self.specs.iter().map(|s| s.name.as_str()).collect();
        // With per-profile commands the list depends on the session: no fixed enumeration (an
        // unknown name is answered with the list of that session).
        let cli_prop = if self.profiles.is_some() {
            json!({"type": "string", "description": "Which configured command to run (an unknown name is answered with the list available to you)."})
        } else {
            json!({"type": "string", "enum": names, "description": "Which configured command to run."})
        };
        let allowed = self
            .specs
            .iter()
            .map(|s| {
                format!(
                    "{} ({}): {}",
                    s.name,
                    s.program,
                    s.allow
                        .iter()
                        .map(|p| p.join(" "))
                        .collect::<Vec<_>>()
                        .join(" | ")
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        // `deny_write` words (`main`) are refused except in the read-only calls: say so, or the
        // model avoids `fetch origin main` for fear of the refusal.
        let reads: String = self
            .specs
            .iter()
            .filter(|s| !s.read.is_empty() && !s.deny_write.is_empty())
            .map(|s| {
                format!(
                    " Read-only calls of {} ({}) may name {}; any other call may not.",
                    s.name,
                    s.read
                        .iter()
                        .map(|p| p.join(" "))
                        .collect::<Vec<_>>()
                        .join(" | "),
                    s.deny_write.join(", ")
                )
            })
            .collect();
        json!({
            "name": TOOL_NAME,
            "description": format!(
                "Run a command that needs credentials (already configured: you never see them). \
                 Give the command name and its arguments as an array; no shell is involved. \
                 Allowed: {allowed}.{reads} Requires user approval."
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "cli": cli_prop,
                    "args": {"type": "array", "items": {"type": "string"}, "description": "Arguments, one string per word."},
                    "timeout_s": {"type": "integer", "description": "Time limit in seconds (the command's own limit at most)."}
                },
                "required": ["cli"],
                "additionalProperties": false
            }
        })
    }

    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        // The session is the server's, never the model's: what the model wrote is replaced.
        if let Value::Object(m) = &mut args {
            m.insert(SESSION_ARG.to_string(), Value::String(session.to_string()));
        }
        args
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // A call outside the policy never gets a card: `call` refuses it.
        let (spec, words) = self.check(args).ok()?;
        let shown = std::iter::once(spec.program.as_str())
            .chain(words.iter().map(String::as_str))
            .map(display)
            .collect::<Vec<_>>()
            .join(" ");
        let own = Self::session_of(args)
            .map(|s| self.secrets.personal(s, &spec.name))
            .unwrap_or_default();
        let as_whom = match own.is_empty() {
            true => String::new(),
            false => format!(", under your own {} sign-in", own.join(" and ")),
        };
        Some(ApprovalSpec {
            command: shown,
            description: format!(
                "Run `{}` with the credentials of `{}` (the model does not see them){as_whom}",
                spec.program, spec.name
            ),
            pattern_key: format!("{TOOL_NAME}:{}:{}", spec.name, words.join("\u{1f}")),
            allow_session: true,
            allow_permanent: true,
            tainted_by: Vec::new(),
        })
    }

    fn max_output_bytes(&self) -> usize {
        OUTPUT_MAX
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        let (spec, words) = self.parse(&args)?;
        let prefix = Self::matched_prefix(&spec, &words);
        let found = match Self::session_of(&args) {
            Some(s) => self.secrets.env_for(s, &spec.name).await,
            None => self.secrets.env(&spec.name),
        };
        let env = match found {
            Ok(env) => env,
            Err(e) => {
                self.note(CliEvent::Failed {
                    command: spec.name.clone(),
                    prefix,
                });
                return Err(format!(
                    "credentials of `{}` are not available: {e}",
                    spec.name
                ));
            }
        };
        let secrets: Vec<String> = env.values().cloned().collect();
        let timeout_s = args
            .get("timeout_s")
            .and_then(Value::as_u64)
            .map_or(spec.timeout_s, |t| t.clamp(1, spec.timeout_s));
        let mut payload = json!({
            "program": spec.program,
            "args": words,
            "env": env,
            "timeout_s": timeout_s,
        });
        crate::proxy::caps_arg(&mut payload, &self.caps);
        let limits = Limits {
            timeout_s,
            max_output: OUTPUT_MAX,
        };
        // Progress is not forwarded: see `daemon::cli` (a secret split across two chunks would
        // escape the scrub). The final output is scrubbed whole.
        let (quiet, mut sink) = tokio::sync::mpsc::channel::<String>(8);
        let drain = tokio::spawn(async move { while sink.recv().await.is_some() {} });
        let result = self
            .client
            .exec_with_cancel(
                &ctx.session_id,
                &ctx.call_id,
                TOOL_NAME,
                payload,
                limits,
                quiet,
                &ctx.cancel,
            )
            .await;
        drain.abort();
        match result {
            Ok(out) => {
                self.note(CliEvent::Done {
                    command: spec.name.clone(),
                    prefix,
                    ok: true,
                });
                Ok(ToolOutput {
                    content: redact(&out.content, &secrets),
                    truncated: out.truncated,
                })
            }
            // Scrubbed too: an error text could quote what the program printed.
            Err(e) => {
                // A program that ran and failed (non-zero exit) comes back as an error too.
                self.note(CliEvent::Done {
                    command: spec.name.clone(),
                    prefix,
                    ok: false,
                });
                Err(redact(&e.to_string(), &secrets))
            }
        }
    }
}
