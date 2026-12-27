//! `read_file` by pieces: what a file defines (`outline`), then one definition (`symbol`), instead of the whole
//! file. Code is parsed with tree-sitter, which copes with a file that does not compile; Markdown is cut at its
//! headings. The file is data: nothing of it runs, and the parsing is bounded in size and time.

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use tree_sitter::{Language, Node, ParseOptions, ParseState, Parser, Tree};

/// Largest file parsed; anything bigger is generated or data.
const PARSE_MAX: usize = 4 * 1024 * 1024;
const PARSE_TIME: Duration = Duration::from_secs(5);
/// Most nested nodes followed.
const DEPTH_MAX: usize = 100;
/// Longest signature shown, in characters.
const SIGNATURE_MAX: usize = 160;
/// Largest outline returned: above it, reading by pages is no worse.
const OUTLINE_MAX: usize = 24 * 1024;
/// Most names given when a symbol is not found, or is several.
const NAMES_MAX: usize = 20;

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    C,
    Cpp,
    CSharp,
    Go,
    Java,
    JavaScript,
    Markdown,
    Php,
    Python,
    Ruby,
    Rust,
    Tsx,
    TypeScript,
}

impl Lang {
    fn of(path: &str) -> Option<Lang> {
        let (_, ext) = path.rsplit('/').next()?.rsplit_once('.')?;
        Some(match ext.to_ascii_lowercase().as_str() {
            "c" => Lang::C,
            // A C header is read by the C++ grammar; the reverse is not true.
            "h" | "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => Lang::Cpp,
            "cs" => Lang::CSharp,
            "go" => Lang::Go,
            "java" => Lang::Java,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "md" | "markdown" | "mdx" => Lang::Markdown,
            "php" => Lang::Php,
            "py" | "pyi" => Lang::Python,
            "rb" => Lang::Ruby,
            "rs" => Lang::Rust,
            "tsx" => Lang::Tsx,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            _ => return None,
        })
    }

    fn grammar(self) -> Option<Language> {
        Some(match self {
            Lang::Markdown => return None,
            Lang::C => tree_sitter_c::LANGUAGE.into(),
            Lang::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Lang::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Lang::Go => tree_sitter_go::LANGUAGE.into(),
            Lang::Java => tree_sitter_java::LANGUAGE.into(),
            Lang::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Lang::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Lang::Python => tree_sitter_python::LANGUAGE.into(),
            Lang::Ruby => tree_sitter_ruby::LANGUAGE.into(),
            Lang::Rust => tree_sitter_rust::LANGUAGE.into(),
            Lang::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Lang::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        })
    }

    /// The nodes that define something, then those whose content is listed under them.
    fn definitions(self) -> (&'static [&'static str], &'static [&'static str]) {
        match self {
            Lang::Markdown => (&[], &[]),
            Lang::C => (
                &[
                    "function_definition",
                    "struct_specifier",
                    "union_specifier",
                    "enum_specifier",
                    "type_definition",
                    "preproc_function_def",
                ],
                &[],
            ),
            Lang::Cpp => (
                &[
                    "function_definition",
                    "enum_specifier",
                    "type_definition",
                    "alias_declaration",
                    "preproc_function_def",
                ],
                &[
                    "class_specifier",
                    "struct_specifier",
                    "union_specifier",
                    "namespace_definition",
                ],
            ),
            Lang::CSharp => (
                &[
                    "method_declaration",
                    "constructor_declaration",
                    "property_declaration",
                    "enum_declaration",
                    "delegate_declaration",
                ],
                &[
                    "class_declaration",
                    "struct_declaration",
                    "interface_declaration",
                    "record_declaration",
                    "namespace_declaration",
                ],
            ),
            Lang::Go => (
                &[
                    "function_declaration",
                    "method_declaration",
                    "type_spec",
                    "type_alias",
                ],
                &[],
            ),
            Lang::Java => (
                &["method_declaration", "constructor_declaration"],
                &[
                    "class_declaration",
                    "interface_declaration",
                    "enum_declaration",
                    "record_declaration",
                    "annotation_type_declaration",
                ],
            ),
            Lang::JavaScript | Lang::Tsx | Lang::TypeScript => (
                &[
                    "function_declaration",
                    "generator_function_declaration",
                    "function_signature",
                    "method_definition",
                    "abstract_method_signature",
                    "interface_declaration",
                    "type_alias_declaration",
                    "enum_declaration",
                    // Only when they hold a function or a class.
                    "variable_declarator",
                    "field_definition",
                    "public_field_definition",
                ],
                &[
                    "class_declaration",
                    "abstract_class_declaration",
                    "internal_module",
                    "module",
                ],
            ),
            Lang::Php => (
                &["function_definition", "method_declaration"],
                &[
                    "class_declaration",
                    "interface_declaration",
                    "trait_declaration",
                    "enum_declaration",
                    "namespace_definition",
                ],
            ),
            Lang::Python => (&["function_definition"], &["class_definition"]),
            Lang::Ruby => (
                &["method", "singleton_method"],
                &["class", "module", "singleton_class"],
            ),
            Lang::Rust => (
                &[
                    "function_item",
                    "function_signature_item",
                    "struct_item",
                    "enum_item",
                    "union_item",
                    "type_item",
                    "const_item",
                    "static_item",
                    "macro_definition",
                ],
                &["impl_item", "trait_item", "mod_item"],
            ),
        }
    }
}

/// Nodes around ONE definition that belong to it (`export`, decorators, `template<…>`).
const WRAPPERS: [&str; 9] = [
    "ambient_declaration",
    "decorated_definition",
    "export_statement",
    "expression_statement",
    "field_declaration",
    "lexical_declaration",
    "template_declaration",
    "type_declaration",
    "variable_declaration",
];

/// A definition; lines are 1-indexed and included.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Symbol {
    pub(crate) name: String,
    /// The definitions it is in, outermost first.
    pub(crate) within: Vec<String>,
    pub(crate) signature: String,
    /// First line with its comments and attributes, then the line of the signature, then the last one.
    pub(crate) from: usize,
    pub(crate) line: usize,
    pub(crate) to: usize,
    /// An `impl` block: it completes a type defined elsewhere.
    pub(crate) adds: bool,
}

impl Symbol {
    fn path(&self) -> String {
        let mut p = self.within.clone();
        p.push(self.name.clone());
        p.join(".")
    }

    fn row(&self) -> String {
        let pad = "  ".repeat(self.within.len());
        format!("{}-{}|{pad}{}\n", self.line, self.to, self.signature)
    }
}

/// Whether `outline` and `symbol` know this kind of file.
pub(crate) fn known(path: &str) -> bool {
    Lang::of(path).is_some()
}

fn text<'a>(n: Node<'_>, src: &'a str) -> &'a str {
    src.get(n.byte_range()).unwrap_or("")
}

/// The last line of `n`: some grammars end a node at the start of the next line.
fn last_row(n: Node<'_>) -> usize {
    let e = n.end_position();
    match e.column {
        0 if e.row > n.start_position().row => e.row - 1,
        _ => e.row,
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

/// `Foo` for `Foo<T>`, `a::Foo`, `*Foo`.
fn bare_type(s: &str) -> String {
    let s = s.split(['<', '[']).next().unwrap_or("");
    let s = s.rsplit("::").next().unwrap_or("");
    s.trim_start_matches(['*', '&', ' ']).trim().to_owned()
}

/// The function or class a `const x = …` or a field holds.
fn held(n: Node<'_>) -> Option<Node<'_>> {
    let v = n.child_by_field_name("value")?;
    matches!(
        v.kind(),
        "arrow_function" | "function_expression" | "generator_function" | "class"
    )
    .then_some(v)
}

fn name_of(n: Node<'_>, src: &str) -> Option<String> {
    let name = match n.kind() {
        "impl_item" => bare_type(text(n.child_by_field_name("type")?, src)),
        "variable_declarator" | "field_definition" | "public_field_definition" => {
            held(n)?;
            let name = n
                .child_by_field_name("name")
                .or_else(|| n.child_by_field_name("property"))?;
            text(name, src).to_owned()
        }
        // `struct foo x;` only mentions the type.
        "struct_specifier" | "class_specifier" | "union_specifier" | "enum_specifier" => {
            n.child_by_field_name("body")?;
            text(n.child_by_field_name("name")?, src).to_owned()
        }
        _ => match n.child_by_field_name("name") {
            Some(name) => text(name, src).to_owned(),
            // C: the name is at the end of the declarators (`int *f(void)`).
            None => {
                let mut d = n.child_by_field_name("declarator")?;
                for _ in 0..DEPTH_MAX {
                    match d.child_by_field_name("declarator") {
                        Some(inner) => d = inner,
                        // `T &f()`: this one has no field.
                        None if d.kind() == "reference_declarator" => {
                            d = d.named_child(d.named_child_count().checked_sub(1)? as u32)?;
                        }
                        None => break,
                    }
                }
                text(d, src).to_owned()
            }
        },
    };
    let name = first_line(&name).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The definition up to its body, on one line.
fn signature(n: Node<'_>, src: &str) -> String {
    let body = held(n).unwrap_or(n).child_by_field_name("body");
    let head = match body {
        Some(b) => src.get(n.start_byte()..b.start_byte()).unwrap_or(""),
        None => first_line(text(n, src)),
    };
    let head = head.split_whitespace().collect::<Vec<_>>().join(" ");
    let head = head.trim_end_matches(['{', ';', ':', ' ']);
    match head.char_indices().nth(SIGNATURE_MAX) {
        Some((i, _)) => format!("{}…", &head[..i]),
        None => head.to_owned(),
    }
}

/// The lines of a definition: what wraps it, and the comments and attributes right above.
fn lines_of(n: Node<'_>) -> (usize, usize) {
    let mut whole = n;
    while let Some(p) = whole.parent() {
        // A wrapper of several definitions (`type ( … )`) belongs to none of them.
        let list = [
            "lexical_declaration",
            "type_declaration",
            "variable_declaration",
        ];
        let shared = list.contains(&p.kind()) && p.named_child_count() > 1;
        if !WRAPPERS.contains(&p.kind()) || shared {
            break;
        }
        whole = p;
    }
    let mut from = whole.start_position().row;
    // Ruby: the comment above the first definition of a body is before the body itself.
    let mut above = whole.prev_sibling().or_else(|| {
        let p = whole.parent()?;
        (p.start_byte() == whole.start_byte()).then(|| p.prev_sibling())?
    });
    while let Some(a) = above {
        let about = a.kind().contains("comment") || a.kind().contains("attribute");
        // Not the comment at the end of the line of the previous definition.
        let alone = a
            .prev_sibling()
            .is_none_or(|b| last_row(b) < a.start_position().row);
        if !about || !alone || last_row(a) + 1 < from {
            break;
        }
        from = a.start_position().row;
        above = a.prev_sibling();
    }
    (from + 1, last_row(whole) + 1)
}

struct Walk<'a> {
    src: &'a str,
    leaves: &'static [&'static str],
    groups: &'static [&'static str],
    found: Vec<Symbol>,
}

impl Walk<'_> {
    fn enter(&mut self, n: Node<'_>, within: &[String], depth: usize) {
        if depth > DEPTH_MAX {
            return;
        }
        let mut cursor = n.walk();
        for c in n.named_children(&mut cursor) {
            let kind = c.kind();
            let group = self.groups.contains(&kind);
            let name = match group || self.leaves.contains(&kind) {
                true => name_of(c, self.src),
                false => None,
            };
            let Some(name) = name else {
                // What a value or a call holds is not a definition of the file.
                let inner = kind.ends_with("_expression")
                    || kind.contains("argument")
                    || kind.contains("string")
                    || kind.contains("comment")
                    || matches!(kind, "call" | "object" | "array" | "arrow_function");
                if !inner {
                    self.enter(c, within, depth + 1);
                }
                continue;
            };
            let mut own = within.to_vec();
            // Go: a method belongs to the type of its receiver.
            if let Some(r) = c.child_by_field_name("receiver") {
                let r = text(r, self.src).trim_matches(['(', ')']);
                own.push(bare_type(r.rsplit(' ').next().unwrap_or(r)));
            }
            let (from, to) = lines_of(c);
            self.found.push(Symbol {
                name: name.clone(),
                within: own.clone(),
                signature: signature(c, self.src),
                from,
                line: c.start_position().row + 1,
                to,
                adds: kind == "impl_item",
            });
            let class = held(c).filter(|v| v.kind() == "class");
            if group || class.is_some() {
                own.push(name);
                self.enter(class.unwrap_or(c), &own, depth + 1);
            }
        }
    }
}

/// The headings of a Markdown file, each with its section.
fn headings(src: &str) -> Vec<Symbol> {
    let mut found: Vec<(usize, Symbol)> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut open: Vec<usize> = Vec::new();
    let mut total = 0;
    for (i, line) in src.lines().enumerate() {
        total = i + 1;
        let t = line.trim_start();
        if let Some(f) = ["```", "~~~"].into_iter().find(|f| t.starts_with(f)) {
            match fence {
                None => fence = Some(f),
                Some(open) if open == f => fence = None,
                Some(_) => {}
            }
            continue;
        }
        let level = line.bytes().take_while(|b| *b == b'#').count();
        let title = line[level..].trim().trim_end_matches('#').trim_end();
        let spaced = line[level..].starts_with([' ', '\t']);
        if fence.is_some() || !(1..=6).contains(&level) || !spaced || title.is_empty() {
            continue;
        }
        while let Some(last) = open.last().copied().filter(|l| found[*l].0 >= level) {
            found[last].1.to = i;
            open.pop();
        }
        open.push(found.len());
        let within = open[..open.len() - 1]
            .iter()
            .map(|p| found[*p].1.name.clone())
            .collect();
        found.push((
            level,
            Symbol {
                name: title.to_owned(),
                within,
                signature: line.trim_end().to_owned(),
                from: i + 1,
                line: i + 1,
                to: i + 1,
                adds: false,
            },
        ));
    }
    for o in open {
        found[o].1.to = total;
    }
    found.into_iter().map(|(_, s)| s).collect()
}

/// The syntax tree of a source file; `None`: not a language with a grammar, too large, or too slow to parse.
pub(crate) fn parse(path: &str, src: &str) -> Option<Tree> {
    let grammar = Lang::of(path)?.grammar()?;
    if src.len() > PARSE_MAX {
        return None;
    }
    let mut parser = Parser::new();
    parser.set_language(&grammar).ok()?;
    let end = Instant::now() + PARSE_TIME;
    let mut late = |_: &ParseState| match Instant::now() > end {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    };
    let bytes = src.as_bytes();
    parser.parse_with_options(
        &mut |at, _| bytes.get(at..).unwrap_or(&[]),
        None,
        Some(ParseOptions::new().progress_callback(&mut late)),
    )
}

/// The definitions of a source file whose tree is already made.
pub(crate) fn definitions_of(path: &str, src: &str, tree: &Tree) -> Vec<Symbol> {
    let Some(lang) = Lang::of(path) else {
        return Vec::new();
    };
    let (leaves, groups) = lang.definitions();
    let mut walk = Walk {
        src,
        leaves,
        groups,
        found: Vec::new(),
    };
    walk.enter(tree.root_node(), &[], 0);
    walk.found
}

fn symbols(path: &str, src: &str) -> Result<Vec<Symbol>, String> {
    let lang = Lang::of(path).ok_or(
        "no outline for this kind of file (code in Rust, Python, JavaScript, TypeScript, Go, Java, C, C++, C#, Ruby, \
         PHP, and Markdown); read it with `offset` and `limit`, or use search_files",
    )?;
    if src.len() > PARSE_MAX {
        return Err(
            "this file is too large to outline; read it with `offset` and `limit`, or use search_files"
                .to_owned(),
        );
    }
    if lang.grammar().is_none() {
        return Ok(headings(src));
    }
    let tree = parse(path, src).ok_or_else(|| {
        "this file could not be parsed; read it with `offset` and `limit`, or use search_files"
            .to_owned()
    })?;
    Ok(definitions_of(path, src, &tree))
}

/// What the file defines: one line each, `FIRST-LAST|signature`, nested by indentation; and whether it was cut.
pub(crate) fn outline(path: &str, data: &[u8], max: usize) -> Result<(String, bool), String> {
    let src = String::from_utf8_lossy(data);
    let all = symbols(path, &src)?;
    let lines = src.lines().count();
    if all.is_empty() {
        return Err(format!(
            "nothing to outline in these {lines} lines; read them with `offset` and `limit`"
        ));
    }
    let max = max.min(OUTLINE_MAX);
    let mut out = format!("[{lines} lines; read one of these with `symbol`]\n");
    // Too much: what is nested goes first, then the end.
    let whole: usize = all.iter().map(|s| s.row().len()).sum();
    let top_only = out.len() + whole > max;
    let mut left = 0;
    for s in &all {
        let row = s.row();
        if (top_only && !s.within.is_empty()) || out.len() + row.len() > max {
            left += 1;
        } else {
            out.push_str(&row);
        }
    }
    if left > 0 {
        out.push_str(&format!(
            "[{left} more not shown; find them with search_files]"
        ));
    }
    Ok((out, left > 0))
}

/// The lines of the definition called `wanted` (`name`, or `Type.name`), and a note about its namesakes.
pub(crate) fn symbol(
    path: &str,
    data: &[u8],
    wanted: &str,
) -> Result<(usize, usize, Option<String>), String> {
    let src = String::from_utf8_lossy(data);
    let all = symbols(path, &src)?;
    let wanted = wanted.trim().trim_end_matches("()");
    let parts: Vec<&str> = wanted
        .split("::")
        .flat_map(|p| p.split(['.', '#']))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let same = |a: &str, b: &str, exact: bool| match exact {
        true => a == b,
        false => a.to_lowercase() == b.to_lowercase(),
    };
    let find = |exact: bool| -> Vec<&Symbol> {
        all.iter()
            .filter(|s| {
                same(&s.name, wanted, exact)
                    || parts.split_last().is_some_and(|(last, around)| {
                        let tail = s.within.len().checked_sub(around.len());
                        same(&s.name, last, exact)
                            && tail.is_some_and(|t| {
                                s.within[t..]
                                    .iter()
                                    .zip(around)
                                    .all(|(a, b)| same(a, b, exact))
                            })
                    })
            })
            .collect()
    };
    let mut hits = find(true);
    if hits.is_empty() {
        hits = find(false);
    }
    let list = |of: &[&Symbol]| {
        let mut l: Vec<String> = of
            .iter()
            .take(NAMES_MAX)
            .map(|s| format!("{} (lines {}-{})", s.path(), s.line, s.to))
            .collect();
        if of.len() > NAMES_MAX {
            l.push(format!("{} more", of.len() - NAMES_MAX));
        }
        l.join(", ")
    };
    // The definition itself before the blocks that add to it.
    hits.sort_by_key(|s| s.adds);
    let Some((first, others)) = hits.split_first() else {
        let low = parts.last().map(|p| p.to_lowercase()).unwrap_or_default();
        let near: Vec<&Symbol> = all
            .iter()
            .filter(|s| {
                let n = s.name.to_lowercase();
                !low.is_empty() && (n.contains(&low) || low.contains(&n))
            })
            .collect();
        return Err(match near.is_empty() {
            true => format!("no `{wanted}` in this file; `outline` lists what it defines"),
            false => format!("no `{wanted}` in this file; close names: {}", list(&near)),
        });
    };
    if others.iter().any(|o| o.path() != first.path()) {
        return Err(format!(
            "several `{wanted}` in this file: {}; name the one you want as `Type.name`, or read its lines",
            list(&hits)
        ));
    }
    let note = (!others.is_empty()).then(|| format!("[also: {}]", list(others)));
    Ok((first.from, first.to, note))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(file: &str, src: &str) -> Vec<String> {
        symbols(file, src)
            .unwrap()
            .iter()
            .map(|s| format!("{} {}-{}", s.path(), s.from, s.to))
            .collect()
    }

    const RUST: &str = r#"//! Top.

use std::fmt;

/// A point.
#[derive(Debug)]
pub struct Point<T> {
    x: T,
}

impl<T: Copy> Point<T> {
    /// Makes one.
    pub fn new(x: T) -> Self {
        fn inner() {}
        Point { x }
    }
}

impl<T> fmt::Display for Point<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { Ok(()) }
}

const LIMIT: usize = 3; // trailing
pub trait Shape { fn area(&self) -> f64; }

#[cfg(test)]
mod tests {
    #[test]
    fn works() {}
}
"#;

    #[test]
    fn rust_with_its_comments_and_attributes() {
        assert_eq!(
            paths("src/a.rs", RUST),
            [
                "Point 5-9",
                "Point 11-17",
                "Point.new 12-16",
                "Point 19-21",
                "Point.fmt 20-20",
                "LIMIT 23-23",
                "Shape 24-24",
                "Shape.area 24-24",
                "tests 26-30",
                "tests.works 28-29",
            ]
        );
        let (text, cut) = outline("a.rs", RUST.as_bytes(), 60_000).unwrap();
        assert!(!cut);
        assert!(text.starts_with("[30 lines;"), "{text}");
        assert!(text.contains("\n7-9|pub struct Point<T>\n"), "{text}");
        assert!(
            text.contains("\n13-16|  pub fn new(x: T) -> Self\n"),
            "{text}"
        );
    }

    #[test]
    fn a_symbol_is_found_by_its_name_or_its_path() {
        let of = |w: &str| symbol("a.rs", RUST.as_bytes(), w);
        // The type itself, then what adds to it.
        let (from, to, note) = of("Point").unwrap();
        assert_eq!((from, to), (5, 9));
        assert_eq!(
            note.unwrap(),
            "[also: Point (lines 11-17), Point (lines 19-21)]"
        );
        for w in ["new", "Point::new", "Point.new", "point.NEW", "new()"] {
            assert_eq!(of(w).unwrap(), (12, 16, None), "{w}");
        }
        let e = of("work").unwrap_err();
        assert!(e.contains("close names: tests.works (lines 29-29)"), "{e}");
        assert!(of("nothing").unwrap_err().contains("`outline`"));
        assert!(of("Shape.new").is_err());
        assert!(of("..").is_err());
    }

    #[test]
    fn namesakes_are_listed_rather_than_guessed() {
        let src = "class A:\n    def run(self):\n        pass\n\nclass B:\n    def run(self):\n        pass\n";
        let e = symbol("a.py", src.as_bytes(), "run").unwrap_err();
        assert!(e.contains("A.run (lines 2-3), B.run (lines 6-7)"), "{e}");
        assert_eq!(
            symbol("a.py", src.as_bytes(), "B.run").unwrap(),
            (6, 7, None)
        );
    }

    #[test]
    fn the_other_languages() {
        let cases: [(&str, &str, &[&str]); 11] = [
            (
                "a.py",
                "# note\n@cache\ndef f(a, b=1):\n    def g(): pass\n    return a\n\nclass C(B):\n    @property\n    def p(self): return 1\n\nif X:\n    async def h(): pass\n",
                &["f 1-5", "C 7-9", "C.p 8-9", "h 12-12"],
            ),
            (
                "a.js",
                "import x from 'x';\n\n// Adds.\nexport const add = (a, b) => {\n  return a + b;\n};\nconst n = 3;\nexport default class K extends L {\n  #p = 1;\n  go = () => {};\n  static async run() {}\n}\nfunction* it() {}\nfoo(function hidden() {});\n",
                &["add 3-6", "K 8-12", "K.go 10-10", "K.run 11-11", "it 13-13"],
            ),
            (
                "a.ts",
                "export interface P { a: string }\ntype Q = P | null;\nexport enum E { A }\nabstract class S<T> {\n  abstract m(): void;\n  private n(x: number): T { return x as T; }\n}\nnamespace N {\n  export function f(): void {}\n}\n",
                &["P 1-1", "Q 2-2", "E 3-3", "S 4-7", "S.m 5-5", "S.n 6-6", "N 8-10", "N.f 9-9"],
            ),
            (
                "a.tsx",
                "export function App({ a }: Props) {\n  return <div>{a}</div>;\n}\nconst Row = memo(() => <p />);\nconst Cell = () => <td />;\n",
                &["App 1-3", "Cell 5-5"],
            ),
            (
                "a.go",
                "package a\n\n// T is.\ntype T struct {\n\tx int\n}\n\nfunc (t *T) Get() int { return t.x }\nfunc New() *T { return nil }\ntype (\n\tA int\n\tB interface{ F() }\n)\n",
                &["T 3-6", "T.Get 8-8", "New 9-9", "A 11-11", "B 12-12"],
            ),
            (
                "A.java",
                "package a;\n\n/** Doc. */\n@Deprecated\npublic class A<T> {\n  A() {}\n  /** m */\n  @Override public int m(int x) { return x; }\n  enum E { X }\n  record R(int a) {}\n}\ninterface I { void f(); }\n",
                &["A 3-11", "A.A 6-6", "A.m 7-8", "A.E 9-9", "A.R 10-10", "I 12-12", "I.f 12-12"],
            ),
            (
                "a.c",
                "#include <x.h>\n#define SQ(x) ((x)*(x))\n/* s */\nstruct s { int a; };\ntypedef struct { int b; } t;\nstruct s *make(int n)\n{\n  struct s *p = 0;\n  return p;\n}\nstruct s v;\n",
                &["SQ 2-2", "s 3-4", "t 5-5", "make 6-10"],
            ),
            (
                "a.hpp",
                "namespace n {\ntemplate <typename T>\nclass V : public W {\n public:\n  V() {}\n  T &at(int i) { return d[i]; }\n};\nenum class E { A };\nusing X = int;\n}\nint n::V::size() const { return 0; }\n",
                &["n 1-10", "n.V 2-7", "n.V.V 5-5", "n.V.at 6-6", "n.E 8-8", "n.X 9-9", "n::V::size 11-11"],
            ),
            (
                "a.cs",
                "namespace N {\n  /// <summary>x</summary>\n  [Serializable]\n  public class C : D {\n    public int P { get; set; }\n    public C() {}\n    public async Task<int> M<T>(T a) => 1;\n  }\n  enum E { A }\n}\n",
                &["N 1-10", "N.C 2-8", "N.C.P 5-5", "N.C.C 6-6", "N.C.M 7-7", "N.E 9-9"],
            ),
            (
                "a.rb",
                "module M\n  # Doc.\n  class C < D\n    def initialize(a)\n      @a = a\n    end\n    def self.make = new(1)\n  end\nend\n",
                &["M 1-9", "M.C 2-8", "M.C.initialize 4-6", "M.C.make 7-7"],
            ),
            (
                "a.php",
                "<?php\nnamespace A;\n/** Doc. */\nfinal class C implements D {\n  #[Route('/')]\n  public function go(int $a): string { return ''; }\n}\nfunction f() {}\n",
                &["A 2-2", "C 3-7", "C.go 5-6", "f 8-8"],
            ),
        ];
        for (file, src, want) in cases {
            assert_eq!(paths(file, src), want, "{file}");
        }
    }

    #[test]
    fn markdown_is_cut_at_its_headings() {
        let src = "intro\n# Title\n\n## Use `x` v1.2\ntext\n```sh\n# not a heading\n```\n### Deep\n\n## End ##\nlast\n";
        assert_eq!(
            paths("README.md", src),
            [
                "Title 2-12",
                "Title.Use `x` v1.2 4-10",
                "Title.Use `x` v1.2.Deep 9-10",
                "Title.End 11-12",
            ]
        );
        assert_eq!(
            symbol("README.md", src.as_bytes(), "use `x` v1.2").unwrap(),
            (4, 10, None)
        );
    }

    #[test]
    fn code_that_does_not_compile_still_has_an_outline() {
        let src = "fn a() {}\n\nfn b( {\n    let x = ;\n}\n\nfn c() {}\n";
        let p = paths("a.rs", src);
        assert!(
            p.contains(&"a 1-1".to_owned()) && p.contains(&"c 7-7".to_owned()),
            "{p:?}"
        );
    }

    #[test]
    fn a_large_outline_keeps_what_is_on_top() {
        let mut src = String::new();
        for i in 0..400 {
            src.push_str(&format!(
                "impl T{i} {{\n    fn method_number_{i}(&self) {{}}\n}}\n"
            ));
        }
        let (text, cut) = outline("a.rs", src.as_bytes(), 16_000).unwrap();
        assert!(cut && text.len() <= 16_100, "{}", text.len());
        assert!(text.contains("|impl T399") && !text.contains("method_number"));
        assert!(text.ends_with("[400 more not shown; find them with search_files]"));
    }

    #[test]
    fn hostile_files_end_quickly() {
        let deep = "(".repeat(200_000);
        let nested = "mod a {".repeat(20_000);
        let braces = format!("fn f() {}", "{".repeat(200_000));
        let start = Instant::now();
        for (file, src) in [
            ("a.rs", &deep),
            ("a.rs", &nested),
            ("a.cpp", &braces),
            ("a.js", &deep),
            ("a.py", &deep),
        ] {
            let _ = outline(file, src.as_bytes(), 60_000);
        }
        assert!(start.elapsed() < PARSE_TIME * 6, "{:?}", start.elapsed());
        let huge = "x".repeat(PARSE_MAX + 1);
        assert!(outline("a.rs", huge.as_bytes(), 60_000)
            .unwrap_err()
            .contains("too large"));
        assert!(outline("a.bin", b"", 60_000)
            .unwrap_err()
            .contains("no outline"));
        assert!(outline("a.rs", b"", 60_000)
            .unwrap_err()
            .contains("nothing"));
    }
}
