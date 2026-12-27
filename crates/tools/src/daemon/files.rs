//! The five file tools (`read_file`, `list_dir`, `search_files`, `write_file`,
//! `patch_file`) on top of the confined [`Workspace`] operations.
//!
//! Arguments are parsed strictly (unknown fields refused). Output is text for
//! the model: names and matched lines are escaped so a hostile file name
//! cannot forge extra lines, and error messages never carry host paths.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use neo_core::profile_policy::RootGrant;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

use crate::intel;

use super::checkpoint::{self, CpLimits, Store};
use super::docs;
use super::edit;
use super::library;
use super::ocr;
use super::outline;
use super::server::{clamp, CallCtx, ExecCall, ToolRunner};
use super::workspace::{
    glob_matches, EntryKind, FileStamp, FsError, Hit, SearchMode, SearchSpec, Stop, Workspace,
    WorkspaceRoot, PATCH_FILE_MAX, SEARCH_HITS_MAX,
};
use super::Output;

/// Entries a listing returns.
pub(crate) const LIST_MAX: usize = 500;
/// Room kept in `read_file` output for the continuation footers.
const FOOTER_RESERVE: usize = 256;

/// Not a tool of the model: the server asks which host roots this daemon serves (names, modes and
/// whether the mount is read-only; never a path). The registry of the server does not list it, so
/// no model and no script can call it.
pub const ROOTS_INFO: &str = "roots_info";

/// Not a tool of the model either (same reason): the server asks the daemon to copy the workspace
/// of a session, as it was at an instant, into a new empty `s_<name>` workspace (session
/// bifurcation). Arguments `{to, before?}`, set by the server alone.
pub const WORKSPACE_FORK: &str = "workspace_fork";

/// Not a tool of the model either: the server deletes a file or an EMPTY folder the person chose in the
/// file explorer. Arguments `{path}`, set by the server alone; the registry of the server does not
/// list it, so no model and no script can call it.
pub const WORKSPACE_DELETE: &str = "workspace_delete";

/// Server-only as well: creates a folder / renames or moves an entry, from the file explorer.
/// Arguments `{path}` and `{from, to}`.
pub const WORKSPACE_MKDIR: &str = "workspace_mkdir";
pub const WORKSPACE_RENAME: &str = "workspace_rename";

const FILE_TOOLS: [&str; 7] = [
    "code_intel",
    "read_file",
    "list_dir",
    "search_files",
    "write_file",
    "patch_file",
    "checkpoint",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteArgs {
    path: String,
    /// A folder with its content (links unlinked, never followed).
    #[serde(default)]
    recursive: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameArgs {
    from: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadArgs {
    path: String,
    /// First line to read, 1-indexed (default 1); negative: the last N lines (upstream's tail).
    offset: Option<i64>,
    /// Most lines to read (default and maximum 2000).
    limit: Option<usize>,
    /// What the file defines instead of its text.
    outline: Option<bool>,
    /// One definition of the file instead of a range of lines.
    symbol: Option<String>,
}

impl ReadArgs {
    pub(crate) fn of(args: Value) -> Result<ReadArgs, String> {
        let a: ReadArgs = parse(args)?;
        a.check()?;
        Ok(a)
    }

    /// An outline does not show the text: it is not a reading that allows a write.
    pub(crate) fn shows_text(&self) -> bool {
        self.outline != Some(true)
    }

    fn symbol(&self) -> Option<&str> {
        self.symbol.as_deref().filter(|s| !s.trim().is_empty())
    }

    /// A call that asks for nothing, or for two things: refused before the file is opened.
    fn check(&self) -> Result<(), String> {
        if self.limit == Some(0) {
            return Err("invalid arguments: `limit` must be at least 1".to_string());
        }
        if self.offset == Some(0) {
            return Err(
                "invalid arguments: `offset` is a line number, starting at 1 (negative: the \
                 last N lines)"
                    .to_string(),
            );
        }
        if !self.shows_text() && self.symbol().is_some() {
            return Err("invalid arguments: give `outline` or `symbol`, not both".to_string());
        }
        Ok(())
    }

    /// What the call shows of the file, whose bytes are `data`; and whether something is left.
    pub(crate) fn show(&self, data: Vec<u8>, max_output: usize) -> Result<(String, bool), String> {
        if !self.shows_text() {
            return outline::outline(&self.path, &data, max_output);
        }
        if let Some(wanted) = self.symbol() {
            let (from, to, note) = outline::symbol(&self.path, &data, wanted)?;
            let (mut text, more) = page(
                data,
                Some(from as i64),
                Some(to + 1 - from),
                max_output,
                true,
            )?;
            if let Some(note) = note {
                text.push_str(&note);
            }
            return Ok((text, more));
        }
        let (mut text, more) = page(data, self.offset, self.limit, max_output, false)?;
        // The whole file was asked for and does not fit: there is a shorter way.
        let whole = self.offset.is_none() && self.limit.is_none();
        if more && whole && outline::known(&self.path) {
            let at = text.rfind("[truncated").unwrap_or(text.len());
            text.insert_str(at, "[`outline: true` lists what this file defines]\n");
        }
        Ok((text, more))
    }
}

/// Most lines one `read_file` call returns, and the size of the file it will read at all.
const READ_LINES_MAX: usize = 2000;
pub(crate) const READ_FILE_MAX: u64 = 32 * 1024 * 1024;
/// Longest line shown whole (the rest is replaced by a note).
const READ_LINE_MAX: usize = 2000;

/// `LINE|text` for the lines of `data` from `offset` (1-indexed), at most `limit` lines and
/// `budget` bytes; returns the text and the next offset when something remains.
fn numbered_lines(data: &[u8], offset: u64, limit: usize, budget: usize) -> (String, Option<u64>) {
    let text = String::from_utf8_lossy(data);
    let mut out = String::new();
    let mut shown = 0usize;
    let mut n = 0u64;
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        // A final empty piece after the last newline is not a line.
        if line.is_empty() && lines.peek().is_none() {
            break;
        }
        n += 1;
        if n < offset {
            continue;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut shown_line = line.to_string();
        if shown_line.chars().count() > READ_LINE_MAX {
            shown_line = shown_line.chars().take(READ_LINE_MAX).collect();
            shown_line.push_str(" [line truncated]");
        }
        let row = format!("{n}|{shown_line}\n");
        if shown >= limit || (shown > 0 && out.len() + row.len() > budget) {
            return (out, Some(n));
        }
        out.push_str(&row);
        shown += 1;
    }
    (out, None)
}

/// Number of lines of `data`, counted like `numbered_lines` (a final newline ends a line, it does
/// not start another).
fn count_lines(data: &[u8]) -> u64 {
    let nl = data.iter().filter(|b| **b == b'\n').count() as u64;
    if data.is_empty() || data.ends_with(b"\n") {
        nl
    } else {
        nl + 1
    }
}

/// What a call may spend on a document: less than its time limit (`proxy`), or what was read would be lost.
const DOCUMENT_TIME: Duration = Duration::from_secs(24);

/// What `read_file` shows of a file whose bytes are `data`: numbered lines from `offset`, at most
/// `limit` of them and `max_output` bytes, then where to go on; and whether something is left. `part`: the lines
/// are all that was asked for, what follows them in the file is not left over.
fn page(
    data: Vec<u8>,
    offset: Option<i64>,
    limit: Option<usize>,
    max_output: usize,
    part: bool,
) -> Result<(String, bool), String> {
    // A document (PDF, Word, Excel, PowerPoint, EPUB) is read as its TEXT, judged on the
    // bytes; the parsers run under hard limits (see `docs`).
    let data = match docs::detect(&data) {
        Some(kind) => {
            let end = Instant::now() + DOCUMENT_TIME;
            let text = docs::extract(kind, &data)
                .map_err(|e| format!("this {} could not be read: {e}", kind.label()))?;
            let left = end.saturating_duration_since(Instant::now());
            let read = ocr::complete(text, &data, left);
            let beware = match read.scanned.as_str() {
                "" => String::new(),
                p => format!("; read by OCR, names and figures may be wrong: pages {p}"),
            };
            format!(
                "[{}: text extracted, layout and images not shown{beware}]\n{}",
                kind.label(),
                read.text
            )
            .into_bytes()
        }
        None => {
            if data.contains(&0) {
                return Err(
                    "this looks like a binary file; read_file reads text and documents \
                     (PDF, Word, Excel, PowerPoint, EPUB); use shell_exec with file/xxd to \
                     inspect anything else"
                        .to_string(),
                );
            }
            data
        }
    };
    let budget = max_output.saturating_sub(FOOTER_RESERVE);
    let asked = limit.unwrap_or(READ_LINES_MAX);
    let limit = asked.min(READ_LINES_MAX);
    let first = match offset {
        Some(n) if n < 0 => {
            let total = count_lines(&data);
            total.saturating_sub(n.unsigned_abs().min(total)) + 1
        }
        Some(n) => n as u64,
        None => 1,
    };
    let (mut content, next) = numbered_lines(&data, first, limit, budget);
    if content.is_empty() && next.is_none() {
        content = if data.is_empty() {
            "(empty file)".to_string()
        } else {
            "(no lines at this offset: past the end of the file)".to_string()
        };
    }
    let end = first.saturating_add(asked as u64);
    let next = next.filter(|n| !part || *n < end);
    let more = next.is_some();
    if let Some(n) = next {
        content.push_str(&format!("[truncated: continue with offset={n}]"));
    }
    Ok((content, more))
}

/// Room kept for the notes that follow the hits of a search.
const HITS_NOTES_RESERVE: usize = 1024;

/// One page of `search_files`. Matching lines are grouped: the path of the file on its own line, then its
/// lines (`12: text`, or `12- text` for context), so the path is written once. A page ends before `max`
/// bytes, never in the middle: a cut there would leave lines without the name of their file.
pub(crate) struct HitPage {
    pub(crate) rows: Vec<String>,
    /// Hits shown (`rows` also holds the paths).
    pub(crate) hits: usize,
    file: Option<String>,
    room: usize,
}

impl HitPage {
    pub(crate) fn new(max: usize) -> HitPage {
        HitPage {
            rows: Vec::new(),
            hits: 0,
            file: None,
            room: max - HITS_NOTES_RESERVE.min(max / 8),
        }
    }

    /// `false`: the page is full, the hit is for the next one (the first hit is always shown).
    fn push(&mut self, rows: impl IntoIterator<Item = String>) -> bool {
        let rows: Vec<String> = rows.into_iter().collect();
        let size: usize = rows.iter().map(|r| r.len() + 1).sum();
        if size > self.room && self.hits > 0 {
            return false;
        }
        self.room = self.room.saturating_sub(size);
        self.rows.extend(rows);
        self.hits += 1;
        true
    }

    /// A hit that stands on its own: a path, a count.
    pub(crate) fn row(&mut self, row: String) -> bool {
        self.push([row])
    }

    /// A line of the file `path`.
    pub(crate) fn line(&mut self, path: &str, n: u64, text: &str, context: bool) -> bool {
        let sep = if context { '-' } else { ':' };
        let new = self.file.as_deref() != Some(path);
        let heading = new.then(|| path.to_owned());
        let kept = self.push(heading.into_iter().chain([format!("{n}{sep} {text}")]));
        if kept && new {
            self.file = Some(path.to_owned());
        }
        kept
    }
}

/// Names in the directory of a missing file that look like it (same stem, either contains the
/// other, ignoring case); at most 5.
fn similar_names(ws: &Workspace, rel: &str, stop: &Stop) -> Vec<String> {
    let (dir, base) = match rel.rsplit_once('/') {
        Some((d, b)) => (d, b),
        None => (".", rel),
    };
    let base = base.to_lowercase();
    if base.is_empty() {
        return Vec::new();
    }
    let Ok(l) = ws.list(dir, 1, 500, stop) else {
        return Vec::new();
    };
    l.entries
        .iter()
        .filter(|e| e.kind == EntryKind::File)
        .filter_map(|e| e.path.rsplit('/').next().map(str::to_string))
        .filter(|n| {
            let low = n.to_lowercase();
            low != base && (low.contains(&base) || base.contains(&low))
        })
        .take(5)
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListArgs {
    path: Option<String>,
    depth: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    pattern: String,
    path: Option<String>,
    /// `content` (default), `files` (names matching the glob `pattern`) or `documents` (passages of
    /// the PDF, Office files and notes that speak of `pattern`, see `library`).
    target: Option<String>,
    file_glob: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    /// `discovery` (default) or `modified` (newest first), for `target: files`.
    order: Option<String>,
    /// `content` (default), `files_only` or `count`.
    output_mode: Option<String>,
    context: Option<usize>,
    /// The pattern is a literal text, not a regular expression (default: a regular expression,
    /// like upstream; a pattern that is not valid as one is searched as a literal, and says so).
    literal: Option<bool>,
    /// Case-insensitive matching.
    ignore_case: Option<bool>,
    /// The server's own, for its search by meaning in the documents (the proxy drops what a model writes here).
    /// `list`: the documents from the `offset`-th one; `texts`: the passages of the document `document`, from the `offset`-th one.
    index: Option<String>,
    document: Option<String>,
    /// The passages closest in meaning, best first.
    near: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CodeArgs {
    #[allow(dead_code)]
    action: String,
    #[allow(dead_code)]
    symbol: Option<String>,
    path: Option<String>,
}

/// The indexes of `code_intel`, kept between calls.
static INDEXES: LazyLock<intel::Cache> = LazyLock::new(Default::default);

/// The files of a folder of a workspace, for the code index.
struct WorkspaceSources<'a> {
    ws: Workspace,
    rel: String,
    vp: Option<String>,
    stop: &'a Stop,
}

impl intel::Sources for WorkspaceSources<'_> {
    fn walk(&self, visit: &mut intel::Visit<'_>) -> Result<bool, String> {
        self.ws
            .walk_sources(&self.rel, self.stop, &mut |path, stamp, read| {
                if !is_reserved_path(&self.vp, path) {
                    visit(path, stamp, read);
                }
            })
            .map_err(|e| describe(&e))
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.stop.check().ok()?;
        let max = intel::index::FILE_BYTES_MAX;
        self.ws.read_whole(path, max).ok().map(|(data, _)| data)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchArgs {
    path: Option<String>,
    old_string: Option<String>,
    new_string: Option<String>,
    /// Patch multi-fichiers au format V4A.
    patch: Option<String>,
    /// Replace every occurrence instead of requiring a unique one.
    replace_all: Option<bool>,
    /// `replace` (default) or `patch` (the V4A form), like upstream.
    mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckpointArgs {
    action: String,
    id: Option<String>,
    path: Option<String>,
}

fn parse<T: DeserializeOwned>(args: Value) -> Result<T, String> {
    serde_json::from_value(args).map_err(|e| format!("invalid arguments: {e}"))
}

fn describe(e: &FsError) -> String {
    match e {
        FsError::InvalidArgument(m) => format!("invalid arguments: {m}"),
        other => other.to_string(),
    }
}

/// Makes a name or a line safe to put in a one-entry-per-line listing.
pub(crate) fn escape_pub(s: &str) -> String {
    escape(s)
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:04x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// A path of a listing or a hit, back in the form the model gave: `@name/...` for a host root.
fn shown(vprefix: &Option<String>, path: &str) -> String {
    match vprefix {
        Some(p) if path.is_empty() => p.clone(),
        Some(p) => format!("{p}/{path}"),
        None => path.to_string(),
    }
}

/// Runs one file tool in `session`'s workspace. Never panics on bad input:
/// a refusal is an `ok: false` output the model can read.
pub fn run_file_tool(
    root: &WorkspaceRoot,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
    stop: &Stop,
) -> Output {
    run_file_tool_in(root, session, tool, args, max_output, stop, None)
}

/// The grants a call carries (`hroots`, set by the server only): `Ok(None)` when absent (the
/// daemon's own roots apply), the list otherwise. A malformed value is an error: the call is
/// refused, never run with more roots than were meant.
pub fn take_grants(args: &mut Value) -> Result<Option<Vec<RootGrant>>, String> {
    let Value::Object(m) = args else {
        return Ok(None);
    };
    match m.remove("hroots") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value::<Vec<RootGrant>>(v)
            .map(Some)
            .map_err(|_| "invalid arguments: `hroots` is malformed".to_string()),
    }
}

/// Like [`run_file_tool`], for a call whose server granted only some host roots.
pub fn run_file_tool_in(
    root: &WorkspaceRoot,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
) -> Output {
    let result = run(root, session, tool, args, max_output, stop, grants);
    let (ok, content, truncated) = match result {
        Ok((content, truncated)) => (true, content, truncated),
        Err(message) => (false, message, false),
    };
    let (content, cut) = clamp(content, max_output);
    Output {
        ok,
        content,
        truncated: truncated || cut,
    }
}

/// `search_files`, target `documents`: the same walk and the same refusals as the other targets.
fn search_documents(
    session: &str,
    ws: &Workspace,
    rel: &str,
    vp: &Option<String>,
    a: &SearchArgs,
    max_output: usize,
    stop: &Stop,
) -> Result<(String, bool), String> {
    let spec = SearchSpec {
        pattern: "*".into(),
        glob: Some(library::GLOB.into()),
        mode: SearchMode::Names,
        // One more tells that some were left out; many are in folders that are not searched.
        most: Some(20 * library::DOCUMENTS_MAX),
        ..SearchSpec::default()
    };
    let found = ws.search_with(rel, &spec, stop).map_err(|e| describe(&e))?;
    // The folder asked for is searched, even one that a wider search leaves out.
    let base = format!("{}/", rel.trim_end_matches('/'));
    let chosen = |p: &str| {
        a.file_glob.as_deref().is_none_or(|g| glob_matches(g, p))
            && (p == rel || library::wanted(p.strip_prefix(&base).unwrap_or(p)))
            && !is_reserved_path(vp, p)
    };
    let mut paths: Vec<&str> = found.hits.iter().map(|h| h.path.as_str()).collect();
    paths.retain(|p| chosen(p));
    let left_out = paths.len().saturating_sub(library::DOCUMENTS_MAX);
    paths.truncate(library::DOCUMENTS_MAX);
    let sources: Vec<library::Source<'_>> = paths
        .iter()
        .filter_map(|p| {
            let st = ws.stamp(p).ok()??;
            let name = shown(vp, p);
            // A text kept in memory is found again only from where it was read: a host folder is the same
            // for everyone who may walk it, a workspace is that of its session.
            let place = if name.starts_with('@') { "" } else { session };
            Some(library::Source {
                key: format!("{place}\0{name}\0{}\0{}\0{}", st.ino, st.size, st.mtime_ns),
                name: escape(&name),
                read: Box::new(move || {
                    ws.read_whole(p, library::BYTES_MAX)
                        .map(|(data, _)| data)
                        .map_err(|e| describe(&e))
                }),
            })
        })
        .collect();
    match a.index.as_deref() {
        None => {}
        Some("list") => {
            let all = library::list(&sources, a.offset.unwrap_or(0), max_output);
            return Ok((all.to_string(), false));
        }
        Some("texts") => {
            let wanted = a.document.as_deref().unwrap_or_default();
            let s = sources.iter().find(|s| s.name == wanted);
            let s = s.ok_or("no such document")?;
            let from = a.offset.unwrap_or(0);
            let got = library::texts(s, from, max_output, &|| stop.check().is_err())?;
            return Ok((got.to_string(), false));
        }
        Some(_) => return Err("invalid arguments: `index` must be list or texts".into()),
    }
    let near = a.near.iter().flatten();
    let near: Vec<u64> = near
        .filter_map(|id| u64::from_str_radix(id, 16).ok())
        .collect();
    let (mut out, more) = library::search(
        &a.pattern,
        &sources,
        a.limit,
        a.offset.unwrap_or(0),
        max_output,
        &near,
        &|| stop.check().is_err(),
    )?;
    if left_out > 0 || found.truncated {
        out.push_str(&format!(
            "\n[only the first {} documents were searched: give a `path`]",
            sources.len()
        ));
    }
    Ok((out, more))
}

fn run(
    root: &WorkspaceRoot,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
) -> Result<(String, bool), String> {
    match tool {
        "read_file" => {
            let a = ReadArgs::of(args)?;
            let (ws, rel, vp) = root
                .target_in(session, &a.path, grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            let (data, _) = match ws.read_whole(&rel, READ_FILE_MAX) {
                Ok(r) => r,
                Err(FsError::NotFound) => {
                    let near = similar_names(&ws, &rel, stop);
                    let mut m = describe(&FsError::NotFound);
                    if !near.is_empty() {
                        m.push_str(&format!(
                            "; similar names in that folder: {}",
                            near.join(", ")
                        ));
                    }
                    return Err(m);
                }
                // A directory is listed (upstream: `path` may name a directory).
                Err(FsError::IsADirectory) => {
                    return run(
                        root,
                        session,
                        "list_dir",
                        serde_json::json!({"path": a.path}),
                        max_output,
                        stop,
                        grants,
                    );
                }
                Err(e) => return Err(describe(&e)),
            };
            a.show(data, max_output)
        }
        "list_dir" => {
            let a: ListArgs = parse(args)?;
            let (ws, rel, vp) = root
                .target_in(session, a.path.as_deref().unwrap_or("."), grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            let l = ws
                .list(&rel, a.depth.unwrap_or(1), LIST_MAX, stop)
                .map_err(|e| describe(&e))?;
            let mut lines: Vec<String> = Vec::with_capacity(l.entries.len() + 1);
            for e in l.entries.iter().filter(|e| !is_reserved_path(&vp, &e.path)) {
                let mut line = escape(&shown(&vp, &e.path));
                match e.kind {
                    EntryKind::Dir => line.push('/'),
                    EntryKind::File => line.push_str(&format!(" ({} bytes)", e.size)),
                    EntryKind::Symlink => line.push_str(" (symlink)"),
                    EntryKind::Special => line.push_str(" (special file)"),
                }
                if e.non_utf8 {
                    line.push_str(" [name is not valid UTF-8]");
                }
                lines.push(line);
            }
            if lines.is_empty() {
                lines.push("(empty)".to_string());
            }
            if l.truncated {
                lines.push(format!("[listing truncated at {LIST_MAX} entries]"));
            }
            Ok((lines.join("\n"), l.truncated))
        }
        "code_intel" => {
            let a: CodeArgs = parse(args.clone())?;
            let (query, symbol) = intel::Query::of(&args)?;
            let (ws, rel, vp) = root
                .target_in(session, a.path.as_deref().unwrap_or("."), grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            // One index per folder looked at: a host root is shared, a session folder is its own.
            let key = match &vp {
                Some(root) => format!("{root}\0{rel}"),
                None => format!("\0{session}\0{rel}"),
            };
            let sources = WorkspaceSources {
                ws,
                rel: rel.clone(),
                vp: vp.clone(),
                stop,
            };
            let index = INDEXES.of(&key);
            let mut index = index.lock().unwrap_or_else(PoisonError::into_inner);
            // The index is already limited to `path`: diagnostics need no filter of their own.
            let symbol = if query == intel::Query::Diagnostics {
                String::new()
            } else {
                symbol
            };
            let answer = index.answer(&sources, query, &symbol)?;
            stop.check().map_err(|e| describe(&e))?;
            Ok(answer.render(|p| shown(&vp, p), max_output))
        }
        "search_files" => {
            let a: SearchArgs = parse(args)?;
            let (ws, rel, vp) = root
                .target_in(session, a.path.as_deref().unwrap_or("."), grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            if a.target.as_deref() == Some("documents") {
                return search_documents(session, &ws, &rel, &vp, &a, max_output, stop);
            }
            let target_files = match a.target.as_deref() {
                None | Some("content") => false,
                Some("files") => true,
                Some(_) => {
                    return Err(
                        "invalid arguments: `target` must be content, files or documents"
                            .to_string(),
                    )
                }
            };
            let mode = match (target_files, a.output_mode.as_deref()) {
                (true, _) => SearchMode::Names,
                (false, None | Some("content")) => SearchMode::Lines,
                (false, Some("files_only")) => SearchMode::FilesWithMatch,
                (false, Some("count")) => SearchMode::Count,
                _ => {
                    return Err(
                        "invalid arguments: `output_mode` must be content, files_only or count"
                            .to_string(),
                    )
                }
            };
            let by_time = match a.order.as_deref() {
                None | Some("discovery") => false,
                Some("modified") => true,
                Some(_) => {
                    return Err(
                        "invalid arguments: `order` must be discovery or modified".to_string()
                    )
                }
            };
            let limit = a.limit.unwrap_or(50).clamp(1, SEARCH_HITS_MAX);
            let offset = a.offset.unwrap_or(0);
            let mut spec = SearchSpec {
                most: None,
                pattern: a.pattern.clone(),
                regex: !a.literal.unwrap_or(false) && !target_files,
                icase: a.ignore_case.unwrap_or(false),
                // For `target: files` the pattern IS the glob.
                glob: if target_files {
                    Some(a.pattern.clone())
                } else {
                    a.file_glob.clone()
                },
                mode,
                context: a.context.unwrap_or(0),
            };
            let mut note = None;
            let s = match ws.search_with(&rel, &spec, stop) {
                Err(FsError::InvalidArgument(m))
                    if spec.regex && m.starts_with("invalid regular") =>
                {
                    spec.regex = false;
                    note = Some(format!(
                        "[{m}; searched `{}` as a literal text instead]",
                        escape(&a.pattern)
                    ));
                    ws.search_with(&rel, &spec, stop)
                        .map_err(|e| describe(&e))?
                }
                other => other.map_err(|e| describe(&e))?,
            };
            let mut hits: Vec<&Hit> = s
                .hits
                .iter()
                .filter(|h| !is_reserved_path(&vp, &h.path))
                .collect();
            if target_files && by_time {
                hits.sort_by_key(|h| std::cmp::Reverse(h.mtime));
            }
            let total = hits.len();
            let mut page = HitPage::new(max_output);
            for h in hits.iter().skip(offset).take(limit) {
                let path = escape(&shown(&vp, &h.path));
                let kept = match mode {
                    SearchMode::Names | SearchMode::FilesWithMatch => page.row(path),
                    SearchMode::Count => page.row(format!("{path}: {}", h.line)),
                    SearchMode::Lines => page.line(&path, h.line, &escape(&h.text), h.context),
                };
                if !kept {
                    break;
                }
            }
            let end = offset + page.hits;
            let page = page.rows;
            let mut lines = Vec::new();
            lines.extend(note);
            let empty = page.is_empty();
            lines.extend(page);
            if empty {
                lines.push("no matches".to_string());
            }
            if end < total && !empty {
                lines.push(format!(
                    "[{} more results; continue with offset={end}]",
                    total - end
                ));
            }
            if s.truncated {
                lines.push("[results truncated]".to_string());
            }
            if s.skipped > 0 {
                lines.push(format!(
                    "[{} files skipped: too big, binary or hard linked]",
                    s.skipped
                ));
            }
            if matches!(mode, SearchMode::Lines)
                && !empty
                && !s.truncated
                && s.skipped == 0
                && end >= total
            {
                lines.push(
                    "[complete: every file under the path was searched, hidden files included; \
                     no need to search again]"
                        .to_string(),
                );
            }
            Ok((lines.join("\n"), s.truncated))
        }
        WORKSPACE_DELETE => {
            let a: DeleteArgs = parse(args)?;
            let (ws, rel, vp) = root
                .target_in(session, &a.path, grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            if rel == "." || rel.is_empty() {
                return Err("refused: the root of a workspace cannot be deleted".to_string());
            }
            // A file first; a directory (EMPTY, or with its content when asked) when the path is one.
            let mut count = 1;
            match ws.remove_file(&rel, stop) {
                Err(FsError::IsADirectory) if a.recursive => {
                    count = ws.remove_tree(&rel, stop).map_err(|e| describe(&e))?;
                    Ok(())
                }
                Err(FsError::IsADirectory) => ws.remove_dir(&rel, stop),
                other => other,
            }
            .map_err(|e| describe(&e))?;
            Ok((
                format!("deleted {} ({count} entries)", escape(&a.path)),
                false,
            ))
        }
        WORKSPACE_MKDIR => {
            let a: PathArgs = parse(args)?;
            let (ws, rel, vp) = root
                .target_in(session, &a.path, grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            ws.make_dir(&rel, stop).map_err(|e| describe(&e))?;
            Ok((format!("created {}", escape(&a.path)), false))
        }
        WORKSPACE_RENAME => {
            let a: RenameArgs = parse(args)?;
            let (ws, from, vp) = root
                .target_in(session, &a.from, grants)
                .map_err(|e| describe(&e))?;
            let (_, to, vp_to) = root
                .target_in(session, &a.to, grants)
                .map_err(|e| describe(&e))?;
            if vp != vp_to {
                return Err("refused: a file cannot be moved to another root".to_string());
            }
            check_reserved(&vp, &from)?;
            check_reserved(&vp, &to)?;
            if from == "." || from.is_empty() {
                return Err("refused: the root of a workspace cannot be moved".to_string());
            }
            ws.rename(&from, &to, stop).map_err(|e| describe(&e))?;
            Ok((
                format!("moved {} to {}", escape(&a.from), escape(&a.to)),
                false,
            ))
        }
        "write_file" => {
            let a: WriteArgs = parse(args)?;
            let (ws, rel, vp) = root
                .target_in(session, &a.path, grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            ws.write_atomic(&rel, a.content.as_bytes(), stop)
                .map_err(|e| describe(&e))?;
            Ok((
                format!("wrote {} bytes to {}", a.content.len(), escape(&a.path)),
                false,
            ))
        }
        "patch_file" => {
            let a: PatchArgs = parse(args)?;
            if a.mode.as_deref() == Some("patch") && a.patch.is_none() {
                return Err("invalid arguments: mode `patch` needs `patch`".to_string());
            }
            if a.patch.is_some() {
                return Err(
                    "patch_file with `patch` (several files) is not available on this daemon \
                     configuration"
                        .to_string(),
                );
            }
            let (Some(path), Some(old), Some(new)) = (&a.path, &a.old_string, &a.new_string) else {
                return Err(
                    "invalid arguments: give `path`, `old_string` and `new_string`".to_string(),
                );
            };
            let (ws, rel, vp) = root
                .target_in(session, path, grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            if a.replace_all == Some(true) {
                if old.is_empty() {
                    return Err("invalid arguments: old_string must not be empty".to_string());
                }
                let (data, _) = ws
                    .read_whole(&rel, PATCH_FILE_MAX)
                    .map_err(|e| describe(&e))?;
                let text = String::from_utf8(data)
                    .map_err(|_| "refused: the file is not valid UTF-8 text".to_string())?;
                let n = text.matches(old.as_str()).count();
                if n == 0 {
                    return Err("old_string was not found in the file".to_string());
                }
                let out = text.replace(old.as_str(), new);
                ws.write_atomic(&rel, out.as_bytes(), stop)
                    .map_err(|e| describe(&e))?;
                return Ok((format!("patched {}: {n} replacements", escape(path)), false));
            }
            match ws.patch(&rel, old, new, stop) {
                Err(FsError::NoMatch) => match edit::strip_gutter(old) {
                    // `old_string` pasted with the gutter of read_file: retry without it.
                    Some(bare) => {
                        let bare_new = edit::strip_gutter(new).unwrap_or_else(|| new.clone());
                        ws.patch(&rel, &bare, &bare_new, stop)
                            .map_err(|e| describe(&e))?;
                    }
                    None => return Err(describe(&FsError::NoMatch)),
                },
                other => other.map_err(|e| describe(&e))?,
            }
            Ok((format!("patched {}: 1 replacement", escape(path)), false))
        }
        "checkpoint" => Err("checkpoints are disabled".to_string()),
        _ => Err("unknown tool".to_string()),
    }
}

/// Runs the file tools of the daemon. The blocking file work happens on the
/// blocking pool and stops cooperatively when the call is cancelled.
pub struct FileRunner {
    root: Arc<WorkspaceRoot>,
    /// État de fichiers par session (garde de lecture avant écriture, instantanés).
    sessions: Mutex<HashMap<String, Arc<Mutex<SessionFiles>>>>,
}

impl FileRunner {
    pub fn new(root: Arc<WorkspaceRoot>) -> FileRunner {
        FileRunner {
            root,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// `workspace_fork` : le seul sens permis est vers un espace PARTAGÉ (`s_...`) vide, jamais vers
    /// l'espace d'un profil, jamais vers soi-même.
    async fn fork(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ForkArgs {
            to: String,
            before: Option<u64>,
        }
        let refuse = |m: &str| {
            Ok(Output {
                ok: false,
                content: m.to_string(),
                truncated: false,
            })
        };
        let Ok(a) = serde_json::from_value::<ForkArgs>(call.args) else {
            return refuse("invalid arguments: workspace_fork takes `to` and `before`");
        };
        if !a.to.starts_with(crate::client::SHARED_WORKSPACE_PREFIX)
            || a.to == call.session_id
            || !super::workspace::valid_session_id(&a.to)
        {
            return refuse("refused: a workspace is forked into another, empty, shared workspace");
        }
        let root = self.root.clone();
        let from = call.session_id;
        let stop = Stop::from_token(ctx.cancel.clone());
        let done = tokio::task::spawn_blocking(move || {
            let src = root.workspace(&from).map_err(|e| describe(&e))?;
            let dst = root.workspace(&a.to).map_err(|e| describe(&e))?;
            checkpoint::fork(&src, &dst, a.before, &stop)
        })
        .await
        .map_err(|_| "internal_error".to_string())?;
        Ok(match done {
            Ok(report) => Output {
                ok: true,
                content: serde_json::to_string(&report).unwrap_or_default(),
                truncated: false,
            },
            Err(m) => Output {
                ok: false,
                content: m,
                truncated: false,
            },
        })
    }

    fn state(&self, session: &str) -> Arc<Mutex<SessionFiles>> {
        let mut g = self.sessions.lock().unwrap_or_else(PoisonError::into_inner);
        // Bornée : une session de plus que ce plafond fait oublier l'état d'une autre (elle
        // relira ses fichiers : un refus de plus, jamais une écriture de plus).
        if g.len() >= 1024 && !g.contains_key(session) {
            if let Some(k) = g.keys().next().cloned() {
                g.remove(&k);
            }
        }
        g.entry(session.to_string()).or_default().clone()
    }
}

#[async_trait::async_trait]
impl ToolRunner for FileRunner {
    async fn exec(&self, call: ExecCall, ctx: CallCtx) -> Result<Output, String> {
        if call.tool == ROOTS_INFO {
            let infos = self.root.host_infos();
            return Ok(Output {
                ok: true,
                content: serde_json::json!({ "roots": infos }).to_string(),
                truncated: false,
            });
        }
        if call.tool == WORKSPACE_FORK {
            return self.fork(call, ctx).await;
        }
        if !FILE_TOOLS.contains(&call.tool.as_str())
            && ![WORKSPACE_DELETE, WORKSPACE_MKDIR, WORKSPACE_RENAME].contains(&call.tool.as_str())
        {
            return Err("unknown_tool".to_string());
        }
        let root = self.root.clone();
        let stop = Stop::from_token(ctx.cancel.clone());
        let mut args = call.args;
        let refuse = |m: String| {
            Ok(Output {
                ok: false,
                content: m,
                truncated: false,
            })
        };
        let grants = match take_grants(&mut args) {
            Ok(g) => g,
            Err(m) => return refuse(m),
        };
        let policy = match take_policy(&mut args) {
            Ok(p) => p,
            Err(m) => return refuse(m),
        };
        let state = policy.as_ref().map(|_| self.state(&call.session_id));
        tokio::task::spawn_blocking(move || match (policy, state) {
            (Some(fp), Some(state)) => run_file_tool_guarded(
                &root,
                &call.session_id,
                &call.tool,
                args,
                call.limits.max_output,
                &stop,
                grants.as_deref(),
                &fp,
                &state,
            ),
            _ => run_file_tool_in(
                &root,
                &call.session_id,
                &call.tool,
                args,
                call.limits.max_output,
                &stop,
                grants.as_deref(),
            ),
        })
        .await
        .map_err(|_| "internal_error".to_string())
    }

    async fn drop_workspace(&self, session_id: &str) -> Result<(), String> {
        self.sessions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(session_id);
        let root = self.root.clone();
        let id = session_id.to_string();
        tokio::task::spawn_blocking(move || root.drop_workspace(&id))
            .await
            .map_err(|_| "internal_error".to_string())?
            .map_err(|e| e.to_string())
    }
}

// ------------------------------------------------------------------------------------------
// Garde-fous d'écriture, instantanés, patch multi-fichiers
// ------------------------------------------------------------------------------------------

/// Les garde-fous que le SERVEUR demande (clé `fp`, mise par le serveur seul : la valeur du modèle
/// est retirée avant l'envoi). Sans `fp`, les outils se comportent comme avant ce lot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilePolicy {
    pub read_before_write: bool,
    pub refuse_binary: bool,
    pub fuzzy_patch: bool,
    pub syntax_check: bool,
    /// `patch_file` accepte `patch` (plusieurs fichiers).
    pub multi_patch: bool,
    /// Instantanés avant écriture et outil `checkpoint` : `None` = désactivés.
    pub checkpoints: Option<CpLimits>,
}

impl FilePolicy {
    /// Aucun garde-fou : le serveur n'envoie alors pas `fp` du tout (les appels sont exactement
    /// ceux d'avant ce lot).
    pub fn is_inert(&self) -> bool {
        *self == FilePolicy::default()
    }
}

/// Retire `fp` des arguments : `Ok(None)` s'il est absent ; une valeur mal formée refuse l'appel.
pub fn take_policy(args: &mut Value) -> Result<Option<FilePolicy>, String> {
    let Value::Object(m) = args else {
        return Ok(None);
    };
    match m.remove("fp") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value::<FilePolicy>(v)
            .map(Some)
            .map_err(|_| "invalid arguments: `fp` is malformed".to_string()),
    }
}

/// Fichiers dont l'état est retenu par session.
const STAMPS_MAX: usize = 512;

#[derive(Default)]
pub struct SessionFiles {
    stamps: HashMap<String, FileStamp>,
    order: VecDeque<String>,
    cp: Option<Store>,
}

impl SessionFiles {
    fn remember(&mut self, key: String, stamp: FileStamp) {
        if self.stamps.insert(key.clone(), stamp).is_none() {
            self.order.push_back(key);
            while self.order.len() > STAMPS_MAX {
                if let Some(old) = self.order.pop_front() {
                    self.stamps.remove(&old);
                }
            }
        }
    }

    fn forget(&mut self, key: &str) {
        self.stamps.remove(key);
        self.order.retain(|k| k != key);
    }
}

fn lock_s(m: &Mutex<SessionFiles>) -> MutexGuard<'_, SessionFiles> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Le dossier réservé aux instantanés n'est pas un dossier de l'espace pour les outils.
fn check_reserved(vp: &Option<String>, rel: &str) -> Result<(), String> {
    if vp.is_none() {
        if let Ok(c) = super::workspace::normalize(rel) {
            if c.first().is_some_and(|f| {
                [checkpoint::RESERVED_DIR, checkpoint::OLD_RESERVED_DIR].contains(f)
            }) {
                return Err("refused: this folder is reserved by the tool daemon".to_string());
            }
        }
    }
    Ok(())
}

fn is_reserved_path(vp: &Option<String>, path: &str) -> bool {
    vp.is_none()
        && [checkpoint::RESERVED_DIR, checkpoint::OLD_RESERVED_DIR]
            .iter()
            .any(|d| {
                path.strip_prefix(d)
                    .is_some_and(|r| r.is_empty() || r.starts_with('/'))
            })
}

/// Clé stable d'un fichier : préfixe de racine et segments normalisés.
fn state_key(vp: &Option<String>, rel: &str) -> Result<String, String> {
    let comps = super::workspace::normalize(rel).map_err(|e| describe(&e))?;
    let p = comps.join("/");
    Ok(match vp {
        Some(v) if p.is_empty() => v.clone(),
        Some(v) => format!("{v}/{p}"),
        None => p,
    })
}

/// Le fichier a-t-il été lu dans la session, et n'a-t-il pas changé depuis ?
fn check_fresh(
    sf: &SessionFiles,
    key: &str,
    now: FileStamp,
    shown_path: &str,
) -> Result<(), String> {
    match sf.stamps.get(key) {
        None => Err(format!(
            "refused: {} exists and was not read in this session before being modified; read it \
             with read_file first (tools.files.read_before_write)",
            escape(shown_path)
        )),
        Some(seen) if *seen != now => Err(format!(
            "refused: {} changed since you read it (another command, tool or person modified it); \
             read it again with read_file, then redo your change",
            escape(shown_path)
        )),
        Some(_) => Ok(()),
    }
}

/// Garde l'ancienne version d'un fichier avant qu'il ne soit remplacé ou créé. Rend une note pour
/// le résultat quand l'instantané n'a pas pu être pris (l'écriture continue).
#[allow(clippy::too_many_arguments)]
fn snapshot_before(
    root: &WorkspaceRoot,
    session: &str,
    sf: &mut SessionFiles,
    lim: CpLimits,
    key: &str,
    old: Option<&[u8]>,
    tool: &str,
    stop: &Stop,
) -> Option<String> {
    let sw = match root.workspace(session) {
        Ok(w) => w,
        Err(e) => return Some(format!("[no checkpoint taken: {}]", describe(&e))),
    };
    let store = sf.cp.get_or_insert_with(|| Store::load(&sw));
    match store.snapshot(&sw, key, old, tool, lim, stop) {
        Ok(id) => Some(format!("[checkpoint {id}]")),
        Err(m) => Some(format!("[no checkpoint taken: {m}]")),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_file_tool_guarded(
    root: &WorkspaceRoot,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
    fp: &FilePolicy,
    state: &Mutex<SessionFiles>,
) -> Output {
    let result = guarded(
        root, session, tool, args, max_output, stop, grants, fp, state,
    );
    let (ok, content, truncated) = match result {
        Ok((c, t)) => (true, c, t),
        Err(m) => (false, m, false),
    };
    let (content, cut) = clamp(content, max_output);
    Output {
        ok,
        content,
        truncated: truncated || cut,
    }
}

#[allow(clippy::too_many_arguments)]
fn guarded(
    root: &WorkspaceRoot,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
    fp: &FilePolicy,
    state: &Mutex<SessionFiles>,
) -> Result<(String, bool), String> {
    match tool {
        "read_file" => {
            let a: ReadArgs = parse(args.clone())?;
            let out = run(root, session, tool, args, max_output, stop, grants)?;
            if !a.shows_text() {
                return Ok(out);
            }
            // Lu : son état est celui d'après la lecture (une page partielle compte aussi).
            if let Ok((ws, rel, vp)) = root.target_in(session, &a.path, grants) {
                if let (Ok(Some(st)), Ok(key)) = (ws.stamp(&rel), state_key(&vp, &rel)) {
                    lock_s(state).remember(key, st);
                }
            }
            Ok(out)
        }
        "write_file" => {
            let a: WriteArgs = parse(args)?;
            guarded_write(root, session, &a, stop, grants, fp, state)
        }
        "patch_file" => {
            let a: PatchArgs = parse(args)?;
            if a.mode.as_deref() == Some("patch") && a.patch.is_none() {
                return Err("invalid arguments: mode `patch` needs `patch`".to_string());
            }
            match a.patch {
                Some(text) => {
                    if !fp.multi_patch {
                        return Err(
                            "multi-file patches are disabled (tools.files.multi_patch)".to_string()
                        );
                    }
                    if a.path.is_some() || a.old_string.is_some() || a.new_string.is_some() {
                        return Err(
                            "invalid arguments: give either `patch` or `path`, `old_string` and \
                             `new_string`"
                                .to_string(),
                        );
                    }
                    guarded_multi_patch(root, session, &text, stop, grants, fp, state)
                }
                None => {
                    let (Some(path), Some(old), Some(new)) = (a.path, a.old_string, a.new_string)
                    else {
                        return Err(
                            "invalid arguments: give `path`, `old_string` and `new_string`, or \
                             `patch`"
                                .to_string(),
                        );
                    };
                    guarded_patch(
                        root,
                        session,
                        &path,
                        (&old, &new, a.replace_all == Some(true)),
                        stop,
                        grants,
                        fp,
                        state,
                    )
                }
            }
        }
        "checkpoint" => {
            let a: CheckpointArgs = parse(args)?;
            guarded_checkpoint(root, session, &a, stop, grants, fp, state)
        }
        _ => run(root, session, tool, args, max_output, stop, grants),
    }
}

fn note_lines(notes: &[String]) -> String {
    if notes.is_empty() {
        String::new()
    } else {
        format!("\n{}", notes.join("\n"))
    }
}

fn guarded_write(
    root: &WorkspaceRoot,
    session: &str,
    a: &WriteArgs,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
    fp: &FilePolicy,
    state: &Mutex<SessionFiles>,
) -> Result<(String, bool), String> {
    let (ws, rel, vp) = root
        .target_in(session, &a.path, grants)
        .map_err(|e| describe(&e))?;
    check_reserved(&vp, &rel)?;
    if fp.refuse_binary && a.content.as_bytes().contains(&0) {
        return Err(
            "refused: the content has NUL bytes (binary data); write_file writes text".to_string(),
        );
    }
    let key = state_key(&vp, &rel)?;
    let mut sf = lock_s(state);
    let existing = ws.stamp(&rel).map_err(|e| describe(&e))?;
    if let (Some(cur), true) = (existing, fp.read_before_write) {
        check_fresh(&sf, &key, cur, &a.path)?;
    }
    let mut notes = Vec::new();
    if let Some(lim) = fp.checkpoints {
        let old = match existing {
            Some(_) => ws
                .read_whole(&rel, checkpoint::CP_FILE_MAX)
                .ok()
                .map(|(d, _)| d),
            None => None,
        };
        if existing.is_some() && old.is_none() {
            notes.push("[no checkpoint taken: the previous version is too large]".to_string());
        } else if let Some(n) = snapshot_before(
            root,
            session,
            &mut sf,
            lim,
            &key,
            old.as_deref(),
            "write_file",
            stop,
        ) {
            notes.push(n);
        }
    }
    ws.write_atomic(&rel, a.content.as_bytes(), stop)
        .map_err(|e| describe(&e))?;
    if let Ok(Some(st)) = ws.stamp(&rel) {
        sf.remember(key, st);
    }
    if fp.syntax_check {
        notes.extend(edit::json_note(&a.path, a.content.as_bytes()));
    }
    Ok((
        format!(
            "wrote {} bytes to {}{}",
            a.content.len(),
            escape(&a.path),
            note_lines(&notes)
        ),
        false,
    ))
}

#[allow(clippy::too_many_arguments)]
fn guarded_patch(
    root: &WorkspaceRoot,
    session: &str,
    path: &str,
    (old, new, replace_all): (&str, &str, bool),
    stop: &Stop,
    grants: Option<&[RootGrant]>,
    fp: &FilePolicy,
    state: &Mutex<SessionFiles>,
) -> Result<(String, bool), String> {
    let (ws, rel, vp) = root
        .target_in(session, path, grants)
        .map_err(|e| describe(&e))?;
    check_reserved(&vp, &rel)?;
    if old.is_empty() {
        return Err("invalid arguments: old_string must not be empty".to_string());
    }
    let key = state_key(&vp, &rel)?;
    let mut sf = lock_s(state);
    let (data, stamp) = ws
        .read_whole(&rel, PATCH_FILE_MAX)
        .map_err(|e| describe(&e))?;
    if fp.refuse_binary && edit::looks_binary(&data) {
        return Err("refused: this is a binary file; patch_file edits text".to_string());
    }
    if fp.read_before_write {
        check_fresh(&sf, &key, stamp, path)?;
    }
    let text = String::from_utf8(data.clone())
        .map_err(|_| "refused: the file is not valid UTF-8 text".to_string())?;
    let edited = edit::replace(&text, old, new, replace_all, fp)?;
    let how = edited.how();
    let (out, count) = (edited.text, edited.count);
    let mut notes = Vec::new();
    if let Some(lim) = fp.checkpoints {
        if let Some(n) = snapshot_before(
            root,
            session,
            &mut sf,
            lim,
            &key,
            Some(&data),
            "patch_file",
            stop,
        ) {
            notes.push(n);
        }
    }
    ws.write_atomic(&rel, out.as_bytes(), stop)
        .map_err(|e| describe(&e))?;
    if let Ok(Some(st)) = ws.stamp(&rel) {
        sf.remember(key, st);
    }
    if fp.syntax_check {
        notes.extend(edit::json_note(path, out.as_bytes()));
    }
    // The change, as upstream returns it: a unified diff (bounded by `unified_diff`).
    if let Ok(d) = edit::unified_diff(path, &text, &out) {
        if !d.trim().is_empty() {
            notes.push(d);
        }
    }
    let plural = if count == 1 { "" } else { "s" };
    Ok((
        format!(
            "patched {}: {count} replacement{plural}{how}{}",
            escape(path),
            note_lines(&notes)
        ),
        false,
    ))
}

/// Un fichier du patch : où il est, ce qu'il contenait.
struct Target {
    ws: Workspace,
    rel: String,
    key: String,
    shown: String,
    original: Option<Vec<u8>>,
    stamp: Option<FileStamp>,
}

fn guarded_multi_patch(
    root: &WorkspaceRoot,
    session: &str,
    text: &str,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
    fp: &FilePolicy,
    state: &Mutex<SessionFiles>,
) -> Result<(String, bool), String> {
    let ops = edit::parse_patch(text)?;
    let mut sf = lock_s(state);
    // Chaque chemin est confiné et lu UNE fois ; la simulation n'écrit rien.
    let mut targets: HashMap<String, Target> = HashMap::new();
    let mut load_err: Vec<String> = Vec::new();
    let load = |p: &str, targets: &mut HashMap<String, Target>| -> Result<(), String> {
        let k = edit::path_key(p);
        if targets.contains_key(&k) {
            return Ok(());
        }
        let (ws, rel, vp) = root
            .target_in(session, p, grants)
            .map_err(|e| describe(&e))?;
        check_reserved(&vp, &rel)?;
        if ws.is_read_only() {
            return Err(describe(&FsError::ReadOnly));
        }
        let key = state_key(&vp, &rel)?;
        let (original, stamp) = match ws.read_whole(&rel, PATCH_FILE_MAX) {
            Ok((d, st)) => (Some(d), Some(st)),
            Err(FsError::NotFound) => (None, None),
            Err(e) => return Err(describe(&e)),
        };
        targets.insert(
            k,
            Target {
                ws,
                rel,
                key,
                shown: p.to_string(),
                original,
                stamp,
            },
        );
        Ok(())
    };
    for op in &ops {
        for p in std::iter::once(&op.path).chain(op.new_path.as_ref()) {
            if let Err(e) = load(p, &mut targets) {
                load_err.push(format!("{}: {e}", escape(p)));
            }
        }
    }
    if !load_err.is_empty() {
        return Err(format!(
            "Patch refused (no files were modified):\n  - {}",
            load_err.join("\n  - ")
        ));
    }
    let planned = edit::plan_patch(&ops, fp.fuzzy_patch, |p| {
        let t = targets
            .get(&edit::path_key(p))
            .ok_or_else(|| "internal error".to_string())?;
        match &t.original {
            None => Ok(None),
            Some(d) => {
                if fp.refuse_binary && edit::looks_binary(d) {
                    return Err("this is a binary file; patches edit text".to_string());
                }
                String::from_utf8(d.clone())
                    .map(Some)
                    .map_err(|_| "the file is not valid UTF-8 text".to_string())
            }
        }
    })
    .map_err(|errs| {
        format!(
            "Patch validation failed (no files were modified):\n  - {}",
            errs.iter()
                .map(|e| escape(e))
                .collect::<Vec<_>>()
                .join("\n  - ")
        )
    })?;

    // Dernières vérifications, toujours avant la première écriture.
    for (k, new) in &planned {
        let t = &targets[k];
        if let (Some(st), true) = (t.stamp, fp.read_before_write) {
            check_fresh(&sf, &t.key, st, &t.shown)?;
        }
        if let Some(n) = new {
            if fp.refuse_binary && n.as_bytes().contains(&0) {
                return Err(format!(
                    "refused: the new content of {} has NUL bytes (binary data); nothing was \
                     modified",
                    escape(&t.shown)
                ));
            }
        }
    }
    let mut notes: Vec<String> = Vec::new();
    if let Some(lim) = fp.checkpoints {
        for (k, _) in &planned {
            let t = &targets[k];
            if let Some(n) = snapshot_before(
                root,
                session,
                &mut sf,
                lim,
                &t.key,
                t.original.as_deref(),
                "patch_file",
                stop,
            ) {
                notes.push(n);
            }
        }
    }
    // Écriture, avec retour arrière complet si l'une échoue : tout ou rien.
    let mut done: Vec<&String> = Vec::new();
    let mut failure: Option<String> = None;
    for (k, new) in &planned {
        let t = &targets[k];
        let r = match new {
            Some(n) => t.ws.write_atomic(&t.rel, n.as_bytes(), stop),
            None => t.ws.remove_file(&t.rel, stop),
        };
        match r {
            Ok(()) => done.push(k),
            Err(e) => {
                failure = Some(format!("{}: {}", escape(&t.shown), describe(&e)));
                break;
            }
        }
    }
    if let Some(why) = failure {
        let mut stuck = Vec::new();
        for k in done.iter().rev() {
            let t = &targets[*k];
            let back = match &t.original {
                Some(d) => t.ws.write_atomic(&t.rel, d, &Stop::none()),
                None => t.ws.remove_file(&t.rel, &Stop::none()),
            };
            if back.is_err() {
                stuck.push(escape(&t.shown));
            }
        }
        return Err(if stuck.is_empty() {
            format!("Patch failed while writing ({why}); every change was rolled back")
        } else {
            format!(
                "Patch failed while writing ({why}); rolling back failed for: {} (check these \
                 files)",
                stuck.join(", ")
            )
        });
    }
    let mut lines = Vec::new();
    for (k, new) in &planned {
        let t = &targets[k];
        match (new, &t.original) {
            (Some(n), Some(_)) => {
                lines.push(format!("modified {}", escape(&t.shown)));
                if fp.syntax_check {
                    notes.extend(edit::json_note(&t.shown, n.as_bytes()));
                }
            }
            (Some(n), None) => {
                lines.push(format!("created {}", escape(&t.shown)));
                if fp.syntax_check {
                    notes.extend(edit::json_note(&t.shown, n.as_bytes()));
                }
            }
            (None, _) => lines.push(format!("deleted {}", escape(&t.shown))),
        }
        match new {
            Some(_) => {
                if let Ok(Some(st)) = t.ws.stamp(&t.rel) {
                    sf.remember(t.key.clone(), st);
                }
            }
            None => sf.forget(&t.key),
        }
    }
    Ok((
        format!(
            "patch applied to {} file(s):\n{}{}",
            planned.len(),
            lines.join("\n"),
            note_lines(&notes)
        ),
        false,
    ))
}

fn guarded_checkpoint(
    root: &WorkspaceRoot,
    session: &str,
    a: &CheckpointArgs,
    stop: &Stop,
    grants: Option<&[RootGrant]>,
    fp: &FilePolicy,
    state: &Mutex<SessionFiles>,
) -> Result<(String, bool), String> {
    let Some(lim) = fp.checkpoints else {
        return Err("checkpoints are disabled (tools.checkpoints.enabled)".to_string());
    };
    let sw = root.workspace(session).map_err(|e| describe(&e))?;
    let mut sf = lock_s(state);
    if sf.cp.is_none() {
        sf.cp = Some(Store::load(&sw));
    }
    let need_id = || {
        a.id.as_deref()
            .filter(|i| !i.trim().is_empty())
            .ok_or_else(|| "invalid arguments: `id` is required".to_string())
    };
    match a.action.as_str() {
        "list" => Ok((
            sf.cp.as_ref().map(Store::list_text).unwrap_or_default(),
            false,
        )),
        "diff" | "restore" => {
            let id = need_id()?;
            let entry = sf
                .cp
                .as_ref()
                .and_then(|s| s.get(id))
                .cloned()
                .ok_or_else(|| format!("no checkpoint `{}`", escape(id)))?;
            // Le chemin vient de l'index, confiné comme tout chemin d'outil.
            let (ws, rel, vp) = root
                .target_in(session, &entry.key, grants)
                .map_err(|e| describe(&e))?;
            check_reserved(&vp, &rel)?;
            let key = state_key(&vp, &rel)?;
            let snap = sf
                .cp
                .as_ref()
                .ok_or("internal error")?
                .read(&sw, &entry.id)?;
            let current = match ws.read_whole(&rel, PATCH_FILE_MAX) {
                Ok((d, st)) => Some((d, st)),
                Err(FsError::NotFound) => None,
                Err(e) => return Err(describe(&e)),
            };
            if a.action == "diff" {
                let cur = current
                    .as_ref()
                    .map(|(d, _)| d.as_slice())
                    .unwrap_or_default();
                let d = edit::unified_diff(
                    &entry.key,
                    &String::from_utf8_lossy(&snap),
                    &String::from_utf8_lossy(cur),
                )?;
                if let Some((_, st)) = current {
                    // Avoir vu l'état courant vaut lecture.
                    sf.remember(key, st);
                }
                return Ok((d, false));
            }
            // restore : le chemin donné doit être celui de l'instantané (celui de la carte).
            let given = a
                .path
                .as_deref()
                .ok_or("invalid arguments: `path` is required to restore (the file's path)")?;
            if edit::path_key(given) != entry.key {
                return Err(format!(
                    "the path does not match checkpoint {}: it is for `{}`",
                    escape(&entry.id),
                    escape(&entry.key)
                ));
            }
            if let (Some((_, st)), true) = (&current, fp.read_before_write) {
                check_fresh(&sf, &key, *st, given)?;
            }
            // Restaurer est annulable : l'état actuel est gardé d'abord.
            let mut notes = Vec::new();
            if let Some(n) = snapshot_before(
                root,
                session,
                &mut sf,
                lim,
                &key,
                current.as_ref().map(|(d, _)| d.as_slice()),
                "restore",
                stop,
            ) {
                notes.push(n);
            }
            if entry.existed {
                ws.write_atomic(&rel, &snap, stop)
                    .map_err(|e| describe(&e))?;
                if let Ok(Some(st)) = ws.stamp(&rel) {
                    sf.remember(key, st);
                }
                Ok((
                    format!(
                        "restored {} from checkpoint {}{}",
                        escape(given),
                        escape(&entry.id),
                        note_lines(&notes)
                    ),
                    false,
                ))
            } else {
                match ws.remove_file(&rel, stop) {
                    Ok(()) | Err(FsError::NotFound) => {}
                    Err(e) => return Err(describe(&e)),
                }
                sf.forget(&key);
                Ok((
                    format!(
                        "removed {} (it did not exist at checkpoint {}){}",
                        escape(given),
                        escape(&entry.id),
                        note_lines(&notes)
                    ),
                    false,
                ))
            }
        }
        other => Err(format!(
            "invalid arguments: unknown action `{}` (list, diff, restore)",
            escape(other)
        )),
    }
}
