//! The syntactic index. For each source file it keeps what the file defines, the names it mentions and where
//! it does not parse; a file is read again only when its stamp changed. References are found by parsing again
//! the few files that mention the name, so the index stays small.
//!
//! It works on names: two functions called `new` are one name to it. Names in comments and strings are not
//! mentions.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use tree_sitter::Node;

use super::{Answer, Backend, Location, Query, SHOWN_MAX};
use crate::daemon::outline::{self, Symbol};

/// Files of an index, bytes of one, bytes of all.
pub const FILES_MAX: usize = 20_000;
pub const FILE_BYTES_MAX: u64 = 1024 * 1024;
const TOTAL_BYTES_MAX: u64 = 96 * 1024 * 1024;
const LOCATIONS_MAX: usize = 2_000;
/// Files parsed again to answer one query about references, which stops once there is enough to show.
const REFERENCE_FILES_MAX: usize = 400;
/// Indexes kept, one per folder.
const CACHED_MAX: usize = 8;
const ERRORS_PER_FILE: usize = 20;
const LINE_MAX: usize = 400;

/// What tells that a file may have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stamp {
    pub modified_ns: u128,
    pub size: u64,
}

/// What a walk calls for each file: its path from the folder, its stamp, and its bytes when asked for.
pub type Visit<'v> = dyn FnMut(&str, Stamp, &mut dyn FnMut() -> Option<Vec<u8>>) + 'v;

/// The files of a folder, as a walker shows them: inside the folder, ignored and forbidden ones left out.
pub trait Sources: Send + Sync {
    /// Calls `visit` with each file (path from the folder, `/` between components); `read` gives its bytes and
    /// is only called for a file that changed. `true`: some files were left out for being too many.
    fn walk(&self, visit: &mut Visit<'_>) -> Result<bool, String>;

    /// The bytes of one file the walk showed.
    fn read(&self, path: &str) -> Option<Vec<u8>>;
}

/// Is `path` code this index reads?
pub fn indexed(path: &str) -> bool {
    outline::known(path) && !path.ends_with(".md") && !path.ends_with(".mdx")
}

struct Entry {
    stamp: Stamp,
    symbols: Vec<Symbol>,
    /// The names the file mentions, sorted.
    names: Box<[Box<str>]>,
    errors: Vec<(usize, String)>,
}

#[derive(Default)]
pub struct Index {
    files: BTreeMap<String, Entry>,
    /// Files parsed by the last refresh.
    pub parsed: usize,
    truncated: bool,
}

/// A leaf that names something.
fn is_name(n: Node<'_>) -> bool {
    n.child_count() == 0 && n.is_named() && {
        let k = n.kind();
        k.ends_with("identifier") || k == "name" || k == "constant"
    }
}

/// Calls `visit` on every node of the tree, parents before children, without recursion.
fn each_node<'t>(root: Node<'t>, mut visit: impl FnMut(Node<'t>)) {
    let mut cursor = root.walk();
    loop {
        visit(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

/// Is the name at `n` what a call calls?
fn is_call(n: Node<'_>) -> bool {
    let mut at = n;
    // Through `a.name`, `a::name`, `a->name`: the last part is the one called.
    for _ in 0..3 {
        let Some(parent) = at.parent() else {
            return false;
        };
        let kind = parent.kind();
        if matches!(kind, "macro_invocation") {
            return true;
        }
        let calls = kind.contains("call") || kind.contains("invocation");
        let called = parent
            .child_by_field_name("function")
            .or_else(|| parent.child_by_field_name("name"))
            .or_else(|| parent.child_by_field_name("method"));
        if calls {
            return called == Some(at);
        }
        let last =
            parent.named_child(parent.named_child_count().saturating_sub(1) as u32) == Some(at);
        if !last {
            return false;
        }
        at = parent;
    }
    false
}

fn errors_of(root: Node<'_>, src: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    if !root.has_error() {
        return found;
    }
    each_node(root, |n| {
        if found.len() >= ERRORS_PER_FILE || !(n.is_error() || n.is_missing()) {
            return;
        }
        // One per line is enough to point at it.
        let line = n.start_position().row + 1;
        if found.last().is_some_and(|(l, _)| *l == line) {
            return;
        }
        let what = if n.is_missing() {
            format!("missing `{}`", n.kind())
        } else {
            let text = src.get(n.byte_range()).unwrap_or("");
            let first: String = text.lines().next().unwrap_or("").chars().take(60).collect();
            format!("syntax error near `{}`", first.trim())
        };
        found.push((line, what));
    });
    found
}

fn entry(path: &str, stamp: Stamp, bytes: &[u8]) -> Entry {
    let src = String::from_utf8_lossy(bytes);
    let Some(tree) = outline::parse(path, &src) else {
        return Entry {
            stamp,
            symbols: Vec::new(),
            names: Box::default(),
            errors: Vec::new(),
        };
    };
    let mut names = BTreeSet::new();
    each_node(tree.root_node(), |n| {
        if is_name(n) {
            if let Some(t) = src.get(n.byte_range()) {
                names.insert(t.into());
            }
        }
    });
    Entry {
        stamp,
        symbols: outline::definitions_of(path, &src, &tree),
        names: names.into_iter().collect(),
        errors: errors_of(tree.root_node(), &src),
    }
}

fn shown(line: &str) -> String {
    let line = line.trim();
    match line.char_indices().nth(LINE_MAX) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_owned(),
    }
}

fn within(s: &Symbol) -> Option<String> {
    (!s.within.is_empty()).then(|| format!("in {}", s.within.join(" > ")))
}

impl Index {
    /// Brings the index up to date with the folder.
    pub fn refresh(&mut self, sources: &dyn Sources) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        let (mut parsed, mut total, mut full) = (0usize, 0u64, false);
        let files = &mut self.files;
        let cut = sources.walk(&mut |path, stamp, read| {
            if !indexed(path) || stamp.size > FILE_BYTES_MAX {
                return;
            }
            total += stamp.size;
            if seen.len() >= FILES_MAX || total > TOTAL_BYTES_MAX {
                full = true;
                return;
            }
            seen.insert(path.to_owned());
            if files.get(path).is_some_and(|e| e.stamp == stamp) {
                return;
            }
            if let Some(bytes) = read() {
                parsed += 1;
                files.insert(path.to_owned(), entry(path, stamp, &bytes));
            }
        })?;
        self.files.retain(|path, _| seen.contains(path));
        self.parsed = parsed;
        self.truncated = cut || full;
        Ok(())
    }

    pub fn files(&self) -> usize {
        self.files.len()
    }

    /// The definitions called `name`; if none, those whose name holds it, whatever the case.
    pub fn definitions(&self, name: &str) -> (Vec<Location>, bool) {
        let at = |path: &str, s: &Symbol| Location {
            path: path.to_owned(),
            line: s.line,
            text: s.signature.clone(),
            note: within(s),
        };
        let matching = |test: &dyn Fn(&str) -> bool| {
            self.files
                .iter()
                .flat_map(|(p, e)| {
                    e.symbols
                        .iter()
                        // An `impl` completes a type, it does not define it.
                        .filter(|s| !s.adds && test(&s.name))
                        .map(move |s| at(p, s))
                })
                .take(LOCATIONS_MAX)
                .collect::<Vec<_>>()
        };
        let exact = matching(&|n| n == name);
        if !exact.is_empty() {
            return (exact, true);
        }
        let part = name.to_lowercase();
        (matching(&|n| n.to_lowercase().contains(&part)), false)
    }

    /// What the definitions called `name` call, among what the folder defines; the last value
    /// counts the names called that it does not (the language, libraries).
    pub fn callees(&self, name: &str, sources: &dyn Sources) -> (Vec<Location>, bool, usize) {
        // Each name called, and the first line it is called at.
        let mut called: BTreeMap<String, String> = BTreeMap::new();
        let mut cut = false;
        for (path, e) in &self.files {
            let bodies: Vec<(usize, usize)> = e
                .symbols
                .iter()
                .filter(|s| !s.adds && s.name == name)
                .map(|s| (s.from, s.to))
                .collect();
            if bodies.is_empty() {
                continue;
            }
            let Some(bytes) = sources.read(path) else {
                continue;
            };
            let src = String::from_utf8_lossy(&bytes);
            let Some(tree) = outline::parse(path, &src) else {
                continue;
            };
            each_node(tree.root_node(), |n| {
                let line = n.start_position().row + 1;
                if !is_name(n) || !bodies.iter().any(|(a, b)| *a <= line && line <= *b) {
                    return;
                }
                let Some(callee) = src.get(n.byte_range()) else {
                    return;
                };
                if is_call(n) {
                    called
                        .entry(callee.to_owned())
                        .or_insert_with(|| format!("{path}:{line}"));
                }
            });
        }
        let mut found = Vec::new();
        let mut elsewhere = 0;
        for (callee, at) in called {
            let before = found.len();
            for (path, e) in &self.files {
                for s in e.symbols.iter().filter(|s| !s.adds && s.name == callee) {
                    if found.len() >= SHOWN_MAX {
                        cut = true;
                        break;
                    }
                    found.push(Location {
                        path: path.clone(),
                        line: s.line,
                        text: s.signature.clone(),
                        note: Some(format!("called at {at}")),
                    });
                }
            }
            elsewhere += usize::from(found.len() == before && !cut);
        }
        (found, cut, elsewhere)
    }

    /// Every mention of `name`, the calls and the enclosing definition told.
    pub fn references(&self, name: &str, sources: &dyn Sources) -> (Vec<Location>, bool) {
        self.mentions(name, sources, false)
    }

    /// The calls of `name`, each with the definition it is made in.
    pub fn callers(&self, name: &str, sources: &dyn Sources) -> (Vec<Location>, bool) {
        self.mentions(name, sources, true)
    }

    fn mentions(
        &self,
        name: &str,
        sources: &dyn Sources,
        calls_only: bool,
    ) -> (Vec<Location>, bool) {
        let mentioning: Vec<(&String, &Entry)> = self
            .files
            .iter()
            .filter(|(_, e)| e.names.binary_search_by(|n| (**n).cmp(name)).is_ok())
            .collect();
        let mut cut = mentioning.len() > REFERENCE_FILES_MAX;
        let mut found = Vec::new();
        for (path, e) in mentioning.into_iter().take(REFERENCE_FILES_MAX) {
            // Parsing hundreds of files more would not add a line to the answer.
            if found.len() >= SHOWN_MAX {
                cut = true;
                break;
            }
            let Some(bytes) = sources.read(path) else {
                continue;
            };
            let src = String::from_utf8_lossy(&bytes);
            let Some(tree) = outline::parse(path, &src) else {
                continue;
            };
            let lines: Vec<&str> = src.lines().collect();
            let mut last = 0;
            each_node(tree.root_node(), |n| {
                if !is_name(n) || src.get(n.byte_range()) != Some(name) {
                    return;
                }
                let line = n.start_position().row + 1;
                if line == last || (calls_only && !is_call(n)) {
                    return;
                }
                last = line;
                if found.len() >= SHOWN_MAX {
                    cut = true;
                    return;
                }
                let defines = e.symbols.iter().any(|s| s.line == line && s.name == name);
                // The innermost definition holding the line.
                let holder = e
                    .symbols
                    .iter()
                    .filter(|s| s.from <= line && line <= s.to && !(s.line == line && defines))
                    .min_by_key(|s| s.to - s.from);
                let mut note = Vec::new();
                if defines {
                    note.push("definition".to_owned());
                } else if is_call(n) {
                    note.push("call".to_owned());
                }
                if let Some(h) = holder {
                    note.push(format!("in {}", h.name));
                }
                found.push(Location {
                    path: path.clone(),
                    line,
                    text: shown(lines.get(line - 1).copied().unwrap_or("")),
                    note: (!note.is_empty()).then(|| note.join(", ")),
                });
            });
        }
        (found, cut)
    }

    /// Where the files under `under` (all of them when empty) do not parse.
    pub fn syntax_errors(&self, under: &str) -> (Vec<Location>, usize) {
        let under = under.trim_start_matches("./").trim_end_matches('/');
        let chosen = self.files.iter().filter(|(p, _)| {
            under.is_empty()
                || under == "."
                || p.as_str() == under
                || p.starts_with(&format!("{under}/"))
        });
        let mut checked = 0;
        let mut found = Vec::new();
        for (path, e) in chosen {
            checked += 1;
            found.extend(e.errors.iter().map(|(line, what)| Location {
                path: path.clone(),
                line: *line,
                text: what.clone(),
                note: None,
            }));
        }
        found.truncate(LOCATIONS_MAX);
        (found, checked)
    }

    /// Refreshes, then answers: what the index backend does, usable without a runtime.
    pub fn answer(
        &mut self,
        sources: &dyn Sources,
        query: Query,
        name: &str,
    ) -> Result<Answer, String> {
        self.refresh(sources)?;
        let (locations, mut truncated, note) = match query {
            Query::Definitions => {
                let (l, exact) = self.definitions(name);
                let note = match (exact, l.is_empty()) {
                    (true, _) => format!("[syntax index: definitions named `{name}`]"),
                    (false, false) => {
                        format!("[syntax index: nothing is named `{name}`; names that hold it]")
                    }
                    (false, true) => format!("[syntax index: nothing is named like `{name}`]"),
                };
                (l, false, note)
            }
            Query::References => {
                let (l, cut) = self.references(name, sources);
                let note = format!(
                    "[syntax index: mentions of the name `{name}`, comments and strings left out; same-named \
                     things are not told apart]"
                );
                (l, cut, note)
            }
            Query::Callers => {
                let (l, cut) = self.callers(name, sources);
                let note = format!(
                    "[syntax index: calls of the name `{name}`; same-named functions are not told \
                     apart, and calls through a value or a macro body may be missed]"
                );
                (l, cut, note)
            }
            Query::Callees => {
                let (l, cut, elsewhere) = self.callees(name, sources);
                let note = format!(
                    "[syntax index: what `{name}` calls among what this folder defines, matched by \
                     name; {elsewhere} other names called are not defined here]"
                );
                (l, cut, note)
            }
            Query::Diagnostics => {
                let (l, checked) = self.syntax_errors(name);
                let note = format!(
                    "[syntax index: {checked} source files parsed, {} syntax errors. Types and imports are \
                     not checked: run the compiler for that]",
                    l.len()
                );
                (l, false, note)
            }
        };
        truncated |= self.truncated;
        Ok(Answer {
            locations,
            truncated,
            note,
        })
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A folder's index, and when it was last asked for.
type Kept = HashMap<String, (u64, Arc<Mutex<Index>>)>;

/// The indexes of the folders asked about, the last ones.
#[derive(Default)]
pub struct Cache {
    kept: Mutex<(u64, Kept)>,
}

impl Cache {
    /// The index of `key` (the identity of a folder), empty the first time.
    pub fn of(&self, key: &str) -> Arc<Mutex<Index>> {
        let mut g = lock(&self.kept);
        g.0 += 1;
        let tick = g.0;
        if !g.1.contains_key(key) && g.1.len() >= CACHED_MAX {
            let oldest =
                g.1.iter()
                    .min_by_key(|(_, (used, _))| *used)
                    .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                g.1.remove(&k);
            }
        }
        let slot = g.1.entry(key.to_owned()).or_default();
        slot.0 = tick;
        slot.1.clone()
    }
}

/// The index as a [`Backend`].
pub struct Syntax {
    pub index: Arc<Mutex<Index>>,
    pub sources: Arc<dyn Sources>,
}

#[async_trait]
impl Backend for Syntax {
    fn name(&self) -> &str {
        "syntax index"
    }

    async fn query(&self, query: Query, name: &str) -> Result<Answer, String> {
        let (index, sources, name) = (self.index.clone(), self.sources.clone(), name.to_owned());
        tokio::task::spawn_blocking(move || lock(&index).answer(&*sources, query, &name))
            .await
            .map_err(|e| e.to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project in memory: path, stamp, content.
    #[derive(Default)]
    struct Project(Mutex<BTreeMap<String, (u64, String)>>);

    impl Project {
        fn put(&self, path: &str, content: &str) {
            let mut g = lock(&self.0);
            let version = g.get(path).map_or(0, |(v, _)| *v) + 1;
            g.insert(path.into(), (version, content.into()));
        }
    }

    impl Sources for Project {
        fn walk(&self, visit: &mut Visit<'_>) -> Result<bool, String> {
            for (path, (v, content)) in lock(&self.0).clone() {
                let stamp = Stamp {
                    modified_ns: v.into(),
                    size: content.len() as u64,
                };
                visit(&path, stamp, &mut || Some(content.clone().into_bytes()));
            }
            Ok(false)
        }
        fn read(&self, path: &str) -> Option<Vec<u8>> {
            lock(&self.0).get(path).map(|(_, c)| c.clone().into_bytes())
        }
    }

    const LIB: &str = "pub struct Price(u32);\n\nimpl Price {\n    pub fn total(&self) -> u32 {\n        self.0\n    }\n}\n";
    const MAIN: &str = "fn main() {\n    // total is mentioned here, and in a string\n    let p = Price(1);\n    println!(\"total\");\n    p.total();\n    let total = 3;\n}\n";

    fn project() -> Project {
        let p = Project::default();
        p.put("src/lib.rs", LIB);
        p.put("src/main.rs", MAIN);
        p.put("README.md", "# total\n");
        p
    }

    fn lines(l: &[Location]) -> Vec<(&str, usize, Option<&str>)> {
        l.iter()
            .map(|l| (l.path.as_str(), l.line, l.note.as_deref()))
            .collect()
    }

    #[test]
    fn definitions_and_references_are_found_by_name() {
        let p = project();
        let mut index = Index::default();
        let a = index.answer(&p, Query::Definitions, "total").unwrap();
        assert_eq!(
            lines(&a.locations),
            [("src/lib.rs", 4, Some("in Price"))],
            "{a:?}"
        );
        assert_eq!(a.locations[0].text, "pub fn total(&self) -> u32");
        // The struct, not its `impl`.
        let a = index.answer(&p, Query::Definitions, "Price").unwrap();
        assert_eq!(lines(&a.locations), [("src/lib.rs", 1, None)]);
        let a = index.answer(&p, Query::Definitions, "tot").unwrap();
        assert_eq!(a.locations.len(), 1);
        assert!(a.note.contains("names that hold it"), "{}", a.note);
        // Neither the comment nor the string.
        let a = index.answer(&p, Query::References, "total").unwrap();
        assert_eq!(
            lines(&a.locations),
            [
                ("src/lib.rs", 4, Some("definition, in Price")),
                ("src/main.rs", 5, Some("call, in main")),
                ("src/main.rs", 6, Some("in main")),
            ]
        );
    }

    #[test]
    fn the_calls_of_a_function_go_both_ways() {
        let p = project();
        p.put(
            "src/flow.rs",
            "fn step() {}\n\nfn run() {\n    step();\n    println!(\"x\");\n    other();\n}\n\nfn twice() {\n    run();\n    let run = 1;\n}\n",
        );
        let mut index = Index::default();
        let a = index.answer(&p, Query::Callers, "run").unwrap();
        assert_eq!(
            lines(&a.locations),
            [("src/flow.rs", 10, Some("call, in twice"))]
        );
        let a = index.answer(&p, Query::Callees, "run").unwrap();
        assert_eq!(
            lines(&a.locations),
            [("src/flow.rs", 1, Some("called at src/flow.rs:4"))]
        );
        assert!(a.note.contains("2 other names"), "{}", a.note);
    }

    #[test]
    fn only_what_changed_is_parsed_again() {
        let p = project();
        let mut index = Index::default();
        index.refresh(&p).unwrap();
        assert_eq!((index.parsed, index.files()), (2, 2));
        index.refresh(&p).unwrap();
        assert_eq!(index.parsed, 0);
        p.put("src/lib.rs", "pub fn renamed() {}\n");
        lock(&p.0).remove("src/main.rs");
        let a = index.answer(&p, Query::Definitions, "renamed").unwrap();
        assert_eq!((index.parsed, index.files()), (1, 1));
        assert_eq!(a.locations.len(), 1);
        assert!(index.definitions("main").0.is_empty());
    }

    #[test]
    fn a_file_that_does_not_parse_is_reported() {
        let p = project();
        p.put("src/bad.rs", "fn broken( {\n    let x = ;\n}\n");
        let mut index = Index::default();
        let a = index.answer(&p, Query::Diagnostics, "").unwrap();
        assert!(!a.locations.is_empty(), "{a:?}");
        assert!(a.locations.iter().all(|l| l.path == "src/bad.rs"));
        assert!(a.note.contains("run the compiler"));
        let a = index.answer(&p, Query::Diagnostics, "src/main.rs").unwrap();
        assert!(a.locations.is_empty(), "{a:?}");
    }

    #[test]
    fn the_cache_keeps_the_last_folders() {
        let cache = Cache::default();
        let first = cache.of("a");
        assert!(Arc::ptr_eq(&first, &cache.of("a")));
        for i in 0..CACHED_MAX {
            cache.of(&i.to_string());
        }
        assert!(!Arc::ptr_eq(&first, &cache.of("a")));
    }
}
