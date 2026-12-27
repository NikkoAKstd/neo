//! Listing and searching a project folder from the disk: `.gitignore` is honoured, `.git` and the files that
//! hold credentials are left out. The output has the form of the daemon's (see `HitPage`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ignore::overrides::{Override, OverrideBuilder};
use ignore::WalkBuilder;
use neo_core::sensitive;
use regex::{Regex, RegexBuilder};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::daemon::files::{escape_pub as escape, HitPage, LIST_MAX};
use crate::daemon::library;
use crate::daemon::workspace::glob_matches;

/// Files a search opens, bytes of a file it reads, characters of a line it shows.
const FILES_MAX: usize = 50_000;
const FILE_BYTES_MAX: u64 = 2 * 1024 * 1024;
const LINE_MAX: usize = 400;
const HITS_MAX: usize = 5_000;
const PATTERN_MAX: usize = 1024;

/// What the walk of `folder` shows of a project.
fn walk(folder: &Path) -> WalkBuilder {
    let mut w = WalkBuilder::new(folder);
    w.hidden(false)
        .follow_links(false)
        .filter_entry(|e| e.file_name() != ".git")
        .sort_by_file_path(Path::cmp);
    w
}

/// `path` in the project, `/` between components.
fn in_project(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// The files of `under`, a path of the project folder `root`, for the code index.
pub(super) struct Sources {
    pub(super) root: PathBuf,
    pub(super) under: PathBuf,
}

impl crate::intel::Sources for Sources {
    fn walk(&self, visit: &mut crate::intel::Visit<'_>) -> Result<bool, String> {
        let mut builder = walk(&self.under);
        builder.filter_entry(|e| {
            let dir = e.file_type().is_some_and(|t| t.is_dir());
            let name = e.file_name();
            // Folders of other people's code, and of what cargo built.
            !(name == ".git"
                || name == "node_modules"
                || (dir && e.depth() > 0 && e.path().join("CACHEDIR.TAG").is_file()))
        });
        let mut entries = 0;
        for e in builder.build().flatten() {
            entries += 1;
            if entries > FILES_MAX {
                return Ok(true);
            }
            if !e.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let rel = in_project(&self.root, e.path());
            if sensitive::is_sensitive_path(&rel) {
                continue;
            }
            let Ok(meta) = e.metadata() else {
                continue;
            };
            let stamp = crate::intel::Stamp {
                modified_ns: meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos()),
                size: meta.len(),
            };
            visit(&rel, stamp, &mut || std::fs::read(e.path()).ok());
        }
        Ok(false)
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let full = self.root.join(path);
        // Still a plain file of the folder, not a link put there since the walk.
        let meta = std::fs::symlink_metadata(&full).ok()?;
        (meta.is_file() && meta.len() <= crate::intel::index::FILE_BYTES_MAX)
            .then(|| std::fs::read(full).ok())
            .flatten()
    }
}

/// Names next to a missing file that look like it; at most 5.
pub(super) fn similar(path: &Path) -> Vec<String> {
    let Some(want) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()) else {
        return Vec::new();
    };
    let read = path.parent().and_then(|d| std::fs::read_dir(d).ok());
    read.into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            let low = n.to_lowercase();
            (low.contains(&want) || want.contains(&low)) && !sensitive::is_sensitive_path(n)
        })
        .take(5)
        .collect()
}

/// `folder`, which is `rel` in the project, `depth` levels down.
pub(super) fn list(folder: &Path, rel: &str, depth: usize) -> Result<(String, bool), String> {
    if !folder.exists() {
        return Err("no such directory".into());
    }
    if !folder.is_dir() {
        return Err("this is a file, not a directory".into());
    }
    let mut lines = Vec::new();
    let mut more = false;
    for e in walk(folder)
        .max_depth(Some(depth))
        .build()
        .flatten()
        .skip(1)
    {
        if lines.len() >= LIST_MAX {
            more = true;
            break;
        }
        let under = in_project(folder, e.path());
        let name = if rel.is_empty() {
            under
        } else {
            format!("{rel}/{under}")
        };
        if sensitive::is_sensitive_path(&name) {
            continue;
        }
        let name = escape(&name);
        lines.push(match e.file_type() {
            Some(t) if t.is_dir() => format!("{name}/"),
            Some(t) if t.is_symlink() => format!("{name} (symlink)"),
            _ => format!("{name} ({} bytes)", e.metadata().map_or(0, |m| m.len())),
        });
    }
    if lines.is_empty() {
        lines.push("(empty)".into());
    }
    if more {
        lines.push(format!("[listing truncated at {LIST_MAX} entries]"));
    }
    Ok((lines.join("\n"), more))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Files by name.
    Names,
    Lines,
    FilesWithMatch,
    Count,
}

/// The arguments of `search_files`.
pub(super) struct Query {
    pattern: String,
    glob: Option<String>,
    mode: Mode,
    literal: bool,
    ignore_case: bool,
    newest_first: bool,
    context: usize,
    limit: usize,
    offset: usize,
}

impl Query {
    pub(super) fn read(args: &Value) -> Result<Query, String> {
        let pattern = args["pattern"].as_str().unwrap_or("").to_owned();
        if pattern.is_empty() || pattern.len() > PATTERN_MAX {
            return Err(format!("pattern must be 1 to {PATTERN_MAX} bytes"));
        }
        let files = match args["target"].as_str() {
            None | Some("content") => false,
            Some("files") => true,
            Some(_) => {
                return Err(
                    "invalid arguments: `target` must be content, files or documents".into(),
                )
            }
        };
        let mode = match (files, args["output_mode"].as_str()) {
            (true, _) => Mode::Names,
            (false, None | Some("content")) => Mode::Lines,
            (false, Some("files_only")) => Mode::FilesWithMatch,
            (false, Some("count")) => Mode::Count,
            _ => {
                return Err(
                    "invalid arguments: `output_mode` must be content, files_only or count".into(),
                )
            }
        };
        let n = |k: &str, or: u64| args[k].as_u64().unwrap_or(or) as usize;
        Ok(Query {
            glob: if files {
                Some(pattern.clone())
            } else {
                args["file_glob"].as_str().map(str::to_owned)
            },
            pattern,
            mode,
            literal: args["literal"].as_bool().unwrap_or(false),
            ignore_case: args["ignore_case"].as_bool().unwrap_or(false),
            newest_first: args["order"].as_str() == Some("modified"),
            context: n("context", 0).min(10),
            limit: n("limit", 50).clamp(1, 200),
            offset: n("offset", 0),
        })
    }

    /// The expression, and a note when it had to be taken as plain text.
    fn regex(&self) -> Result<(Regex, Option<String>), String> {
        let build = |p: &str| {
            RegexBuilder::new(p)
                .case_insensitive(self.ignore_case)
                .size_limit(4 << 20)
                .build()
        };
        let plain = regex::escape(&self.pattern);
        if !self.literal {
            if let Ok(r) = build(&self.pattern) {
                return Ok((r, None));
            }
        }
        let note = (!self.literal).then(|| {
            format!(
                "[invalid regular expression; searched `{}` as a literal text instead]",
                escape(&self.pattern)
            )
        });
        build(&plain).map(|r| (r, note)).map_err(|e| e.to_string())
    }
}

fn globs(root: &Path, q: &Query) -> Result<Override, String> {
    let mut b = OverrideBuilder::new(root);
    b.case_insensitive(q.ignore_case)
        .map_err(|e| e.to_string())?;
    if let Some(g) = &q.glob {
        // A leading `!` would turn the choice into an exclusion.
        b.add(g.trim_start_matches('!'))
            .map_err(|_| "invalid glob pattern".to_owned())?;
    }
    b.build().map_err(|e| e.to_string())
}

fn cut(line: &str) -> String {
    let line = escape(line.trim_end_matches('\r'));
    match line.char_indices().nth(LINE_MAX) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line,
    }
}

/// Searches `from` (a folder or a file of `root`).
pub(super) fn search(
    root: &Path,
    from: &Path,
    q: &Query,
    max_output: usize,
    cancel: &CancellationToken,
) -> Result<(String, bool), String> {
    if !from.exists() {
        return Err("no such file or directory".into());
    }
    let (regex, note) = match q.mode {
        Mode::Names => (None, None),
        _ => {
            let (r, note) = q.regex()?;
            (Some(r), note)
        }
    };
    let globs = globs(root, q)?;
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    let mut truncated = false;
    for e in walk(from).build().flatten() {
        if cancel.is_cancelled() {
            return Err("the call was cancelled".into());
        }
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let name = in_project(root, e.path());
        if sensitive::is_sensitive_path(&name)
            || (q.glob.is_some() && !globs.matched(e.path(), false).is_whitelist())
        {
            continue;
        }
        if files.len() >= FILES_MAX {
            truncated = true;
            break;
        }
        files.push((e.into_path(), name));
    }
    if q.newest_first {
        files.sort_by_cached_key(|(p, _)| {
            let time = std::fs::metadata(p).and_then(|m| m.modified());
            std::cmp::Reverse(time.unwrap_or(SystemTime::UNIX_EPOCH))
        });
    }
    let mut hits: Vec<Found> = Vec::new();
    let mut skipped = 0;
    for (path, name) in &files {
        if cancel.is_cancelled() {
            return Err("the call was cancelled".into());
        }
        if hits.len() >= HITS_MAX {
            truncated = true;
            break;
        }
        let Some(regex) = &regex else {
            hits.push(Found::Row(escape(name)));
            continue;
        };
        let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= FILE_BYTES_MAX);
        let data = small.then(|| std::fs::read(path).ok()).flatten();
        let Some(data) = data.filter(|d| !crate::daemon::edit::looks_binary(d)) else {
            skipped += 1;
            continue;
        };
        in_text(
            &escape(name),
            &String::from_utf8_lossy(&data),
            regex,
            q,
            &mut hits,
        );
    }
    Ok(shown(&hits, q, note, truncated, skipped, max_output))
}

/// Target `documents`: the passages that answer, best first.
pub(super) fn documents(
    root: &Path,
    from: &Path,
    args: &Value,
    max_output: usize,
    cancel: &CancellationToken,
) -> Result<(String, bool), String> {
    if !from.exists() {
        return Err("no such file or directory".into());
    }
    let glob = args["file_glob"].as_str();
    let mut sources = Vec::new();
    let mut more_files = false;
    for e in walk(from).build().flatten() {
        if cancel.is_cancelled() {
            return Err("the call was cancelled".into());
        }
        let name = in_project(root, e.path());
        let under = in_project(from, e.path());
        if !e.file_type().is_some_and(|t| t.is_file())
            || sensitive::is_sensitive_path(&name)
            || !glob_matches(library::GLOB, &name)
            || !glob.is_none_or(|g| glob_matches(g, &name))
            || !(e.path() == from || library::wanted(&under))
        {
            continue;
        }
        if sources.len() >= library::DOCUMENTS_MAX {
            more_files = true;
            break;
        }
        let Ok(meta) = e.metadata() else { continue };
        let path = e.into_path();
        sources.push(library::Source {
            name: escape(&name),
            key: format!(
                "{}\0{}\0{:?}",
                path.display(),
                meta.len(),
                meta.modified().ok()
            ),
            read: Box::new(move || {
                if meta.len() > library::BYTES_MAX {
                    return Err("too large".into());
                }
                std::fs::read(&path).map_err(|e| e.to_string())
            }),
        });
    }
    let n = |k: &str| args[k].as_u64().map(|n| n as usize);
    let (mut out, more) = library::search(
        args["pattern"].as_str().unwrap_or(""),
        &sources,
        n("limit"),
        n("offset").unwrap_or(0),
        max_output,
        &[],
        &|| cancel.is_cancelled(),
    )?;
    if more_files {
        out.push_str(&format!(
            "\n[only the first {} documents were searched: give a `path`]",
            sources.len()
        ));
    }
    Ok((out, more))
}

/// A hit, before it is laid out.
enum Found {
    Row(String),
    Line {
        file: Arc<str>,
        n: u64,
        text: String,
        context: bool,
    },
}

/// The hits of one file.
fn in_text(name: &str, text: &str, regex: &Regex, q: &Query, hits: &mut Vec<Found>) {
    let lines: Vec<&str> = text.lines().collect();
    let found: Vec<usize> = (0..lines.len())
        .filter(|i| regex.is_match(lines[*i]))
        .collect();
    if found.is_empty() {
        return;
    }
    match q.mode {
        Mode::Names | Mode::FilesWithMatch => hits.push(Found::Row(name.to_owned())),
        Mode::Count => hits.push(Found::Row(format!("{name}: {}", found.len()))),
        Mode::Lines => {
            let name: Arc<str> = name.into();
            let mut next = 0;
            for i in &found {
                let from = i.saturating_sub(q.context).max(next);
                let to = (i + q.context + 1).min(lines.len());
                for (n, line) in lines.iter().enumerate().take(to).skip(from) {
                    hits.push(Found::Line {
                        file: name.clone(),
                        n: n as u64 + 1,
                        text: cut(line),
                        context: found.binary_search(&n).is_err(),
                    });
                }
                next = next.max(to);
            }
        }
    }
}

/// The page asked for, and what it leaves out.
fn shown(
    hits: &[Found],
    q: &Query,
    note: Option<String>,
    truncated: bool,
    skipped: usize,
    max_output: usize,
) -> (String, bool) {
    let mut out: Vec<String> = note.into_iter().collect();
    let mut more = false;
    let mut page = HitPage::new(max_output);
    for h in hits.iter().skip(q.offset).take(q.limit) {
        let kept = match h {
            Found::Row(r) => page.row(r.clone()),
            Found::Line {
                file,
                n,
                text,
                context,
            } => page.line(file, *n, text, *context),
        };
        if !kept {
            break;
        }
    }
    let end = q.offset + page.hits;
    if page.rows.is_empty() {
        out.push("no matches".into());
    } else if end < hits.len() {
        more = true;
    }
    out.extend(page.rows);
    if more {
        out.push(format!(
            "[{} more results; continue with offset={end}]",
            hits.len() - end
        ));
    }
    if truncated {
        out.push("[results truncated]".into());
    }
    if skipped > 0 {
        out.push(format!("[{skipped} files skipped: too big or binary]"));
    }
    (out.join("\n"), truncated)
}
