//! Server-side tools that forward to the daemon: `read_file`, `list_dir`,
//! `search_files`, `write_file`, `patch_file`, `shell_exec`, `web_fetch`.
//!
//! The daemon validates arguments strictly; the schemas here only guide the
//! model. The approval rule lives here (server side, never delegated to the
//! daemon).
//!
//! Approval pattern keys (core remembers decisions by exact match on one key):
//! `shell_exec:<command trimmed of surrounding whitespace>`,
//! `write_file:<normalized path>` and `patch_file:<normalized path>`, where the
//! path is normalized by dropping empty and `.` segments (`./a//b` becomes
//! `a/b`; `..` is kept as written, never resolved). The tool name is part of
//! the key so an approval for one tool never covers another, and a shell
//! approval covers only that exact command. A session approval for a path
//! covers later writes to the same path whatever the content.

use std::sync::Arc;

use neo_core::call_limits::CallLimits;
use neo_core::netpolicy::NetSettings;
use neo_core::profile_policy::RootGrant;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::{json, Value};

use crate::client::ToolClient;
use crate::daemon::compact::recall;
use crate::daemon::edit;
use crate::daemon::files::FilePolicy;
use crate::daemon::process::{ProcPolicy, STDIN_MAX};
use crate::wire::Limits;

/// `read_file` output: a 64 KiB page plus room for the daemon's
/// continuation footer (`daemon/files.rs` keeps 256 bytes of the budget for
/// it), so the footer giving the next offset reaches the model. The core
/// stores this much for `read_file` (see [`Tool::max_output_bytes`]).
pub(crate) const READ_MAX_OUTPUT: usize = 64 * 1024 + 512;
pub(crate) const OTHER_MAX_OUTPUT: usize = neo_core::MAX_TOOL_OUTPUT_BYTES;
const SHELL_DEFAULT_TIMEOUT_S: u64 = 60;
pub(crate) const SHELL_MAX_TIMEOUT_S: u64 = 300;
const FILE_TIMEOUT_S: u64 = 30;
const CODE_INTEL_TIMEOUT_S: u64 = 90;
/// `web_fetch`: time limit and output cap (start and end kept).
pub(crate) const WEB_TIMEOUT_S: u64 = 20;
pub(crate) const WEB_MAX_OUTPUT: usize = 50 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    ReadFile,
    ListDir,
    SearchFiles,
    WriteFile,
    PatchFile,
    ShellExec,
    WebFetch,
    /// Pilote les processus d'arrière-plan. Offert seulement avec `tools.process.enabled`.
    Process,
    /// Liste, compare et restaure les instantanés de fichiers. Offert seulement avec
    /// `tools.checkpoints.enabled`.
    Checkpoint,
    /// Definitions, uses and syntax errors of the code (see `intel`). Offered only with
    /// `tools.code_intel.enabled`.
    CodeIntel,
}

pub(crate) const ALL: [(&str, Kind); 7] = [
    ("read_file", Kind::ReadFile),
    ("list_dir", Kind::ListDir),
    ("search_files", Kind::SearchFiles),
    ("write_file", Kind::WriteFile),
    ("patch_file", Kind::PatchFile),
    ("shell_exec", Kind::ShellExec),
    ("web_fetch", Kind::WebFetch),
];

/// Outils proxy qui ne sont offerts que sur réglage de l'humain (pas dans [`ALL`]).
const EXTRA: [(&str, Kind); 3] = [
    ("process", Kind::Process),
    ("checkpoint", Kind::Checkpoint),
    ("code_intel", Kind::CodeIntel),
];

/// What the server knows of the host roots, seen by the tools: whether any is offered, and
/// the folder (`@name[/rel]`) a session works in when its `cwd` designates one. Implemented by the
/// server; the daemon decides for itself whatever is said here.
pub trait RootsView: Send + Sync {
    /// Some root is offered (declared in `config.yaml` AND served by the daemon).
    fn has_roots(&self) -> bool;
    /// The virtual `cwd` of the session (`@projects/app`), `None` when it designates no root.
    fn root_cwd(&self, session_id: &str) -> Option<String>;
    /// `@name[/rel]` for an ABSOLUTE host path that lies inside a declared root (what upstream's
    /// `workdir` and absolute `path` arguments mean here), `None` for anything else: a path
    /// outside every declared root stays refused, it is never widened.
    fn designate_path(&self, _absolute: &str) -> Option<String> {
        None
    }
    /// `Err` (fixed text) when a call must not be sent: a write to a root that is read-only here.
    /// The daemon enforces `ro` anyway; this is the server saying no before a card is shown.
    fn check_target(&self, _path: &str, _write: bool) -> Result<(), String> {
        Ok(())
    }
    /// The network policy of this session when it has one of its own (its profile's policy
    /// combined with the global one). `None`: the tool's own policy (`tools.network`). The tool
    /// sends the stricter of the two; the daemon again takes the stricter with its ceiling.
    fn net_for(&self, _session_id: &str) -> Option<NetSettings> {
        None
    }
    /// The host roots this session may address when narrower than the daemon's list. `None`:
    /// no restriction from the server (the daemon's list applies); `Some`: sent with
    /// every call as `hroots`, the daemon intersects it with its own list.
    fn grants_for(&self, _session_id: &str) -> Option<Vec<RootGrant>> {
        None
    }
}

/// Sets `hroots` of a daemon call: the grants of the session (the server's decision), removed
/// when there are none. A value of the model is never kept.
pub(crate) fn grants_arg(args: &mut Value, grants: Option<Vec<RootGrant>>) {
    if let Value::Object(m) = args {
        m.remove("hroots");
        if let Some(g) = grants {
            if let Ok(v) = serde_json::to_value(g) {
                m.insert("hroots".to_string(), v);
            }
        }
    }
}

/// Which environment (see `daemon::envs`) a session's commands and scripts use: `home` or
/// `proj-<id>`, from the session's profile and folder. Decided by the server on every call; the
/// model cannot name it.
#[async_trait::async_trait]
pub trait EnvScope: Send + Sync {
    async fn key(&self, session_id: &str) -> Option<String>;

    /// The same, with what a code session's environment adds. The default is the plain key.
    async fn choice(&self, session_id: &str) -> Option<crate::daemon::envs::EnvChoice> {
        let key = self.key(session_id).await?;
        Some(crate::daemon::envs::EnvChoice::key(key))
    }
}

/// The search by meaning in the documents (`semantic` of the server): it has the model and the vectors, the daemon has
/// the text. Never an error: whatever goes wrong, the search by words answers.
#[async_trait::async_trait]
pub trait ByMeaning: Send + Sync {
    /// Completes the arguments of a search in the documents, as they would be sent to the daemon.
    async fn rank(&self, session_id: &str, args: &mut Value) -> Option<String>;
}

/// The server's own arguments of `search_files`: never the model's.
const INDEX_ARGS: [&str; 3] = ["index", "document", "near"];

/// Added to the `shell_exec` description when `cli_run` exists.
const CLI_HINT: &str =
    " This shell holds no credentials (no GH_TOKEN, no SSH key): authenticated git or gh \
     (fetch, pull, push, pull requests) fails here with `could not read Username`. Use the \
     `cli_run` tool for those, never this one.";

const COMPACT_HINT: &str =
    " The output of tests, builds, package managers and git may be shortened to what matters. When \
     it says `rtk recall <id>`, run exactly that (with --full, or --from N --lines N) to read the \
     rest: it needs no approval. Prefix a command with `RTK_DISABLED=1` to get all of its output.";

pub struct ProxyTool {
    client: Arc<ToolClient>,
    name: &'static str,
    kind: Kind,
    /// Timeout of a `shell_exec` call that names none (`tools.shell.timeout_s`).
    shell_default_s: u64,
    roots: Option<Arc<dyn RootsView>>,
    /// `tools.network`: sent with every `shell_exec`, whatever the model wrote.
    net: NetSettings,
    /// `tools.process`: sent with `shell_exec` and `process` calls, whatever the model
    /// wrote. `None` or disabled: background processes are refused (here and in the daemon).
    proc: Option<ProcPolicy>,
    /// `tools.limits`: sent with every `shell_exec`, whatever the model wrote.
    caps: CallLimits,
    /// `tools.files` et `tools.checkpoints`: sent with every file tool call,
    /// whatever the model wrote.
    files: Option<FilePolicy>,
    /// `web.policy`: judged here before the call (no approval card for a blocked
    /// site) and sent to the daemon with every `web_fetch`, which judges every redirect hop again.
    site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
    /// The per-profile, per-project environment of commands (`shell_exec`).
    env_scope: Option<Arc<dyn EnvScope>>,
    /// `cli_run` exists: the `shell_exec` description says where credentialed commands go.
    cli_hint: bool,
    /// `tools.shell.compact_output`: the daemon may shorten the output of the model's commands.
    compact: bool,
    /// `search_files` in the documents also ranks by meaning.
    meaning: Option<Arc<dyn ByMeaning>>,
}

/// `cwd` argument of a command: a string of a reasonable size, when present.
pub(crate) fn check_cwd(args: &Value) -> Result<(), String> {
    match args.get("cwd") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) if s.len() <= 1024 && !s.contains('\0') => Ok(()),
        Some(_) => Err("invalid arguments: `cwd` must be a short string".to_string()),
    }
}

/// `path` made relative to the folder of the session (`base` = `@name[/rel]`): a plain relative
/// path goes under it; an absolute path or one that already names a root or the workspace is left
/// as written (the daemon refuses the first, honours the others).
pub fn rebase(base: &str, path: &str) -> String {
    use neo_core::roots::{split_virtual, Virtual};
    let p = path.trim();
    if p.is_empty() || p == "." {
        return base.to_string();
    }
    match split_virtual(p) {
        Virtual::Plain(rel) if !rel.starts_with('/') => format!("{base}/{rel}"),
        _ => path.to_string(),
    }
}

/// Sets `cwd` on a command when the session has a root folder and the call named none.
pub(crate) fn with_default_cwd(mut args: Value, base: &str) -> Value {
    if let Value::Object(m) = &mut args {
        let named = m
            .get("cwd")
            .is_some_and(|c| c.as_str().is_some_and(|s| !s.trim().is_empty()));
        if !named {
            m.insert("cwd".to_string(), Value::String(base.to_string()));
        }
    }
    args
}

/// Sets `caps` of a daemon call (what one command may use): removed when all is automatic, so that
/// a daemon that does not know it is only asked when someone chose. A value of the model is never
/// kept.
pub fn caps_arg(args: &mut Value, caps: &CallLimits) {
    if let Value::Object(m) = args {
        m.remove("caps");
        if *caps != CallLimits::default() {
            if let Ok(v) = serde_json::to_value(caps) {
                m.insert("caps".to_string(), v);
            }
        }
    }
}

/// Sets `net` of a daemon call to the server's policy: removed when it is the default (`open`, the
/// daemon then applies its own ceiling alone), the policy otherwise. A value of the model is never
/// kept.
pub fn net_arg(args: &mut Value, net: &NetSettings) {
    if let Value::Object(m) = args {
        m.remove("net");
        if *net != NetSettings::default() {
            if let Ok(v) = serde_json::to_value(net) {
                m.insert("net".to_string(), v);
            }
        }
    }
}

/// The seven proxy tools, in the order they are offered to the model.
pub fn proxy_tools(client: Arc<ToolClient>) -> Vec<ProxyTool> {
    proxy_tools_with(client, SHELL_DEFAULT_TIMEOUT_S)
}

/// Like [`proxy_tools`] with the default `shell_exec` timeout (clamped to 1..=300).
pub fn proxy_tools_with(client: Arc<ToolClient>, shell_default_s: u64) -> Vec<ProxyTool> {
    proxy_tools_with_roots(client, shell_default_s, None)
}

/// Like [`proxy_tools_with`], with the server's view of the host roots.
pub fn proxy_tools_with_roots(
    client: Arc<ToolClient>,
    shell_default_s: u64,
    roots: Option<Arc<dyn RootsView>>,
) -> Vec<ProxyTool> {
    ALL.iter()
        .map(|(name, kind)| ProxyTool {
            client: client.clone(),
            name,
            kind: *kind,
            shell_default_s: shell_default_s.clamp(1, SHELL_MAX_TIMEOUT_S),
            roots: roots.clone(),
            net: NetSettings::default(),
            proc: None,
            caps: CallLimits::default(),
            files: None,
            site: None,
            env_scope: None,
            cli_hint: false,
            compact: false,
            meaning: None,
        })
        .collect()
}

impl ProxyTool {
    /// Why the server refuses this call before the daemon sees it: a write to a root that is
    /// read-only here. `None`: nothing to say (the daemon decides the rest).
    fn refused_target(&self, args: &Value) -> Option<String> {
        let roots = self.roots.as_ref()?;
        let write = matches!(self.kind, Kind::WriteFile | Kind::PatchFile);
        if let (Kind::PatchFile, Some(text)) =
            (self.kind, args.get("patch").and_then(Value::as_str))
        {
            return patch_paths(text)
                .ok()?
                .iter()
                .find_map(|p| roots.check_target(p, true).err());
        }
        let path = if write { args.get("path") } else { None };
        path.and_then(Value::as_str)
            .and_then(|p| roots.check_target(p, true).err())
    }

    /// With the network policy of the shell (`tools.network`). The daemon takes the stricter of
    /// this and its own ceiling.
    pub fn with_net(mut self, net: NetSettings) -> ProxyTool {
        self.net = net;
        self
    }

    /// With what one command may use (`tools.limits`).
    pub fn with_caps(mut self, caps: CallLimits) -> ProxyTool {
        self.caps = caps;
        self
    }

    /// With the search by meaning, for `search_files` in the documents.
    pub fn with_meaning(mut self, meaning: Option<Arc<dyn ByMeaning>>) -> ProxyTool {
        self.meaning = meaning;
        self
    }

    /// With the site policy (`web.policy`): `web_fetch` only. An empty policy changes nothing.
    pub fn with_site(
        mut self,
        site: Option<std::sync::Arc<neo_core::site_policy::SitePolicy>>,
    ) -> ProxyTool {
        self.site = site.filter(|p| !p.is_empty());
        self
    }

    /// The site policy of a `web_fetch` call: refuses a blocked site and sets `site_policy` (a
    /// value written by the model is always removed).
    fn site_arg(&self, args: &mut Value, check: bool) -> Result<(), String> {
        if self.kind != Kind::WebFetch {
            return Ok(());
        }
        if let Value::Object(m) = args {
            m.remove("site_policy");
            if let Some(site) = &self.site {
                if let Some(url) = m.get("url").and_then(Value::as_str).filter(|_| check) {
                    site.check_url(url).map_err(|e| e.to_string())?;
                }
                if let Ok(v) = serde_json::to_value(site.as_ref()) {
                    m.insert("site_policy".to_string(), v);
                }
            }
        }
        Ok(())
    }

    /// With the policy of background processes (`tools.process`). Disabled: the `process`
    /// tool is not offered and `shell_exec` has no `background` option.
    /// With the environments of profiles and projects (commands only).
    pub fn with_env_scope(mut self, scope: Arc<dyn EnvScope>) -> ProxyTool {
        self.env_scope = Some(scope);
        self
    }

    /// Tells the model, in the `shell_exec` description, that credentials are not in the shell and
    /// that `cli_run` runs the commands that need them.
    pub fn with_cli_hint(mut self, on: bool) -> ProxyTool {
        self.cli_hint = on;
        self
    }

    /// Lets the daemon shorten the output of the commands of the model (`shell_exec`).
    pub fn with_compact_output(mut self, on: bool) -> ProxyTool {
        self.compact = on;
        self
    }

    /// The daemon is told to shorten the output of this call.
    fn compacts(&self, args: &Value) -> bool {
        self.compact && self.kind == Kind::ShellExec && !wants_background(args)
    }

    pub fn with_proc(mut self, proc: ProcPolicy) -> ProxyTool {
        self.proc = Some(proc).filter(|p| p.enabled);
        self
    }

    /// A multi-file `patch` while `tools.files.multi_patch` is off.
    fn patch_disabled(&self, args: &Value) -> bool {
        self.kind == Kind::PatchFile
            && args.get("patch").is_some()
            && !self.files.as_ref().is_some_and(|f| f.multi_patch)
    }

    /// With the guards of the text file tools (`tools.files`, `tools.checkpoints`): sent to the
    /// daemon with every `read_file`, `write_file`, `patch_file` call.
    pub fn with_files(mut self, files: FilePolicy) -> ProxyTool {
        self.files = Some(files);
        self
    }

    /// The `checkpoint` tool (only when `tools.checkpoints.enabled`).
    pub fn checkpoint_tool(
        client: Arc<ToolClient>,
        files: FilePolicy,
        roots: Option<Arc<dyn RootsView>>,
    ) -> ProxyTool {
        let mut t = ProxyTool::new(client, "checkpoint").expect("checkpoint is a proxy tool");
        t.roots = roots;
        t.with_files(files)
    }

    /// The `code_intel` tool (only when `tools.code_intel.enabled`): it reads, it never asks.
    pub fn code_intel_tool(
        client: Arc<ToolClient>,
        roots: Option<Arc<dyn RootsView>>,
    ) -> ProxyTool {
        let mut t = ProxyTool::new(client, "code_intel").expect("code_intel is a proxy tool");
        t.roots = roots;
        t
    }

    /// The `process` tool (only when `tools.process.enabled`), with the server's view of the
    /// roots (for the session's folder) and the policy.
    pub fn process_tool(
        client: Arc<ToolClient>,
        proc: ProcPolicy,
        roots: Option<Arc<dyn RootsView>>,
    ) -> ProxyTool {
        let mut t = ProxyTool::new(client, "process").expect("process is a proxy tool");
        t.roots = roots;
        t.with_proc(proc)
    }

    /// `None` for a name that is not one of the proxied tools.
    pub fn new(client: Arc<ToolClient>, name: &str) -> Option<ProxyTool> {
        ALL.iter()
            .chain(EXTRA.iter())
            .find(|(n, _)| *n == name)
            .map(|(name, kind)| ProxyTool {
                client,
                name,
                kind: *kind,
                shell_default_s: SHELL_DEFAULT_TIMEOUT_S,
                roots: None,
                net: NetSettings::default(),
                proc: None,
                caps: CallLimits::default(),
                files: None,
                site: None,
                env_scope: None,
                cli_hint: false,
                compact: false,
                meaning: None,
            })
    }

    fn limits(&self, args: &Value) -> Limits {
        match self.kind {
            // A background start returns at once.
            Kind::ShellExec if wants_background(args) => Limits {
                timeout_s: FILE_TIMEOUT_S,
                max_output: OTHER_MAX_OUTPUT,
            },
            Kind::ShellExec => Limits {
                timeout_s: args
                    .get("timeout_s")
                    .and_then(Value::as_u64)
                    .unwrap_or(self.shell_default_s)
                    .clamp(1, SHELL_MAX_TIMEOUT_S),
                max_output: OTHER_MAX_OUTPUT,
            },
            // `wait` may last up to 300 s; the daemon clamps its own wait to this limit.
            Kind::Process => Limits {
                timeout_s: args
                    .get("timeout_s")
                    .and_then(Value::as_u64)
                    .unwrap_or(30)
                    .clamp(1, 300)
                    + 10,
                max_output: OTHER_MAX_OUTPUT,
            },
            Kind::ReadFile => Limits {
                timeout_s: FILE_TIMEOUT_S,
                max_output: READ_MAX_OUTPUT,
            },
            // The first call of a folder reads all of it.
            Kind::CodeIntel => Limits {
                timeout_s: CODE_INTEL_TIMEOUT_S,
                max_output: OTHER_MAX_OUTPUT,
            },
            Kind::Checkpoint => Limits {
                timeout_s: FILE_TIMEOUT_S,
                max_output: OTHER_MAX_OUTPUT,
            },
            Kind::WebFetch => Limits {
                timeout_s: WEB_TIMEOUT_S,
                max_output: WEB_MAX_OUTPUT,
            },
            _ => Limits {
                timeout_s: FILE_TIMEOUT_S,
                max_output: OTHER_MAX_OUTPUT,
            },
        }
    }
}

/// Every path a V4A patch touches (sources and move destinations), in order.
fn patch_paths(text: &str) -> Result<Vec<String>, String> {
    let ops = edit::parse_patch(text)?;
    let mut v: Vec<String> = Vec::new();
    for op in &ops {
        for p in std::iter::once(&op.path).chain(op.new_path.as_ref()) {
            if !v.contains(p) {
                v.push(p.clone());
            }
        }
    }
    Ok(v)
}

/// The call asks for a process that outlives it (`background` or `pty`).
fn wants_background(args: &Value) -> bool {
    ["background", "pty"]
        .iter()
        .any(|k| args.get(*k).and_then(Value::as_bool).unwrap_or(false))
}

pub(crate) fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Longest shell command or write/patch path accepted, in bytes. The approval
/// card shows it in full (never truncated), so longer values are refused.
pub const MAX_DISPLAY_BYTES: usize = 8192;
/// Bytes of text shown as an informational preview on a card.
pub const PREVIEW_BYTES: usize = 512;

/// Bounded, escaped preview of a text (informational only): the first
/// `PREVIEW_BYTES` bytes, then a marker with the number of bytes left out.
pub(crate) fn preview(s: &str) -> String {
    let mut cut = PREVIEW_BYTES.min(s.len());
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = display(&s[..cut]);
    if cut < s.len() {
        out.push_str(&format!("…({} more bytes)", s.len() - cut));
    }
    out
}

/// Text for an approval card: what is shown is exactly what runs, never
/// truncated, and nothing in it can hide or reorder what runs. Escaped:
/// - the backslash itself (`\\`), so the escaping is injective: a real
///   newline shows `\n`, the two characters `\n` show `\\n`;
/// - control characters (Cc: newline, ESC, ...), which could forge extra
///   lines or terminal sequences;
/// - format characters (Cf: bidi embeddings, overrides and isolates,
///   zero-width characters, the BOM, tags, ...) and the line and paragraph
///   separators (Zl, Zp), which could make the visible order or content of
///   the text differ from what `/bin/sh` receives.
///
/// Escapes are `\n`, `\r`, `\t` and `\u{<hex>}`.
pub fn display(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || is_format_or_separator(c) => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

/// Like [`display`] for a multi-line program (the code of `execute_code`): newlines and tabs stay
/// real, so the card shows the script laid out as written, and backslashes are left alone (a
/// Python `"\\n"` stays readable). Everything that could hide or reorder text (other control
/// characters, `\r`, bidi and zero-width characters, line and paragraph separators) is still
/// escaped as `\r` / `\u{<hex>}`.
pub fn display_code(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' | '\t' => out.push(c),
            '\r' => out.push_str("\\r"),
            c if c.is_control() || is_format_or_separator(c) => {
                out.push_str(&format!("\\u{{{:x}}}", c as u32))
            }
            c => out.push(c),
        }
    }
    out
}

/// Unicode general categories Cf (format), Zl (line separator) and Zp
/// (paragraph separator), Unicode 16.0. Written out because the standard
/// library has no category lookup and no dependency is added for it.
fn is_format_or_separator(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x2028..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Checks the arguments the approval rule and the daemon rely on. A failure is
/// a tool error and no card is shown.
pub(crate) fn validate(kind: Kind, args: &Value) -> Result<(), String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let need = |key: &str, non_empty: bool| match text(key) {
        Some(s) if !non_empty || !s.trim().is_empty() => Ok(()),
        _ => Err(format!(
            "invalid arguments: `{key}` must be a {}string",
            if non_empty { "non-empty " } else { "" }
        )),
    };
    let fits = |key: &str| match text(key) {
        Some(s) if s.len() > MAX_DISPLAY_BYTES => Err(format!(
            "invalid arguments: `{key}` is too long ({} bytes, at most {MAX_DISPLAY_BYTES}); \
             put long scripts in a file with write_file and run a short command",
            s.len()
        )),
        _ => Ok(()),
    };
    let path_names_a_file = || {
        if normalize_path(text("path").unwrap_or(""))
            .trim_matches('/')
            .is_empty()
        {
            Err("invalid arguments: `path` must name a file".to_string())
        } else {
            Ok(())
        }
    };
    match kind {
        Kind::ReadFile => need("path", true),
        Kind::ListDir => Ok(()),
        Kind::SearchFiles => need("pattern", true),
        Kind::CodeIntel => crate::intel::Query::of(args).map(|_| ()),
        Kind::WriteFile => need("path", true)
            .and(fits("path"))
            .and(path_names_a_file())
            .and(need("content", false)),
        Kind::PatchFile if args.get("patch").is_some() => {
            if ["path", "old_string", "new_string"]
                .iter()
                .any(|k| args.get(*k).is_some())
            {
                return Err(
                    "invalid arguments: give either `patch`, or `path`, `old_string` and \
                     `new_string`"
                        .to_string(),
                );
            }
            need("patch", true)?;
            patch_paths(text("patch").unwrap_or("")).map(|_| ())
        }
        Kind::PatchFile => need("path", true)
            .and(fits("path"))
            .and(path_names_a_file())
            .and(need("old_string", true))
            .and(need("new_string", false)),
        Kind::Checkpoint => {
            need("action", true)?;
            match text("action").unwrap_or("") {
                "list" => Ok(()),
                "diff" => need("id", true),
                "restore" => need("id", true)
                    .and(need("path", true))
                    .and(fits("path"))
                    .and(path_names_a_file()),
                _ => Err("invalid arguments: `action` is list, diff or restore".to_string()),
            }
        }
        Kind::ShellExec => need("command", true)
            .and(fits("command"))
            .and(check_cwd(args)),
        Kind::WebFetch => need("url", true),
        Kind::Process => {
            need("action", true)?;
            let action = text("action").unwrap_or("");
            if matches!(action, "write" | "submit") {
                need("data", false)?;
                if text("data").is_some_and(|d| d.len() > STDIN_MAX) {
                    return Err(format!(
                        "invalid arguments: `data` is too long (at most {STDIN_MAX} bytes)"
                    ));
                }
            }
            Ok(())
        }
    }
}

/// Drops empty and `.` segments; keeps `..` and a leading `/` as written.
fn normalize_path(p: &str) -> String {
    let abs = p.starts_with('/');
    let joined = p
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/");
    if abs {
        format!("/{joined}")
    } else {
        joined
    }
}

pub(crate) fn schema_of(
    kind: Kind,
    name: &str,
    roots: bool,
    proc: Option<&ProcPolicy>,
    multi_patch: bool,
) -> Value {
    let (description, mut properties, required) = match kind {
        Kind::ReadFile => (
            "Read a text file with line numbers (`LINE|text`) and pagination. Use this instead of \
             cat/head/tail. Returns at most 2000 lines per call (and a bounded size); the result \
             says which `offset` continues. In a code file you do not know, `outline` then `symbol` \
             costs far less than reading it whole. A missing file suggests similar names. PDF, Word (.docx), Excel \
             (.xlsx), PowerPoint (.pptx) and EPUB files are read as their extracted text (layout and \
             images are not shown; scanned PDFs have no text). A directory is listed instead.",
            json!({
                "path": {"type": "string", "description": "File path relative to the workspace, or a directory to list."},
                "offset": {"type": "integer", "description": "Line number to start reading from (1-indexed, default 1); negative reads the last N lines."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 2000, "description": "Maximum number of lines to read (default and maximum 2000)."},
                "outline": {"type": "boolean", "description": "List what a code or Markdown file defines, with line ranges, instead of its text."},
                "symbol": {"type": "string", "description": "Read only this function, type, method (`Type.name`) or Markdown section."}
            }),
            json!(["path"]),
        ),
        Kind::ListDir => (
            "List the files and directories of a workspace directory, up to 500 entries.",
            json!({
                "path": {"type": "string", "description": "Directory relative to the workspace (default: the workspace root)."},
                "depth": {"type": "integer", "minimum": 1, "maximum": 8, "description": "How many levels to descend (default 1)."}
            }),
            json!([]),
        ),
        Kind::SearchFiles => (
            "Search file contents (regular expression, linear-time engine: no look-around or \
             back-references), find files by name (target `files`, glob pattern), or answer a \
             question from documents (target `documents`: PDF, Word, Excel, PowerPoint, EPUB, \
             notes; best passages first, each with its page and a link to cite). Use this \
             instead of grep/rg/find/ls. Matches are grouped by file: \
             its path on one line, then `line: text` for each match and `line- text` for context.",
            json!({
                "pattern": {"type": "string", "description": "Regular expression for content search, or a glob (e.g. `*.py`, `src/**/*.rs`) when target is `files`, or the words to look for, in the language of the documents, when target is `documents`."},
                "target": {"type": "string", "enum": ["content", "files", "documents"], "description": "`content` searches inside text files (default), `files` finds files by name, `documents` finds the passages of PDF, Office files and notes that speak of a subject: use it when the person asks about their documents."},
                "path": {"type": "string", "description": "Directory or file to search in (default: the workspace root)."},
                "file_glob": {"type": "string", "description": "Content and documents: only files whose name matches this glob (e.g. `*.py`)."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 200, "description": "Most results to return (default 50; documents: 8, at most 30)."},
                "offset": {"type": "integer", "minimum": 0, "description": "Skip the first N results (pagination, default 0)."},
                "order": {"type": "string", "enum": ["discovery", "modified"], "description": "target `files`: `modified` lists the newest first."},
                "output_mode": {"type": "string", "enum": ["content", "files_only", "count"], "description": "Content search: matching lines (default), only the file names, or the number of matching lines per file."},
                "context": {"type": "integer", "minimum": 0, "maximum": 10, "description": "Content search: lines of context before and after each match."},
                "literal": {"type": "boolean", "description": "Treat `pattern` as plain text, not a regular expression."},
                "ignore_case": {"type": "boolean", "description": "Case-insensitive match."}
            }),
            json!(["pattern"]),
        ),
        Kind::CodeIntel => (
            "Find where a symbol is defined or used, or where the code does not parse, from an \
             index of the source files (Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, \
             C#, Ruby, PHP). Use it for code names instead of search_files: `definition` gives \
             the signature and place; `references` leaves out comments and strings and says \
             which function each use is in; `callers` gives the calls of a function, `callees` \
             what it calls. It matches names, not types: two things with one name are not told \
             apart. `diagnostics` reports syntax errors; run the compiler or \
             the tests for the rest.",
            json!({
                "action": {"type": "string", "enum": ["definition", "references", "callers", "callees", "diagnostics"]},
                "symbol": {"type": "string", "description": "All but diagnostics: the name alone (`parse_args`, `Config`)."},
                "path": {"type": "string", "description": "Folder or file to look in (default: the workspace root)."}
            }),
            json!(["action"]),
        ),
        Kind::WriteFile => (
            "Create a file in the session workspace, or replace it entirely. Requires user approval.",
            json!({
                "path": {"type": "string", "description": "File path relative to the workspace."},
                "content": {"type": "string", "description": "Full new content of the file."}
            }),
            json!(["path", "content"]),
        ),
        Kind::PatchFile => (
            "Targeted find-and-replace in a workspace file; use this instead of sed/awk. Fails if \
             the text is not found, or is found more than once unless `replace_all` is true. \
             Returns a unified diff. Requires user approval.",
            json!({
                "path": {"type": "string", "description": "File path relative to the workspace."},
                "old_string": {"type": "string", "description": "Exact text to replace; must be unique unless replace_all is true. Include surrounding lines to make it unique."},
                "new_string": {"type": "string", "description": "Replacement text (empty to delete the matched text)."},
                "replace_all": {"type": "boolean", "description": "Replace every occurrence instead of requiring a unique match (default false)."}
            }),
            json!(["path", "old_string", "new_string"]),
        ),
        Kind::Checkpoint => (
            "Snapshots of files taken before write_file and patch_file replaced them. Actions: \
             list; diff (id: the snapshot against the current file); restore (id and the file's \
             path: put the old version back; the current one is snapshotted first, so a restore \
             can be undone; a file that did not exist then is removed). Restoring needs approval \
             like writing the file.",
            json!({
                "action": {"type": "string", "enum": ["list", "diff", "restore"]},
                "id": {"type": "string", "description": "Checkpoint id (from list), for example c3."},
                "path": {"type": "string", "description": "restore: the path of the checkpoint's file, as list shows it."}
            }),
            json!(["action"]),
        ),
        Kind::ShellExec => (
            "Run a shell command (/bin/sh -c) in the session workspace. It already starts there: use \
             relative paths, never `cd` to the workspace or write its full path. Output is capped at \
             64 KiB (start and end are kept). Requires user approval.",
            json!({
                "command": {"type": "string", "description": "The shell command to run."},
                "timeout_s": {"type": "integer", "minimum": 1, "maximum": 300, "description": "Time limit in seconds (default 60)."}
            }),
            json!(["command"]),
        ),
        Kind::Process => (
            "Manage the background processes of this session (started with shell_exec \
             background=true). Actions: list; poll (output since the last poll, bounded); log \
             (recent or offset output, does not advance the cursor); wait (until the process \
             ends or timeout_s); write / submit (send text to its input, submit adds a newline; \
             needs approval like a command); close_stdin (end of input); resize (terminal rows \
             and cols); kill; forget (drop a finished process).",
            json!({
                "action": {"type": "string", "enum": ["list", "poll", "log", "wait", "write", "submit", "close_stdin", "resize", "kill", "forget"]},
                "id": {"type": "string", "description": "Process id (from shell_exec background, or list)."},
                "cursor": {"type": "integer", "minimum": 0, "description": "poll: read from this output offset instead of the last position."},
                "offset": {"type": "integer", "minimum": 0, "description": "log: output offset to start at (default: the last bytes)."},
                "limit": {"type": "integer", "minimum": 1, "maximum": 32768, "description": "poll, log, wait: most bytes of output returned."},
                "acknowledge": {"type": "boolean", "description": "poll: when the process has ended, drop its pending completion notice (this poll reported it)."},
                "data": {"type": "string", "description": "write, submit: text to send (at most 4096 bytes)."},
                "timeout_s": {"type": "integer", "minimum": 1, "maximum": 300, "description": "wait: how long to wait (default 30)."},
                "rows": {"type": "integer", "minimum": 1, "maximum": 500, "description": "resize: terminal rows."},
                "cols": {"type": "integer", "minimum": 1, "maximum": 500, "description": "resize: terminal columns."}
            }),
            json!(["action"]),
        ),
        Kind::WebFetch => (
            "Fetch a web page with an HTTP GET and return it as text (HTML is converted to \
             readable text). Only http and https on the default ports; private and local \
             addresses are refused. Output is capped at 50 KiB (start and end are kept).",
            json!({
                "url": {"type": "string", "description": "The http(s) URL to fetch."}
            }),
            json!(["url"]),
        ),
    };
    // Multi-file patches: only when the human enabled them; the frozen schema of
    // `patch_file` is otherwise unchanged.
    let mut required = required;
    let mut description = description.to_string();
    if kind == Kind::PatchFile && multi_patch {
        if let Value::Object(m) = &mut properties {
            m.insert(
                "patch".into(),
                json!({"type": "string", "description": "A multi-file patch in V4A format, INSTEAD of path, old_string and new_string (at most 256 KiB, 32 operations): `*** Begin Patch`, then `*** Update File: p` with `@@ hint @@` hunks of ` context`, `-old`, `+new` lines; `*** Add File: p` with `+` lines; `*** Delete File: p`; `*** Move File: a -> b`; then `*** End Patch`. Applied entirely or not at all."}),
            );
        }
        required = json!([]);
        description.push_str(" Or apply a multi-file patch with `patch`.");
    }
    // Background mode: only when the human enabled it.
    if let (Kind::ShellExec, Some(p)) = (kind, proc) {
        if let Value::Object(m) = &mut properties {
            m.insert(
                "background".into(),
                json!({"type": "boolean", "description": "Start the command and return its process id at once instead of waiting; manage it with the `process` tool. It dies with the session. Same approval as a foreground command."}),
            );
            m.insert(
                "watch_patterns".into(),
                json!({"type": "array", "items": {"type": "string"}, "maxItems": 8, "description": "With background: output substrings that produce a notification (rare one-shot signals such as `ready`, not for chatty output)."}),
            );
            m.insert(
                "notify_on_complete".into(),
                json!({"type": "boolean", "description": "With background: notify when the process ends."}),
            );
            m.insert(
                "heartbeat_s".into(),
                json!({"type": "integer", "minimum": 60, "maximum": 3600, "description": "With background: also notify every N seconds (60 to 3600) with the output since the last notice; implies notify_on_complete."}),
            );
            if p.pty {
                m.insert(
                    "pty".into(),
                    json!({"type": "boolean", "description": "Run in a pseudo-terminal (interactive programs, REPLs); implies background. Drive it with `process` write/submit/poll/resize."}),
                );
            }
        }
    }
    // Only when a host root is offered: without one, the definitions are what they always were.
    if roots {
        if let Value::Object(m) = &mut properties {
            match kind {
                Kind::ShellExec => {
                    m.insert(
                        "cwd".into(),
                        json!({"type": "string", "description": "Folder to run in: `@name[/subfolder]` of an available host folder (default: the session folder)."}),
                    );
                }
                Kind::Checkpoint => {}
                Kind::ReadFile
                | Kind::ListDir
                | Kind::SearchFiles
                | Kind::CodeIntel
                | Kind::WriteFile
                | Kind::PatchFile => {
                    if let Some(Value::Object(p)) = m.get_mut("path") {
                        p.insert(
                            "description".into(),
                            Value::String(
                                "Path relative to the session folder, or `@name/path` inside an available host folder."
                                    .to_string(),
                            ),
                        );
                    }
                }
                Kind::WebFetch | Kind::Process => {}
            }
        }
    }
    json!({
        "name": name,
        "description": description,
        "parameters": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false
        }
    })
}

/// Foreground ceiling of `shell_exec` (seconds); a longer `timeout` of upstream becomes a tracked
/// background process, like upstream does above its own ceiling.
const SHELL_FOREGROUND_MAX_S: u64 = 300;

impl ProxyTool {
    /// The arguments upstream's tools take, mapped onto this tool's (names and meaning), so that a
    /// skill or a prompt written for hermes-agent works unchanged. Nothing here widens a
    /// permission: an absolute path is accepted only inside a declared root, `timeout` is
    /// clamped, and the approval card shows the mapped call.
    fn upstream_aliases(&self, args: &mut Value) {
        let Value::Object(m) = args else { return };
        let designate = |p: &str| -> Option<String> {
            let p = p.trim();
            if !p.starts_with('/') {
                return None;
            }
            self.roots.as_ref().and_then(|r| r.designate_path(p))
        };
        match self.kind {
            Kind::ShellExec => {
                if let Some(w) = m.remove("workdir") {
                    if !m.contains_key("cwd") {
                        let mapped = w.as_str().and_then(designate);
                        m.insert("cwd".into(), mapped.map_or(w, Value::String));
                    }
                } else if let Some(c) = m.get("cwd").and_then(Value::as_str).and_then(designate) {
                    m.insert("cwd".into(), Value::String(c));
                }
                if let Some(t) = m.remove("timeout") {
                    if !m.contains_key("timeout_s") {
                        if let Some(n) = t.as_u64() {
                            let background_ok = self.proc.as_ref().is_some_and(|p| p.enabled);
                            let already =
                                m.get("background").and_then(Value::as_bool) == Some(true);
                            if n > SHELL_FOREGROUND_MAX_S && background_ok && !already {
                                m.insert("background".into(), Value::Bool(true));
                                m.insert("notify_on_complete".into(), Value::Bool(true));
                            } else {
                                m.insert(
                                    "timeout_s".into(),
                                    Value::from(n.clamp(1, SHELL_FOREGROUND_MAX_S)),
                                );
                            }
                        } else {
                            m.insert("timeout_s".into(), t);
                        }
                    }
                }
                if let Some(n) = m.remove("notify") {
                    match n {
                        Value::Bool(b) => {
                            m.entry("notify_on_complete").or_insert(Value::Bool(b));
                        }
                        Value::Array(a) => {
                            m.entry("watch_patterns").or_insert(Value::Array(a));
                        }
                        other => {
                            m.insert("notify".into(), other); // refused by name below
                        }
                    }
                }
                if let Some(h) = m.remove("heartbeat") {
                    m.entry("heartbeat_s").or_insert(h);
                }
            }
            Kind::Process => {
                if let Some(id) = m.remove("session_id") {
                    m.entry("id").or_insert(id);
                }
                if let Some(t) = m.remove("timeout") {
                    m.entry("timeout_s").or_insert(t);
                }
                if m.get("action").and_then(Value::as_str) == Some("close") {
                    m.insert("action".into(), Value::String("close_stdin".into()));
                }
            }
            Kind::ReadFile
            | Kind::WriteFile
            | Kind::PatchFile
            | Kind::ListDir
            | Kind::SearchFiles
            | Kind::CodeIntel => {
                if let Some(p) = m.get("path").and_then(Value::as_str).and_then(designate) {
                    m.insert("path".into(), Value::String(p));
                }
            }
            Kind::WebFetch | Kind::Checkpoint => {}
        }
    }
}

/// Set by the server on a call whose path was shortened: the workspace key it was shortened for.
const OWN_FOLDER: &str = "own_folder";

impl ProxyTool {
    /// The full path of the session's own folder is taken off the call (see [`crate::own_folder`]): before the
    /// card, the rules and the floor, so that they judge what runs.
    fn own_folder(&self, session: &str, args: &mut Value) {
        let Value::Object(m) = args else { return };
        m.remove(OWN_FOLDER); // the server's, never the model's
        let Some(key) = self.client.last_key(session) else {
            return;
        };
        // Relative paths of such a session start in a host folder.
        let in_root = self
            .roots
            .as_ref()
            .is_some_and(|r| r.root_cwd(session).is_some());
        let shorter = match self.kind {
            Kind::ShellExec => {
                let elsewhere = m
                    .get("cwd")
                    .is_some_and(|c| !c.is_null() && c.as_str() != Some(""));
                if in_root || elsewhere {
                    return;
                }
                let command = m.get("command").and_then(Value::as_str);
                command
                    .and_then(|c| crate::own_folder::without_cd(c, &key))
                    .map(|c| ("command", c))
            }
            Kind::ReadFile
            | Kind::WriteFile
            | Kind::PatchFile
            | Kind::ListDir
            | Kind::SearchFiles
            | Kind::CodeIntel => {
                let path = m.get("path").and_then(Value::as_str).map(str::trim);
                path.and_then(|p| crate::own_folder::relative(p, &key))
                    .map(|rel| match rel {
                        "" if in_root => "@workspace".to_owned(),
                        "" => ".".to_owned(),
                        rel if in_root || rel.starts_with('@') => format!("@workspace/{rel}"),
                        rel => rel.to_owned(),
                    })
                    .map(|p| ("path", p))
            }
            Kind::Checkpoint | Kind::Process | Kind::WebFetch => None,
        };
        if let Some((name, value)) = shorter {
            m.insert(name.into(), Value::String(value));
            m.insert(OWN_FOLDER.into(), Value::String(key));
        }
    }

    /// A shortened call only runs in the folder it was shortened for: the session may have moved meanwhile.
    async fn same_folder(&self, session: &str, args: &mut Value) -> Result<(), String> {
        let Some(key) = args.as_object_mut().and_then(|m| m.remove(OWN_FOLDER)) else {
            return Ok(());
        };
        let now = self
            .client
            .route_of(session)
            .await
            .map_err(|e| e.to_string())?;
        if key.as_str() == Some(now.key.as_str()) {
            return Ok(());
        }
        Err(
            "not run: the session has moved to another workspace. Use paths relative to it."
                .to_string(),
        )
    }
}

#[async_trait::async_trait]
impl Tool for ProxyTool {
    fn name(&self) -> &str {
        self.name
    }

    fn schema(&self) -> Value {
        let roots = self.roots.as_ref().is_some_and(|r| r.has_roots());
        let mut schema = schema_of(
            self.kind,
            self.name,
            roots,
            self.proc.as_ref(),
            self.files.as_ref().is_some_and(|f| f.multi_patch),
        );
        if self.cli_hint && self.kind == Kind::ShellExec {
            if let Some(Value::String(d)) = schema.get_mut("description") {
                d.push_str(CLI_HINT);
            }
        }
        if self.compact && self.kind == Kind::ShellExec {
            if let Some(Value::String(d)) = schema.get_mut("description") {
                d.push_str(COMPACT_HINT);
            }
        }
        schema
    }

    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        self.upstream_aliases(&mut args);
        self.own_folder(session, &mut args);
        // The network policy is the server's, never the model's: whatever `net` the model wrote
        // is replaced (open: removed, which is what the daemon then reads as "no request"). The
        // session's own policy (its profile's, which may be looser than the tool's) replaces the
        // tool's; the daemon still applies its own ceiling to whatever it receives.
        if let Value::Object(m) = &mut args {
            // The environment is the server's choice (see `call`), never the model's.
            m.remove("envk");
            if self.kind == Kind::SearchFiles {
                INDEX_ARGS.iter().for_each(|a| drop(m.remove(*a)));
            }
        }
        if self.kind == Kind::ShellExec {
            let net = match self.roots.as_ref().and_then(|r| r.net_for(session)) {
                Some(own) => own,
                None => self.net.clone(),
            };
            net_arg(&mut args, &net);
            caps_arg(&mut args, &self.caps);
        }
        // Likewise `hroots`: what the model wrote is dropped, the server's grants are set.
        // `proc` is the server's too: the model's value is dropped, the policy is set.
        if matches!(self.kind, Kind::ShellExec | Kind::Process) {
            if let Value::Object(m) = &mut args {
                m.remove("proc");
                if let Some(p) = &self.proc {
                    if let Ok(v) = serde_json::to_value(p) {
                        m.insert("proc".to_string(), v);
                    }
                }
            }
        }
        // `fp`: the file guards are the server's, never the model's.
        if matches!(
            self.kind,
            Kind::ReadFile | Kind::WriteFile | Kind::PatchFile | Kind::Checkpoint
        ) {
            if let Value::Object(m) = &mut args {
                m.remove("fp");
                // Inert policy (every guard off): nothing is sent, the call is what it always was.
                if let Some(f) = self.files.as_ref().filter(|f| !f.is_inert()) {
                    if let Ok(v) = serde_json::to_value(f) {
                        m.insert("fp".to_string(), v);
                    }
                }
            }
        }
        // `site_policy` is the server's: the model's value is dropped, the policy is set.
        let _ = self.site_arg(&mut args, false);
        if !matches!(self.kind, Kind::WebFetch | Kind::Process) {
            grants_arg(
                &mut args,
                self.roots.as_ref().and_then(|r| r.grants_for(session)),
            );
        }
        let Some(base) = self.roots.as_ref().and_then(|r| r.root_cwd(session)) else {
            return args;
        };
        match self.kind {
            Kind::ShellExec => with_default_cwd(args, &base),
            Kind::ReadFile
            | Kind::WriteFile
            | Kind::PatchFile
            | Kind::ListDir
            | Kind::SearchFiles
            | Kind::CodeIntel => {
                if let Value::Object(m) = &mut args {
                    // A multi-file patch carries its own paths (see `call`).
                    if m.contains_key("patch") {
                        return args;
                    }
                    let current = m.get("path").and_then(Value::as_str).map(str::to_owned);
                    match current {
                        Some(p) => {
                            m.insert("path".into(), Value::String(rebase(&base, &p)));
                        }
                        // `list_dir` and `search_files` default to the workspace root: here, to
                        // the folder of the session.
                        None if matches!(
                            self.kind,
                            Kind::ListDir | Kind::SearchFiles | Kind::CodeIntel
                        ) =>
                        {
                            m.insert("path".into(), Value::String(base));
                        }
                        None => {}
                    }
                }
                args
            }
            Kind::WebFetch | Kind::Process | Kind::Checkpoint => args,
        }
    }

    fn max_output_bytes(&self) -> usize {
        match self.kind {
            Kind::ReadFile => READ_MAX_OUTPUT,
            Kind::WebFetch => WEB_MAX_OUTPUT,
            _ => OTHER_MAX_OUTPUT,
        }
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        // A call with malformed arguments never gets a card: `call` refuses it
        // as a tool error, so nothing runs without a meaningful approval.
        if validate(self.kind, args).is_err()
            || self.refused_target(args).is_some()
            || self.patch_disabled(args)
        {
            return None;
        }
        match self.kind {
            // `web_fetch` needs no approval: the daemon runs it GET-only behind the
            // SSRF filter, with no secret in its reach.
            Kind::ReadFile
            | Kind::ListDir
            | Kind::SearchFiles
            | Kind::CodeIntel
            | Kind::WebFetch => None,
            // `process` pilots processes started under a card; only what a process READS needs
            // one: text sent to its input is judged like a command (a shell reads it).
            Kind::Process => {
                let action = str_arg(args, "action");
                if !matches!(action, "write" | "submit") {
                    return None;
                }
                let data = str_arg(args, "data");
                Some(ApprovalSpec {
                    command: display(data),
                    description: format!(
                        "Send this text to the input of background process `{}` (a program that \
                         reads commands from it, such as a shell, will run it)",
                        display(str_arg(args, "id"))
                    ),
                    pattern_key: format!("shell_exec:{}", data.trim()),
                    allow_session: true,
                    allow_permanent: true,
                    tainted_by: Vec::new(),
                })
            }
            // It only shows again what this workspace already saw (the daemon runs its own rtk).
            Kind::ShellExec
                if self.compacts(args) && recall(str_arg(args, "command")).is_some() =>
            {
                None
            }
            Kind::ShellExec => {
                let command = str_arg(args, "command");
                // An installation of packages is asked every time: no "session"/"always".
                let install = {
                    use neo_core::approval::{floor, packages, shell};
                    let clean = floor::clean_text(command);
                    matches!(
                        packages::classify(&shell::parse(&clean), command),
                        Some(packages::Install::Workspace(_))
                    )
                };
                Some(ApprovalSpec {
                    command: display(command),
                    description: {
                        let kind = if wants_background(args) {
                            "Start this shell command in the BACKGROUND (it keeps running after \
                             this call, until the session ends)"
                        } else {
                            "Run this shell command"
                        };
                        match args.get("cwd").and_then(Value::as_str) {
                            Some(cwd) if !cwd.trim().is_empty() => {
                                format!("{kind} in the host folder `{}`", display(cwd))
                            }
                            _ => format!("{kind} in the session workspace"),
                        }
                    },
                    pattern_key: format!("shell_exec:{}", command.trim()),
                    allow_session: !install,
                    allow_permanent: !install,
                    tainted_by: Vec::new(),
                })
            }
            Kind::WriteFile => {
                let path = normalize_path(str_arg(args, "path"));
                let bytes = str_arg(args, "content").len();
                Some(ApprovalSpec {
                    command: format!(
                        "write_file {} (create or replace, {bytes} bytes)",
                        display(&path)
                    ),
                    description: format!(
                        "Create or replace a file in the session workspace. Content starts with: {}",
                        preview(str_arg(args, "content"))
                    ),
                    pattern_key: format!("write_file:{path}"),
                    allow_session: true,
                    allow_permanent: true,
                    tainted_by: Vec::new(),
                })
            }
            Kind::Checkpoint => {
                if str_arg(args, "action") != "restore" {
                    return None;
                }
                let path = normalize_path(str_arg(args, "path"));
                Some(ApprovalSpec {
                    command: format!(
                        "checkpoint restore {} -> {} (replaces the file with the saved version)",
                        display(str_arg(args, "id")),
                        display(&path)
                    ),
                    description: "Put an older version of a file back; the current version is \
                                  snapshotted first"
                        .to_string(),
                    pattern_key: format!("write_file:{path}"),
                    allow_session: true,
                    allow_permanent: true,
                    tainted_by: Vec::new(),
                })
            }
            Kind::PatchFile if args.get("patch").is_some() => {
                let text = str_arg(args, "patch");
                let paths = patch_paths(text).ok()?;
                let shown: Vec<String> =
                    paths.iter().map(|p| display(&normalize_path(p))).collect();
                Some(ApprovalSpec {
                    command: format!(
                        "patch_file multi-file patch on {} file(s): {}",
                        paths.len(),
                        shown.join(", ")
                    ),
                    description: format!(
                        "Apply a patch to several files in one go (all or none). It starts with: {}",
                        preview(text)
                    ),
                    // Own key: never covered by, and never covering, a single-file approval; no
                    // permanent approval, one card per patch (or per session for this exact list).
                    pattern_key: format!(
                        "patch_files:{}",
                        paths
                            .iter()
                            .map(|p| normalize_path(p))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                    allow_session: true,
                    allow_permanent: false,
                    tainted_by: Vec::new(),
                })
            }
            Kind::PatchFile => {
                let path = normalize_path(str_arg(args, "path"));
                Some(ApprovalSpec {
                    command: format!("patch_file {} (replace one exact match)", display(&path)),
                    description: format!(
                        "Edit a file in the session workspace. Replace: {} With: {}",
                        preview(str_arg(args, "old_string")),
                        preview(str_arg(args, "new_string"))
                    ),
                    pattern_key: format!("patch_file:{path}"),
                    allow_session: true,
                    allow_permanent: true,
                    tainted_by: Vec::new(),
                })
            }
        }
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        validate(self.kind, &args)?;
        let mut args = args;
        self.same_folder(&ctx.session_id, &mut args).await?;
        self.site_arg(&mut args, true)?;
        if let Some(why) = self.refused_target(&args) {
            return Err(why);
        }
        // A multi-file patch: the protected-path floor applies to EVERY path, whatever the card or
        // the allowlist says; with a host folder as the session folder, paths must be explicit.
        if self.patch_disabled(&args) {
            return Err("multi-file patches are disabled (tools.files.multi_patch)".to_string());
        }
        if self.kind == Kind::PatchFile {
            if let Some(text) = args.get("patch").and_then(Value::as_str) {
                let paths = patch_paths(text)?;
                for p in &paths {
                    if neo_core::approval::floor::write_path_floor(p).is_some() {
                        return Err(format!(
                            "BLOCKED: the patch writes to a protected path (system location or \
                             credential file): {}. Nothing was modified.",
                            display(p)
                        ));
                    }
                }
                let has_folder = self
                    .roots
                    .as_ref()
                    .is_some_and(|r| r.root_cwd(&ctx.session_id).is_some());
                if has_folder && paths.iter().any(|p| !p.trim_start().starts_with('@')) {
                    return Err(
                        "this session works in a host folder: give every patch path as \
                         `@name/path` (relative paths of a multi-file patch are not rebased)"
                            .to_string(),
                    );
                }
            }
        }
        if self.kind == Kind::Checkpoint
            && self.files.as_ref().is_none_or(|f| f.checkpoints.is_none())
        {
            return Err("checkpoints are disabled (tools.checkpoints.enabled)".to_string());
        }
        if (self.kind == Kind::Process || (self.kind == Kind::ShellExec && wants_background(&args)))
            && self.proc.is_none()
        {
            return Err("background processes are disabled (tools.process.enabled)".to_string());
        }
        if self.kind == Kind::ShellExec {
            if let (Some(scope), Value::Object(m)) = (&self.env_scope, &mut args) {
                if let Some(c) = scope.choice(&ctx.session_id).await {
                    m.insert("envk".into(), c.to_value());
                }
            }
        }
        if self.kind == Kind::ShellExec {
            // The server's choice, never the model's. A call made by a script has no id of its own:
            // the script reads that output, it gets all of it. `rtk recall` had no card: the daemon
            // must be the one that recognises it, whoever calls.
            let compact = self.compacts(&args)
                && (!ctx.call_id.is_empty() || recall(str_arg(&args, "command")).is_some());
            if let Value::Object(m) = &mut args {
                m.remove("compact");
                if compact {
                    m.insert("compact".into(), Value::Bool(true));
                }
            }
        }
        let mut said = None;
        if let (Kind::SearchFiles, "documents", Some(by)) =
            (self.kind, str_arg(&args, "target"), &self.meaning)
        {
            tokio::select! {
                s = by.rank(&ctx.session_id, &mut args) => said = s,
                () = ctx.cancel.cancelled() => {}
            }
        }
        let limits = self.limits(&args);
        // The client gives every call a unique wire id, and handles `ctx.cancel`:
        // it tells the daemon, then waits (bounded) for the final result, which
        // carries the interrupted output; a call cancelled while still queued
        // for a slot is never sent.
        self.client
            .exec_with_cancel(
                &ctx.session_id,
                &ctx.call_id,
                self.name,
                args,
                limits,
                ctx.progress.clone(),
                &ctx.cancel,
            )
            .await
            .map(|mut o| {
                if let Some(s) = said {
                    o.content.push_str(&format!("\n[{s}]"));
                }
                o
            })
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod caps_tests {
    use super::*;

    #[test]
    fn the_daemon_gets_the_limits_of_the_server_only() {
        let mut a = json!({"command": "ls", "caps": {"memory_mb": 99_999}});
        caps_arg(&mut a, &CallLimits::default());
        assert_eq!(a, json!({"command": "ls"}));
        let caps = CallLimits {
            memory_mb: 4096,
            ..CallLimits::default()
        };
        a["caps"] = json!("anything");
        caps_arg(&mut a, &caps);
        assert_eq!(a["caps"]["memory_mb"], 4096);
        // What the daemon reads back is what was sent.
        let read: CallLimits = serde_json::from_value(a["caps"].clone()).unwrap();
        assert_eq!(read, caps);
    }
}
