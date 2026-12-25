//! What the line of the REPL can carry besides words: `@file` puts a file in the message, `!command` runs a
//! command whose output goes with the next message, and an image dropped on the terminal is attached.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};

use crate::render::{put, Sink};
use crate::term::Terminal;
use crate::ui::Style;
use crate::util::truncate;

/// Characters of one file, and of all that goes with one message.
const FILE_MAX: usize = 100_000;
const ALL_MAX: usize = 300_000;
/// Characters kept of the output of a command: its start and, above all, its end.
const OUTPUT_MAX: usize = 30_000;
const DIR_MAX: usize = 300;
const IMAGES_MAX: usize = 8;

/// Where a line is typed: the terminal of a conversation held here, or on a server.
pub struct Here<'a> {
    pub term: &'a dyn Terminal,
    pub err: &'a Sink,
    pub quiet: bool,
    pub st: Style,
    /// Variables that `!command` does not get: the keys neo works with, which `!env` would tell the model.
    pub hidden: Vec<String>,
}

impl Here<'_> {
    fn say(&self, text: &str) {
        if !self.quiet {
            put(self.err, &format!("{text}\n"));
        }
    }
}

/// Where the images of a message go.
#[async_trait::async_trait]
pub trait Images: Send + Sync {
    /// Keeps the image and gives the line that names it to the agent, or why it cannot.
    async fn keep(&self, name: &str, data: Vec<u8>) -> Result<String, String>;
}

/// A file named in a line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ref {
    /// As it was typed, to name it in a note.
    typed: String,
    path: PathBuf,
    /// `@file:10-20`, from 1, both included.
    lines: Option<(usize, usize)>,
}

fn image_name(p: &Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    ["png", "jpg", "jpeg", "gif", "webp"].contains(&ext.to_ascii_lowercase().as_str())
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn resolve(name: &str, dir: &Path) -> PathBuf {
    match (name.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => dir.join(name),
    }
}

/// One word from the start of `s`, read as a shell does (quotes, `\ `): the word and the bytes it took.
fn shell_word(s: &str) -> (String, usize) {
    let mut out = String::new();
    let mut quote = None;
    let mut it = s.char_indices();
    while let Some((i, c)) = it.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => out.push(c),
            (None, '"' | '\'') => quote = Some(c),
            (None, '\\') => out.extend(it.next().map(|(_, c)| c)),
            (None, c) if c.is_whitespace() => return (out, i),
            (None, c) => out.push(c),
        }
    }
    (out, s.len())
}

/// `name`, or `name:10` and `name:10-20` when there is no file of that whole name.
fn with_lines(name: &str, dir: &Path) -> Option<(PathBuf, Option<(usize, usize)>)> {
    let whole = resolve(name, dir);
    if !name.is_empty() && whole.exists() {
        return Some((whole, None));
    }
    let (file, lines) = name.rsplit_once(':')?;
    let (from, to) = lines.split_once('-').unwrap_or((lines, lines));
    let (from, to) = (from.parse().ok()?, to.parse().ok()?);
    let path = resolve(file, dir);
    (from >= 1 && to >= from && path.is_file()).then_some((path, Some((from, to))))
}

/// The files that `line` names: `@path`, `@"a path"`, and the absolute path of an image (what a terminal types when
/// one is dropped on it). A name that is not a file stays a word.
fn refs(line: &str, dir: &Path) -> Vec<Ref> {
    let mut out: Vec<Ref> = Vec::new();
    let mut add = |r: Ref| {
        if !out.iter().any(|o| o.path == r.path && o.lines == r.lines) {
            out.push(r);
        }
    };
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        let Some(first) = rest.chars().next() else {
            break;
        };
        if first.is_whitespace() {
            at += first.len_utf8();
            continue;
        }
        let plain = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let mut took = plain;
        if let Some(name) = rest.strip_prefix('@') {
            if let Some(quoted) = name.strip_prefix('"') {
                let inside = &quoted[..quoted.find('"').unwrap_or(quoted.len())];
                if let Some((path, lines)) = with_lines(inside, dir) {
                    // The `@` and the two quotes; the last one may be missing.
                    took = (inside.len() + 3).min(rest.len());
                    let typed = inside.to_owned();
                    add(Ref { typed, path, lines });
                }
            } else {
                // `see @a.rs, then…`: the punctuation is of the sentence, unless the file has it.
                let word = &name[..plain - 1];
                let bare = word.trim_end_matches([',', '.', ';', ':', '!', '?', ')', '"', '\'']);
                let found = [word, bare].into_iter().find_map(|w| {
                    let (path, lines) = with_lines(w, dir)?;
                    let typed = w.to_owned();
                    Some(Ref { typed, path, lines })
                });
                found.into_iter().for_each(&mut add);
            }
        } else if rest.starts_with(['/', '~', '\'', '"']) || rest.starts_with("file://") {
            let (word, n) = shell_word(rest);
            let name = word.strip_prefix("file://").unwrap_or(&word);
            let path = resolve(name, dir);
            if name.starts_with(['/', '~']) && image_name(&path) && path.is_file() {
                took = n;
                add(Ref {
                    typed: name.to_owned(),
                    path,
                    lines: None,
                });
            }
        }
        at += took.max(1);
    }
    out
}

/// An image dropped on the terminal starts with `/`, like a command.
pub fn is_command(line: &str) -> bool {
    line.starts_with('/') && {
        let (word, _) = shell_word(line);
        !(image_name(Path::new(&word)) && Path::new(&word).is_file())
    }
}

/// Why a file is not to be sent to a model: it holds credentials.
fn secret(path: &Path) -> Option<&'static str> {
    let real = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let name = real.to_string_lossy().into_owned();
    neo_core::sensitive::reason_of_path(name.trim_start_matches('/')).map(|r| r.as_str())
}

fn listing(dir: &Path) -> String {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let slash = if e.path().is_dir() { "/" } else { "" };
            format!("{}{slash}", e.file_name().to_string_lossy())
        })
        .collect();
    names.sort();
    let more = names.len().saturating_sub(DIR_MAX);
    names.truncate(DIR_MAX);
    if more > 0 {
        names.push(format!("… and {more} more"));
    }
    names.join("\n")
}

/// What `path` puts in the message, and how to say it to the person.
fn block(r: &Ref) -> Result<(String, String), String> {
    let name = &r.typed;
    if let Some(why) = secret(&r.path) {
        return Err(format!(
            "{name} is not attached: it may hold secrets ({why})"
        ));
    }
    if r.path.is_dir() {
        let list = listing(&r.path);
        let n = list.lines().count();
        return Ok((format!("[folder: {name}]\n{list}"), format!("{n} entries")));
    }
    let size = std::fs::metadata(&r.path).map_err(|e| format!("{name}: {e}"))?;
    let by_name = |why: &str| {
        (
            format!("[file: {} ({why}, not included)]", r.path.display()),
            format!("{why}: named, not included"),
        )
    };
    if r.lines.is_none() && size.len() > 4 * FILE_MAX as u64 {
        return Ok(by_name("too large"));
    }
    let data = std::fs::read(&r.path).map_err(|e| format!("{name}: {e}"))?;
    let Ok(text) = String::from_utf8(data) else {
        return Ok(by_name("not a text"));
    };
    if text.contains('\0') {
        return Ok(by_name("not a text"));
    }
    let text = match r.lines {
        Some((from, to)) => {
            let part: Vec<&str> = text.lines().skip(from - 1).take(to - from + 1).collect();
            part.join("\n")
        }
        None => text,
    };
    if text.chars().count() > FILE_MAX {
        return Ok(by_name("too large"));
    }
    let n = text.lines().count();
    Ok((
        format!("[file: {name}]\n{}", text.trim_end()),
        format!("{n} line{}", if n == 1 { "" } else { "s" }),
    ))
}

/// The message to send for `text`, with the files that `typed` names after it.
pub async fn attach(here: &Here<'_>, images: &dyn Images, typed: &str, text: String) -> String {
    let dir = std::env::current_dir().unwrap_or_default();
    let st = here.st;
    let mut parts = vec![text];
    let (mut size, mut pictures) = (0, 0);
    for r in refs(typed, &dir) {
        let got = if image_name(&r.path) && r.path.is_file() {
            pictures += 1;
            if pictures > IMAGES_MAX {
                Err(format!("{}: at most {IMAGES_MAX} images", r.typed))
            } else {
                image(images, &r).await
            }
        } else {
            block(&r)
        };
        match got {
            Ok((part, _)) if size + part.len() > ALL_MAX => {
                here.say(&format!("  {}: too much for one message", r.typed));
            }
            Ok((part, about)) => {
                size += part.len();
                parts.push(part);
                here.say(&format!(
                    "  {} {} {}",
                    st.green("+"),
                    r.typed,
                    st.dim(&about)
                ));
            }
            Err(why) => here.say(&format!("  {} {why}", st.yellow("!"))),
        }
    }
    parts.join("\n\n")
}

async fn image(images: &dyn Images, r: &Ref) -> Result<(String, String), String> {
    let name = r.path.file_name().unwrap_or_default().to_string_lossy();
    let data = std::fs::read(&r.path).map_err(|e| format!("{}: {e}", r.typed))?;
    match images.keep(&name, data).await {
        Ok(line) => Ok((line, "image".into())),
        Err(e) => Err(format!("{} is not attached: {e}", r.typed)),
    }
}

// ------------------------------------------------------------------ !command

/// The start and the end of a long output, `lost` characters of which are already gone.
fn shorten(s: &str, lost: usize) -> String {
    let n = s.chars().count();
    if n <= OUTPUT_MAX {
        return s.to_owned();
    }
    let head: String = s.chars().take(OUTPUT_MAX / 5).collect();
    let tail: String = s.chars().skip(n - OUTPUT_MAX * 4 / 5).collect();
    let left = n - OUTPUT_MAX + lost;
    format!("{head}\n[… {left} characters left out …]\n{tail}")
}

/// A line that a program rewrites (progress bars) is worth its last state.
fn settle(s: &str) -> String {
    // Colours, cursor moves, titles of the window.
    static CODES: LazyLock<regex::Regex> = LazyLock::new(|| {
        let codes = r"\x1b(\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\)|[@-Z^_=>])";
        regex::Regex::new(codes).unwrap_or_else(|e| unreachable!("{e}"))
    });
    let s = CODES.replace_all(s, "");
    let s = s.replace("\r\n", "\n");
    let lines = s.split('\n').map(|l| l.trim_end_matches('\r'));
    lines
        .map(|l| l.rsplit('\r').next().unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn chunk(from: &mut Option<impl AsyncRead + Unpin>, buf: &mut [u8]) -> Option<usize> {
    match from {
        Some(r) => Some(r.read(buf).await.unwrap_or(0)),
        None => std::future::pending().await,
    }
}

/// What `new` completes of the text of a pipe; a character cut in two waits in `rest` for its end.
fn decode(rest: &mut Vec<u8>, new: &[u8]) -> String {
    rest.extend_from_slice(new);
    let cut = match std::str::from_utf8(rest) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => rest.len(),
    };
    let whole: Vec<u8> = rest.drain(..cut).collect();
    String::from_utf8_lossy(&whole).into_owned()
}

/// Runs `command` as the person would in this folder, shows what it writes, and gives the text that tells the
/// agent. Ctrl-C reaches the command, not neo.
pub async fn run(here: &Here<'_>, command: &str) -> String {
    let mut c = tokio::process::Command::new("/bin/sh");
    for (name, _) in std::env::vars_os() {
        if here.hidden.iter().any(|k| *k == name.to_string_lossy()) {
            c.env_remove(&name);
        }
    }
    // Piped, the input of neo holds the next messages.
    let stdin = if here.term.interactive() {
        Stdio::inherit()
    } else {
        Stdio::null()
    };
    let child = c
        .arg("-c")
        .arg(command)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            here.say(&format!("  {e}"));
            return format!("$ {command}\n[{e}]");
        }
    };
    let (mut out, mut err) = (child.stdout.take(), child.stderr.take());
    let (mut a, mut b) = (vec![0; 8192], vec![0; 8192]);
    let (mut half_a, mut half_b) = (Vec::new(), Vec::new());
    let (mut kept, mut lost) = (String::new(), 0);
    let mut status = None;
    let mut ended: Option<Instant> = None;
    let mut stops = 0;
    while out.is_some() || err.is_some() {
        let got = tokio::select! {
            Some(n) = chunk(&mut out, &mut a) => {
                if n == 0 { out = None; }
                decode(&mut half_a, &a[..n])
            }
            Some(n) = chunk(&mut err, &mut b) => {
                if n == 0 { err = None; }
                decode(&mut half_b, &b[..n])
            }
            s = child.wait(), if status.is_none() => {
                status = Some(s);
                ended = Some(Instant::now());
                String::new()
            }
            // What it left in the background keeps the pipes: it is not waited for.
            () = tokio::time::sleep(Duration::from_millis(200)), if ended.is_some() => break,
            _ = tokio::signal::ctrl_c() => {
                // The terminal sent it to the command as well; the second time, it has no choice.
                stops += 1;
                if stops > 1 { let _ = child.start_kill(); }
                String::new()
            }
        };
        if !got.is_empty() {
            put(here.err, &got);
            kept.push_str(&got);
            // The middle of a flood is lost anyway.
            if kept.len() > 16 * OUTPUT_MAX {
                let from = kept.ceil_char_boundary(4 * OUTPUT_MAX);
                let to = kept.floor_char_boundary(12 * OUTPUT_MAX);
                lost += kept[from..to].chars().count();
                kept.replace_range(from..to, "");
            }
        }
    }
    let status = match status {
        Some(s) => s,
        None => child.wait().await,
    };
    let text = shorten(settle(&kept).trim_end(), lost);
    if !kept.is_empty() && !kept.ends_with('\n') {
        put(here.err, "\n");
    }
    let end = match status.map(|s| s.code()) {
        Ok(Some(0)) => String::new(),
        Ok(Some(n)) => format!("[exit code {n}]"),
        Ok(None) => "[interrupted]".to_owned(),
        Err(e) => format!("[{e}]"),
    };
    let st = here.st;
    let about = if end.is_empty() {
        String::new()
    } else {
        format!("{end} ")
    };
    here.say(&format!(
        "  {}",
        st.dim(&format!("{about}goes with your next message"))
    ));
    let lines = [format!("$ {command}"), text, end];
    let lines: Vec<String> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    lines.join("\n")
}

/// The commands run since the last message, told to the agent after `text`.
pub fn with_outputs(text: String, outputs: &mut Vec<String>) -> String {
    if outputs.is_empty() {
        return text;
    }
    let dir = std::env::current_dir().unwrap_or_default();
    let ran = std::mem::take(outputs).join("\n\n");
    format!(
        "{text}\n\n[Commands I ran myself in {} before this message]\n{ran}",
        dir.display()
    )
}

// ---------------------------------------------------------------- completion

/// Names shown at most, files looked at at most, and for how long.
const SHOWN: usize = 40;
const LOOKED: usize = 50_000;
const LOOK_FOR: Duration = Duration::from_millis(400);

/// A file that `@word` may mean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub shown: String,
    pub typed: String,
}

fn quoted(name: &str) -> String {
    if name.contains(char::is_whitespace) {
        // A folder is not closed: its files are typed next.
        let close = if name.ends_with('/') { "" } else { "\"" };
        format!("@\"{name}{close}")
    } else {
        format!("@{name}")
    }
}

/// Completes the `@word` before the cursor: where it starts, and what it may become. With a `/`, or alone, it goes
/// folder by folder; else the name is looked for everywhere under `dir`, without what git ignores.
pub fn complete(before: &str, dir: &Path) -> Option<(usize, Vec<Named>)> {
    let start = match before.rfind("@\"") {
        Some(i) if !before[i + 2..].contains('"') => i,
        _ => before.rfind(char::is_whitespace).map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        }),
    };
    let word = before[start..].strip_prefix('@')?;
    let word = word.strip_prefix('"').unwrap_or(word);
    let names = if word.is_empty() || word.contains('/') || word == "~" {
        in_folder(word, dir)
    } else {
        anywhere(word, dir)
    };
    let mut found: Vec<Named> = names
        .into_iter()
        .map(|n| Named {
            typed: quoted(&n),
            shown: n,
        })
        .collect();
    // Several files whose names do not start like the word: what they have in common must not replace it.
    if found.len() > 1 && !found.iter().all(|n| n.typed.starts_with(&before[start..])) {
        let here = Named {
            shown: format!("{} files:", found.len()),
            typed: before[start..].to_owned(),
        };
        found.insert(0, here);
    }
    Some((start, found))
}

fn in_folder(word: &str, dir: &Path) -> Vec<String> {
    let (folder, name) = word
        .rsplit_once('/')
        .map_or(("", word), |(f, n)| (&word[..f.len() + 1], n));
    let name = if word == "~" { "" } else { name };
    let folder = if word == "~" { "~/" } else { folder };
    let lower = name.to_lowercase();
    let mut out: Vec<String> = std::fs::read_dir(resolve(folder, dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            let fits = n.to_lowercase().starts_with(&lower);
            let hidden = n.starts_with('.') && !name.starts_with('.');
            let slash = if e.path().is_dir() { "/" } else { "" };
            (fits && !hidden).then(|| format!("{folder}{n}{slash}"))
        })
        .collect();
    out.sort();
    out.truncate(SHOWN);
    out
}

fn anywhere(word: &str, dir: &Path) -> Vec<String> {
    let lower = word.to_lowercase();
    let until = Instant::now() + LOOK_FOR;
    let walk = ignore::WalkBuilder::new(dir)
        .hidden(!word.starts_with('.'))
        .require_git(false)
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    let mut out: Vec<(u8, usize, String)> = Vec::new();
    for e in walk.take(LOOKED).flatten() {
        if Instant::now() > until {
            break;
        }
        let Ok(rel) = e.path().strip_prefix(dir) else {
            continue;
        };
        let name = e.file_name().to_string_lossy().to_lowercase();
        let rank = match name.find(&lower) {
            _ if rel.as_os_str().is_empty() => continue,
            // First what a shell would complete, in this folder.
            Some(0) if e.depth() == 1 => 0,
            Some(0) => 1,
            Some(_) => 2,
            None => continue,
        };
        let slash = if e.path().is_dir() { "/" } else { "" };
        out.push((rank, e.depth(), format!("{}{slash}", rel.display())));
    }
    out.sort();
    let out = out.into_iter().map(|(.., n)| n);
    out.take(SHOWN).map(|n| truncate(&n, 400)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let put = |p: &str, t: &str| {
            let p = d.path().join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        put("src/greet.rs", "un\ndeux\ntrois\n");
        put("tests/greet_test.rs", "t\n");
        put("README.md", "# lis\n");
        put("mes notes/à lire.txt", "note\n");
        put("target/greet.o", "x");
        put(".gitignore", "target\n");
        put(".env", "K=v\n");
        put("shot.png", "x");
        d
    }

    fn typed(line: &str, dir: &Path) -> Vec<String> {
        refs(line, dir).into_iter().map(|r| r.typed).collect()
    }

    #[test]
    fn files_are_named_by_an_at_sign_and_words_stay_words() {
        let d = folder();
        let p = d.path();
        assert_eq!(
            typed("lis @README.md, puis @src/greet.rs.", p),
            ["README.md", "src/greet.rs"]
        );
        assert_eq!(
            typed("@\"mes notes/à lire.txt\" et @README.md", p),
            ["mes notes/à lire.txt", "README.md"]
        );
        assert!(typed("écris à a@README.md ou @personne, @ et @\"", p).is_empty());
        assert_eq!(typed("@README.md @README.md", p).len(), 1);
        let r = refs("@src/greet.rs:2-3 et @src/greet.rs:1", p);
        assert_eq!((r[0].lines, r[1].lines), (Some((2, 3)), Some((1, 1))));
        assert!(typed("@src/greet.rs:0 @src/greet.rs:3-1", p).is_empty());
        assert_eq!(
            block(&r[0]).unwrap().0,
            "[file: src/greet.rs:2-3]\ndeux\ntrois"
        );
        assert_eq!(
            block(&refs("@src", p)[0]).unwrap().0,
            "[folder: src]\ngreet.rs"
        );
    }

    #[test]
    fn an_image_dropped_on_the_terminal_is_not_a_command() {
        let d = folder();
        let spaced = d.path().join("Capture 1.PNG");
        std::fs::write(&spaced, "x").unwrap();
        let spaced = spaced.display().to_string();
        let escaped = spaced.replace(' ', "\\ ");
        for line in [
            format!("{escaped} que vois-tu ?"),
            format!("'{spaced}' que vois-tu ?"),
        ] {
            assert_eq!(
                typed(&line, Path::new("/")),
                std::slice::from_ref(&spaced),
                "{line}"
            );
        }
        assert!(!is_command(&format!("{escaped} que vois-tu ?")));
        assert!(is_command("/review src"));
        assert!(is_command("/tmp/absent.png"));
        // Only an image: the path of another file is a word.
        let other = format!("regarde {}/README.md", d.path().display());
        assert!(typed(&other, d.path()).is_empty());
    }

    #[test]
    fn a_file_of_credentials_is_not_sent() {
        let d = folder();
        let r = refs("@.env", d.path());
        assert!(block(&r[0]).unwrap_err().contains("not attached"));
        // Nor through a link with another name.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.path().join(".env"), d.path().join("a.txt")).unwrap();
            assert!(block(&refs("@a.txt", d.path())[0]).is_err());
        }
        std::fs::write(d.path().join("b.bin"), [0, 159, 146]).unwrap();
        assert!(block(&refs("@b.bin", d.path())[0])
            .unwrap()
            .1
            .contains("not a text"));
    }

    #[test]
    fn tab_finds_a_file_by_its_folder_or_its_name() {
        let d = folder();
        let names = |line: &str| -> Vec<String> {
            let (_, n) = complete(line, d.path()).unwrap();
            n.into_iter().map(|n| n.typed).collect()
        };
        assert_eq!(names("vois @src/"), ["@src/greet.rs"]);
        assert_eq!(names("@READ"), ["@README.md"]);
        assert_eq!(names("@mes"), ["@\"mes notes/"]);
        assert_eq!(names("vois @\"mes notes/à"), ["@\"mes notes/à lire.txt\""]);
        // Ignored by git, not proposed; the word stays while several files fit.
        assert_eq!(
            names("@greet"),
            ["@greet", "@src/greet.rs", "@tests/greet_test.rs"]
        );
        assert!(!names("@").contains(&"@.env".to_owned()));
        assert_eq!(complete("vois @src/", d.path()).unwrap().0, 5);
        assert!(complete("vois src", d.path()).is_none());
        assert!(complete("a@src", d.path()).is_none());
        assert!(complete("@README.md puis", d.path()).is_none());
    }

    #[test]
    fn an_output_is_told_as_it_was_seen() {
        assert_eq!(
            settle("\u{1b}[32mok\u{1b}[0m\r\n10%\r50%\r100%\nfin"),
            "ok\n100%\nfin"
        );
        let long = "é".repeat(OUTPUT_MAX + 10);
        assert!(shorten(&long, 0).contains("[… 10 characters left out …]"));
        let mut ran = vec!["$ ls\na".to_owned()];
        let t = with_outputs("vois".into(), &mut ran);
        assert!(t.starts_with("vois\n\n[Commands I ran myself in ") && t.ends_with("$ ls\na"));
        assert_eq!(with_outputs("vois".into(), &mut ran), "vois");
    }
}
