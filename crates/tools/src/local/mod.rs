//! File and command tools on a folder of THIS machine, under the account that runs the process: what an
//! editor (`neo acp`) or a terminal (`neo --tools local`) offers the agent, with no tool daemon. Same names, arguments and outputs as the
//! daemon's tools (`read_file`, `list_dir`, `search_files`, `write_file`, `patch_file`, `shell_exec`), so
//! prompts, skills, plan mode and the approval policy see no difference.
//!
//! Sub-agents work in the same folder, side by side: what each one has read, and the writes it asks for, are
//! its own ([`as_sub_agent`]), so one is told when another changed the file it is about to write.
//!
//! What differs from the daemon, and must be said to the person:
//! - **no isolation**: an approved command runs as the person, with their files and their network. Only the
//!   card (and the floor of the policy) stands between the model and the machine;
//! - the file tools stay in the folder: a path that leaves it, links followed, is refused before a card is
//!   shown, and so are the files that hold credentials (`neo_core::sensitive`), as in a host root.
//!
//! Where a file is read or a command runs is the [`Host`]'s business: the disk ([`disk::Disk`]), or an
//! editor that knows the unsaved text of its buffers and shows the command in its own terminal.

mod code;
pub mod disk;
mod find;
pub mod proc;

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use neo_core::approval::floor;
use neo_core::sensitive;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::daemon::edit;
use crate::daemon::files::{self, FilePolicy};
use crate::intel::{self, lsp::Lsp};
use crate::proxy::{self, Kind};

pub use code::Scripts;

/// Output of a command kept for the model (start and end), as in the daemon.
const SHELL_MAX_OUTPUT: usize = neo_core::MAX_TOOL_OUTPUT_BYTES;
/// Passages of documents in one answer.
const DOCUMENTS_MAX_OUTPUT: usize = 48 * 1024;
/// Files remembered as read, per session.
const SEEN_MAX: usize = 1000;
/// Sessions with a folder; the process of an editor opens far fewer.
const FOLDERS_MAX: usize = 1000;
/// Writes asked for and not made yet, remembered per session to show their diff.
const ASKED_MAX: usize = 64;
/// Sub-agents of a session whose reads are remembered.
const READERS_MAX: usize = 200;

tokio::task_local! {
    static SUB_AGENT: String;
}

/// Runs `work` as the sub-agent `id`: it shares the folder of its session, but what it has read, and the
/// writes it asks for, are its own.
pub async fn as_sub_agent<F: std::future::Future>(id: String, work: F) -> F::Output {
    SUB_AGENT.scope(id, work).await
}

/// The sub-agent running on this task; `None`: the agent of the conversation.
pub fn sub_agent() -> Option<String> {
    SUB_AGENT.try_with(Clone::clone).ok()
}

/// Why a file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    NotFound,
    Other(String),
}

/// A command to run, already approved.
pub struct Run<'a> {
    pub session: &'a str,
    pub call_id: &'a str,
    pub command: &'a str,
    pub cwd: &'a Path,
    pub timeout: Duration,
    /// Bytes of output kept.
    pub max_output: usize,
    pub cancel: &'a CancellationToken,
    pub progress: &'a mpsc::Sender<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Exit {
    Code(i32),
    Signal(String),
    TimedOut,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    pub output: String,
    pub truncated: bool,
    pub exit: Exit,
}

/// A change of one file: where, what it held (`None`: it did not exist), what it will hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    pub old: Option<String>,
    pub new: String,
}

/// Reads, writes and runs for the tools. Paths are absolute and already checked.
#[async_trait::async_trait]
pub trait Host: Send + Sync {
    async fn read_text(&self, session: &str, path: &Path) -> Result<String, ReadError>;
    async fn write_text(&self, session: &str, path: &Path, text: &str) -> Result<(), String>;
    async fn run(&self, run: Run<'_>) -> Result<Ran, String>;
    /// A file was changed by the call `call_id`: a chance to show it.
    fn changed(&self, _session: &str, _call_id: &str, _change: &Change) {}
}

/// Path in the folder: hash of the text last seen.
type Seen = HashMap<String, u64>;

/// What the tools of a process share: where each session works, and what it has read there.
pub struct Local {
    host: Arc<dyn Host>,
    shell_default_s: u64,
    policy: FilePolicy,
    folders: Mutex<HashMap<String, PathBuf>>,
    /// Session, then who reads ([`sub_agent`]): what each has read.
    seen: Mutex<HashMap<String, HashMap<Option<String>, Seen>>>,
    /// Session: its writes asked for and not made yet, oldest first.
    asked: Mutex<HashMap<String, VecDeque<Asked>>>,
    /// Held from the check of a file to its write: two agents never write over each other unseen.
    writing: tokio::sync::Mutex<()>,
    /// Sub-agents are offered on this folder too (see [`Local::allow_delegation`]).
    delegation: std::sync::atomic::AtomicBool,
    /// `code_intel`, when offered (see [`Local::allow_code_intel`]).
    code: std::sync::OnceLock<Code>,
    /// `execute_code`, when offered (see [`Local::allow_scripts`]).
    scripts: std::sync::OnceLock<Scripts>,
}

/// A write asked for: who asks, what its card says, its arguments.
struct Asked {
    by: Option<String>,
    spec: ApprovalSpec,
    args: Value,
}

impl Asked {
    /// The card is about this write. Words may have been put before the description on the way.
    fn is(&self, by: &Option<String>, card: &ApprovalSpec) -> bool {
        self.by == *by
            && self.spec.pattern_key == card.pattern_key
            && self.spec.command == card.command
            && card.description.ends_with(&self.spec.description)
    }
}

/// What `code_intel` keeps between calls on the folders of a person's machine.
struct Code {
    language_server: bool,
    /// The language server runs as the person, not confined.
    unsandboxed: bool,
    indexes: intel::Cache,
    /// One server per folder, started by its first query.
    servers: Mutex<HashMap<PathBuf, Arc<Lsp>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// How long a language server is waited for before the index answers.
const LANGUAGE_SERVER_PATIENCE: Duration = Duration::from_secs(60);

const NO_FOLDER: &str = "no folder is open: this session has no file or command tools here";

impl Local {
    /// `policy`: the guards of `tools.files` (the snapshots of `tools.checkpoints` belong to the daemon and
    /// are ignored: the editor has its own undo and history).
    pub fn new(host: Arc<dyn Host>, shell_default_s: u64, policy: FilePolicy) -> Arc<Local> {
        Arc::new(Local {
            host,
            shell_default_s,
            policy,
            folders: Mutex::default(),
            seen: Mutex::default(),
            asked: Mutex::default(),
            writing: Default::default(),
            delegation: Default::default(),
            code: Default::default(),
            scripts: Default::default(),
        })
    }

    /// Also offer `code_intel`, with a language server (rust-analyzer) if `language_server`: it may run code
    /// of the folder, so only when the person asked for it. It is confined unless `unsandboxed`. Call it
    /// before the engine is built.
    pub fn allow_code_intel(&self, language_server: bool, unsandboxed: bool) {
        let _ = self.code.set(Code {
            language_server,
            unsandboxed,
            indexes: Default::default(),
            servers: Default::default(),
        });
    }

    /// Also offer `execute_code`, run on this machine without isolation. Call it before the engine is built.
    pub fn allow_scripts(&self, scripts: Scripts) {
        let _ = self.scripts.set(scripts);
    }

    /// `execute_code`, when [`Local::allow_scripts`] was called. `state`, `mcp`: the settings
    /// `tools.code_state` and `tools.mcp_code_mode`.
    pub fn script_tool(self: &Arc<Local>, state: bool, mcp: bool) -> Option<Box<dyn Tool>> {
        let scripts = self.scripts.get()?.clone();
        Some(Box::new(code::LocalCode::new(
            self.clone(),
            scripts,
            state,
            mcp,
        )))
    }

    /// Also offer sub-agents (`delegate_task`, `explore`, `fan_out`, `workflow`) on this folder: they run
    /// under their parent's session, so in the same folder. Call it before the engine is built.
    pub fn allow_delegation(&self) {
        self.delegation
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn delegates(&self) -> bool {
        self.delegation.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The tools, to register in the agent.
    pub fn tools(self: &Arc<Local>) -> Vec<Box<dyn Tool>> {
        proxy::ALL
            .iter()
            // `web_fetch` needs no folder: the server offers its own (`crate::web_fetch`).
            .filter(|(_, k)| *k != Kind::WebFetch)
            .chain(self.code.get().map(|_| &("code_intel", Kind::CodeIntel)))
            .map(|(name, kind)| {
                Box::new(LocalTool {
                    local: self.clone(),
                    name,
                    kind: *kind,
                }) as Box<dyn Tool>
            })
            .collect()
    }

    /// The folder a session works in. An error when it is not a folder.
    pub fn open(&self, session: &str, folder: &Path) -> Result<(), String> {
        let real = folder
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| format!("{} is not a folder", folder.display()))?;
        let mut g = lock(&self.folders);
        if g.len() >= FOLDERS_MAX && !g.contains_key(session) {
            return Err("too many open sessions".into());
        }
        g.insert(session.to_owned(), real);
        Ok(())
    }

    pub fn close(&self, session: &str) {
        lock(&self.folders).remove(session);
        lock(&self.seen).remove(session);
        lock(&self.asked).remove(session);
    }

    pub fn folder(&self, session: &str) -> Option<PathBuf> {
        lock(&self.folders).get(session).cloned()
    }

    /// What the write behind `card` would change, to show it before it is approved. To call from where the
    /// card is asked. `None`: not a write of this session, one that would fail anyway, or a card that fits two
    /// different writes (a wrong diff is worse than none).
    pub async fn preview(&self, session: &str, card: &ApprovalSpec) -> Option<Change> {
        let by = sub_agent();
        let args = {
            let g = lock(&self.asked);
            let mut of_card = g.get(session)?.iter().filter(|a| a.is(&by, card));
            let first = &of_card.next()?.args;
            of_card.all(|a| a.args == *first).then(|| first.clone())?
        };
        let kind = if card.pattern_key.starts_with("write_file:") {
            Kind::WriteFile
        } else {
            Kind::PatchFile
        };
        self.plan(session, kind, &args).await.ok().map(|p| p.change)
    }

    /// The write behind `card` was refused: it is no longer one of those a later card may be about.
    pub fn refused(&self, session: &str, card: &ApprovalSpec) {
        let by = sub_agent();
        if let Some(asked) = lock(&self.asked).get_mut(session) {
            let mut of_card = asked.iter().enumerate().filter(|(_, a)| a.is(&by, card));
            // Two that look alike: which one was refused is not known, both stay.
            if let (Some((i, _)), None) = (of_card.next(), of_card.next()) {
                asked.remove(i);
            }
        }
    }

    fn note_seen(&self, session: &str, rel: &str, text: &str) {
        let by = sub_agent();
        let mut g = lock(&self.seen);
        let readers = g.entry(session.to_owned()).or_default();
        if readers.len() > READERS_MAX && !readers.contains_key(&by) {
            readers.retain(|who, _| who.is_none());
        }
        let files = readers.entry(by).or_default();
        if files.len() >= SEEN_MAX && !files.contains_key(rel) {
            files.clear();
        }
        files.insert(rel.to_owned(), hash(text));
    }

    fn check_seen(&self, session: &str, rel: &str, now: &str) -> Result<(), String> {
        if !self.policy.read_before_write {
            return Ok(());
        }
        let shown = files::escape_pub(rel);
        let seen = lock(&self.seen);
        let files = seen.get(session).and_then(|r| r.get(&sub_agent()));
        match files.and_then(|f| f.get(rel)) {
            None => Err(format!(
                "refused: {shown} exists and was not read in this session before being modified; read it \
                 with read_file first (tools.files.read_before_write)"
            )),
            Some(h) if *h != hash(now) => Err(format!(
                "refused: {shown} changed since you read it (another command, tool or person modified it); \
                 read it again with read_file, then redo your change"
            )),
            Some(_) => Ok(()),
        }
    }

    /// Where `path` leads in the folder of the session.
    fn target(&self, session: &str, path: &str) -> Result<Target, String> {
        let root = self.folder(session).ok_or(NO_FOLDER)?;
        let rel = inside(&root, path)?;
        if let Some(why) = sensitive::reason_of_path(&rel) {
            return Err(format!("refused: this is a {}", why.as_str()));
        }
        Ok(Target {
            path: if rel.is_empty() {
                root
            } else {
                root.join(&rel)
            },
            rel,
        })
    }

    /// The bytes of a file of the folder, at most `max` (images).
    pub async fn read_bytes(&self, session: &str, path: &str, max: u64) -> Result<Vec<u8>, String> {
        let t = self.target(session, path)?;
        let size = tokio::fs::metadata(&t.path).await;
        if size.is_ok_and(|m| m.len() > max) {
            return Err(format!("the image is larger than {max} bytes"));
        }
        tokio::fs::read(&t.path)
            .await
            .map_err(|e| format!("the file could not be read: {e}"))
    }

    /// Reads what a write needs and works out its result; nothing is written.
    async fn plan(&self, session: &str, kind: Kind, args: &Value) -> Result<Planned, String> {
        let path = proxy::str_arg(args, "path");
        let t = self.target(session, path)?;
        if t.path.is_dir() {
            return Err("this is a directory, not a file".into());
        }
        if self.policy.refuse_binary && is_binary(&t.path) {
            return Err("refused: this is a binary file; the file tools edit text".into());
        }
        let old = match self.host.read_text(session, &t.path).await {
            Ok(text) => Some(text),
            Err(ReadError::NotFound) => None,
            Err(ReadError::Other(e)) => return Err(e),
        };
        if let Some(old) = &old {
            self.check_seen(session, &t.rel, old)?;
        }
        let shown = files::escape_pub(&t.rel);
        let (new, done) = if kind == Kind::WriteFile {
            let new = proxy::str_arg(args, "content").to_owned();
            if self.policy.refuse_binary && new.as_bytes().contains(&0) {
                return Err(
                    "refused: the content has NUL bytes (binary data); write_file writes text"
                        .into(),
                );
            }
            let done = format!("wrote {} bytes to {shown}", new.len());
            (new, done)
        } else {
            let old = old.as_deref().ok_or("no such file")?;
            let e = edit::replace(
                old,
                proxy::str_arg(args, "old_string"),
                proxy::str_arg(args, "new_string"),
                args["replace_all"].as_bool().unwrap_or(false),
                &self.policy,
            )?;
            let plural = if e.count == 1 { "" } else { "s" };
            let done = format!(
                "patched {shown}: {} replacement{plural}{}",
                e.count,
                e.how()
            );
            (e.text, done)
        };
        Ok(Planned {
            rel: t.rel,
            done,
            change: Change {
                path: t.path,
                old,
                new,
            },
        })
    }

    async fn write(&self, ctx: &ToolCtx, kind: Kind, args: &Value) -> Result<String, String> {
        let _turn = self.writing.lock().await;
        let p = self.plan(&ctx.session_id, kind, args).await?;
        if let Some(dir) = p.change.path.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|e| format!("the folder could not be made: {e}"))?;
        }
        self.host
            .write_text(&ctx.session_id, &p.change.path, &p.change.new)
            .await?;
        self.note_seen(&ctx.session_id, &p.rel, &p.change.new);
        self.host.changed(&ctx.session_id, &ctx.call_id, &p.change);
        let mut out = p.done;
        if self.policy.syntax_check {
            if let Some(n) = edit::json_note(&p.rel, p.change.new.as_bytes()) {
                out.push_str(&format!("\n{n}"));
            }
        }
        if let (Kind::PatchFile, Some(old)) = (kind, &p.change.old) {
            if let Ok(d) = edit::unified_diff(&p.rel, old, &p.change.new) {
                out.push_str(&format!("\n{d}"));
            }
        }
        Ok(out)
    }

    async fn read(&self, session: &str, args: &Value) -> Result<(String, bool), String> {
        let t = self.target(session, proxy::str_arg(args, "path"))?;
        let asked = files::ReadArgs::of(args.clone())?;
        if t.path.is_dir() {
            return self.list(session, args).await;
        }
        let max = LocalTool::output_of(Kind::ReadFile);
        let size = std::fs::metadata(&t.path).map_or(0, |m| m.len());
        if size > files::READ_FILE_MAX {
            return Err("the file is too large to read".into());
        }
        if is_binary(&t.path) {
            // A document read as its text, or refused.
            let path = t.path.clone();
            return tokio::task::spawn_blocking(move || {
                let data = std::fs::read(path).map_err(|e| e.to_string())?;
                asked.show(data, max)
            })
            .await
            .map_err(|e| e.to_string())?;
        }
        match self.host.read_text(session, &t.path).await {
            Ok(text) => {
                if asked.shows_text() {
                    self.note_seen(session, &t.rel, &text);
                }
                asked.show(text.into_bytes(), max)
            }
            Err(ReadError::NotFound) => {
                let near = find::similar(&t.path);
                let mut m = "no such file".to_owned();
                if !near.is_empty() {
                    m.push_str(&format!(
                        "; similar names in that folder: {}",
                        near.join(", ")
                    ));
                }
                Err(m)
            }
            Err(ReadError::Other(e)) => Err(e),
        }
    }

    async fn list(&self, session: &str, args: &Value) -> Result<(String, bool), String> {
        let t = self.target(session, args["path"].as_str().unwrap_or("."))?;
        let depth = args["depth"].as_u64().unwrap_or(1).clamp(1, 8) as usize;
        tokio::task::spawn_blocking(move || find::list(&t.path, &t.rel, depth))
            .await
            .map_err(|e| e.to_string())?
    }

    async fn search(&self, ctx: &ToolCtx, args: &Value) -> Result<(String, bool), String> {
        let t = self.target(&ctx.session_id, args["path"].as_str().unwrap_or("."))?;
        let root = self.folder(&ctx.session_id).ok_or(NO_FOLDER)?;
        let cancel = ctx.cancel.clone();
        if args["target"].as_str() == Some("documents") {
            let args = args.clone();
            return tokio::task::spawn_blocking(move || {
                find::documents(&root, &t.path, &args, DOCUMENTS_MAX_OUTPUT, &cancel)
            })
            .await
            .map_err(|e| e.to_string())?;
        }
        let q = find::Query::read(args)?;
        tokio::task::spawn_blocking(move || {
            find::search(&root, &t.path, &q, neo_core::MAX_TOOL_OUTPUT_BYTES, &cancel)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    async fn code_intel(&self, ctx: &ToolCtx, args: &Value) -> Result<(String, bool), String> {
        let code = self.code.get().ok_or("not available here")?;
        let (query, symbol) = intel::Query::of(args)?;
        let t = self.target(&ctx.session_id, args["path"].as_str().unwrap_or("."))?;
        let root = self.folder(&ctx.session_id).ok_or(NO_FOLDER)?;
        let index = intel::Syntax {
            index: code.indexes.of(&t.path.to_string_lossy()),
            sources: Arc::new(find::Sources {
                root: root.clone(),
                under: t.path.clone(),
            }),
        };
        let server = code.language_server.then(|| {
            let mut servers = lock(&code.servers);
            if let Some(s) = servers.get(&root) {
                return Ok(s.clone());
            }
            let server = Lsp::rust_analyzer(&root)?;
            let s = Arc::new(if code.unsandboxed {
                server
            } else {
                server.confined()
            });
            servers.insert(root.clone(), s.clone());
            Ok::<_, String>(s)
        });
        // The index is already limited to `path`; the server wants the file for its diagnostics.
        let name = match query {
            intel::Query::Diagnostics => t.rel.clone(),
            _ => symbol,
        };
        let missing = match &server {
            Some(Err(why)) => Some(format!("[language server unavailable: {why}]\n")),
            _ => None,
        };
        let server = server.and_then(Result::ok);
        let server = server.as_deref().map(|s| s as &dyn intel::Backend);
        let asked =
            async { intel::ask(server, &index, query, &name, LANGUAGE_SERVER_PATIENCE).await };
        let mut answer = tokio::select! {
            a = asked => a?,
            () = ctx.cancel.cancelled() => return Err("the call was cancelled".into()),
        };
        if let Some(m) = missing {
            answer.note.insert_str(0, &m);
        }
        // The server answers for the whole folder.
        if !t.rel.is_empty() {
            let under = format!("{}/", t.rel);
            answer
                .locations
                .retain(|l| l.path == t.rel || l.path.starts_with(&under));
        }
        Ok(answer.render(str::to_owned, neo_core::MAX_TOOL_OUTPUT_BYTES))
    }

    async fn shell(&self, ctx: &ToolCtx, args: &Value) -> Result<(String, bool), String> {
        let folder = match args["cwd"].as_str().filter(|c| !c.trim().is_empty()) {
            Some(c) => self.target(&ctx.session_id, c)?.path,
            None => self.folder(&ctx.session_id).ok_or(NO_FOLDER)?,
        };
        if !folder.is_dir() {
            return Err("`cwd` is not a folder".into());
        }
        let timeout_s = args["timeout_s"]
            .as_u64()
            .unwrap_or(self.shell_default_s)
            .clamp(1, proxy::SHELL_MAX_TIMEOUT_S);
        let ran = self
            .host
            .run(Run {
                session: &ctx.session_id,
                call_id: &ctx.call_id,
                command: proxy::str_arg(args, "command"),
                cwd: &folder,
                timeout: Duration::from_secs(timeout_s),
                max_output: SHELL_MAX_OUTPUT - 256,
                cancel: &ctx.cancel,
                progress: &ctx.progress,
            })
            .await?;
        let mut out = ran.output;
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&match ran.exit {
            Exit::Code(c) => format!("[exit code {c}]"),
            Exit::Signal(s) => format!("[killed by signal {s}]"),
            Exit::TimedOut => format!("[killed: time limit of {timeout_s} s reached]"),
            Exit::Cancelled => "[killed: the call was cancelled]".to_owned(),
        });
        Ok((out, ran.truncated))
    }
}

struct Target {
    path: PathBuf,
    /// In the folder, `/` between components; empty for the folder itself.
    rel: String,
}

struct Planned {
    rel: String,
    done: String,
    change: Change,
}

/// The path of `raw` in `root` (canonical), links followed for as far as the path exists. A `file:` URI, an
/// absolute path of the folder and a relative path all work; anything that leaves the folder is refused.
fn inside(root: &Path, raw: &str) -> Result<String, String> {
    const OUT: &str = "refused: this path is outside the project folder";
    let raw = raw.trim();
    let decoded = raw
        .starts_with("file://")
        .then(|| url::Url::parse(raw).ok()?.to_file_path().ok())
        .flatten();
    let given = decoded.unwrap_or_else(|| PathBuf::from(raw));
    if raw.contains('\0') || raw.starts_with('~') {
        return Err(OUT.into());
    }
    // `..` is folded before any link is followed, as an editor does.
    let mut at = PathBuf::new();
    let full = if given.is_absolute() {
        given
    } else {
        root.join(given)
    };
    for c in full.components() {
        match c {
            Component::ParentDir => {
                at.pop();
            }
            Component::CurDir => {}
            c => at.push(c),
        }
    }
    // The deepest part that exists, its links followed; the rest is only names.
    let (mut head, mut tail) = (at.clone(), Vec::new());
    let real = loop {
        match head.canonicalize() {
            Ok(r) => break r,
            // A dangling link would be followed by a write.
            Err(_) if head.symlink_metadata().is_ok() => {
                return Err("refused: this path goes through a link that leads nowhere".into())
            }
            Err(_) => {
                let name = head.file_name().ok_or(OUT)?.to_owned();
                tail.push(name);
                head.pop();
            }
        }
    };
    let mut rel = real.strip_prefix(root).map_err(|_| OUT)?.to_path_buf();
    rel.extend(tail.iter().rev());
    rel.to_str()
        .map(str::to_owned)
        .ok_or_else(|| "the path is not valid UTF-8".into())
}

fn is_binary(path: &Path) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    let opened = std::fs::File::open(path).and_then(|f| f.take(8192).read_to_end(&mut head));
    opened.is_ok() && (edit::looks_binary(&head) || crate::daemon::docs::detect(&head).is_some())
}

struct LocalTool {
    local: Arc<Local>,
    name: &'static str,
    kind: Kind,
}

impl LocalTool {
    fn output_of(kind: Kind) -> usize {
        match kind {
            Kind::ReadFile => proxy::READ_MAX_OUTPUT,
            _ => proxy::OTHER_MAX_OUTPUT,
        }
    }

    fn writes(&self) -> bool {
        matches!(self.kind, Kind::WriteFile | Kind::PatchFile)
    }
}

#[async_trait::async_trait]
impl Tool for LocalTool {
    fn name(&self) -> &str {
        self.name
    }

    fn schema(&self) -> Value {
        let mut s = proxy::schema_of(self.kind, self.name, false, None, false);
        if let Some(d) = s["description"].as_str() {
            let d = d
                .replace("in the session workspace", "in the project folder")
                .replace("a workspace", "a project");
            s["description"] = Value::String(d);
        }
        if self.kind == Kind::ShellExec {
            s["parameters"]["properties"]["cwd"] = serde_json::json!({
                "type": "string",
                "description": "Folder to run in, relative to the project folder (default: the project folder)."
            });
        }
        s
    }

    fn prepare_args(&self, session: &str, mut args: Value) -> Value {
        let Some(root) = self.local.folder(session) else {
            return args;
        };
        let Value::Object(m) = &mut args else {
            return args;
        };
        if self.kind == Kind::ShellExec {
            for (theirs, ours) in [("workdir", "cwd"), ("timeout", "timeout_s")] {
                if let Some(v) = m.remove(theirs) {
                    m.entry(ours).or_insert(v);
                }
            }
        }
        // The card, the remembered approvals and the floor all see the one path that is meant.
        let key = if self.kind == Kind::ShellExec {
            "cwd"
        } else {
            "path"
        };
        if let Some(p) = m.get(key).and_then(Value::as_str) {
            if let Ok(rel) = inside(&root, p) {
                let rel = if rel.is_empty() { ".".into() } else { rel };
                m.insert(key.into(), Value::String(rel));
            }
        }
        if self.writes() {
            if let Some(spec) = self.approval(&args) {
                let mut g = lock(&self.local.asked);
                let asked = g.entry(session.to_owned()).or_default();
                if asked.len() >= ASKED_MAX {
                    asked.pop_front();
                }
                asked.push_back(Asked {
                    by: sub_agent(),
                    spec,
                    args: args.clone(),
                });
            }
        }
        args
    }

    fn max_output_bytes(&self) -> usize {
        LocalTool::output_of(self.kind)
    }

    fn approval(&self, args: &Value) -> Option<ApprovalSpec> {
        if proxy::validate(self.kind, args).is_err() || args.get("patch").is_some() {
            return None;
        }
        let path = proxy::display(proxy::str_arg(args, "path"));
        let (command, description, pattern_key) = match self.kind {
            Kind::WriteFile => (
                format!(
                    "write_file {path} (create or replace, {} bytes)",
                    proxy::str_arg(args, "content").len()
                ),
                "Create or replace a file of the project".to_owned(),
                format!("write_file:{}", proxy::str_arg(args, "path")),
            ),
            Kind::PatchFile => (
                format!("patch_file {path}"),
                format!(
                    "Edit a file of the project. Replace: {} With: {}",
                    proxy::preview(proxy::str_arg(args, "old_string")),
                    proxy::preview(proxy::str_arg(args, "new_string"))
                ),
                format!("patch_file:{}", proxy::str_arg(args, "path")),
            ),
            Kind::ShellExec => {
                let command = proxy::str_arg(args, "command");
                let place = match args["cwd"].as_str() {
                    Some(c) if !c.is_empty() && c != "." => format!(" in `{}`", proxy::display(c)),
                    _ => String::new(),
                };
                (
                    proxy::display(command),
                    format!("Run this command on your machine{place}, as you, without isolation"),
                    format!("shell_exec:{}", command.trim()),
                )
            }
            _ => return None,
        };
        // Installing packages is asked every time, as with the daemon.
        let install = self.kind == Kind::ShellExec && {
            use neo_core::approval::{packages, shell};
            let raw = proxy::str_arg(args, "command");
            packages::classify(&shell::parse(&floor::clean_text(raw)), raw).is_some()
        };
        Some(ApprovalSpec {
            command,
            description,
            pattern_key,
            allow_session: !install,
            allow_permanent: !install,
            tainted_by: Vec::new(),
        })
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        if self.writes() {
            // It has its answer: no card is about it any more.
            let by = sub_agent();
            if let Some(asked) = lock(&self.local.asked).get_mut(&ctx.session_id) {
                if let Some(i) = asked.iter().position(|a| a.by == by && a.args == args) {
                    asked.remove(i);
                }
            }
        }
        proxy::validate(self.kind, &args)?;
        if args.get("patch").is_some() {
            return Err("invalid arguments: give `path`, `old_string` and `new_string`".into());
        }
        let (content, truncated) = match self.kind {
            Kind::ReadFile => self.local.read(&ctx.session_id, &args).await?,
            Kind::ListDir => self.local.list(&ctx.session_id, &args).await?,
            Kind::SearchFiles => self.local.search(&ctx, &args).await?,
            Kind::CodeIntel => self.local.code_intel(&ctx, &args).await?,
            Kind::WriteFile | Kind::PatchFile => {
                // Whatever was approved before: the resolved path goes through the floor again.
                if floor::write_path_floor(proxy::str_arg(&args, "path")).is_some() {
                    return Err("BLOCKED: this is a protected path".into());
                }
                (self.local.write(&ctx, self.kind, &args).await?, false)
            }
            Kind::ShellExec => self.local.shell(&ctx, &args).await?,
            Kind::WebFetch | Kind::Process | Kind::Checkpoint => {
                return Err("not available here".into())
            }
        };
        Ok(ToolOutput { content, truncated })
    }
}
