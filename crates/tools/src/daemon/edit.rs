//! Édition de texte pure, sans aucun accès disque : correspondance floue
//! d'un `old_string` (comme `tools/fuzzy_match.py` d'upstream, les stratégies sûres seulement),
//! patch multi-fichiers au format V4A (`tools/patch_parser.py`), contrôle de syntaxe json, diff.
//!
//! Tout ce qui est ambigu est REFUSÉ : une correspondance floue qui conviendrait à plusieurs
//! endroits n'écrit rien, et une erreur dit où (numéros de ligne).

use std::collections::BTreeMap;

/// Où `old` se trouve dans le contenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub start: usize,
    pub end: usize,
    /// `exact`, `line_trimmed` ou `whitespace_normalized`.
    pub strategy: &'static str,
    /// Indentation de la première ligne non vide trouvée dans le fichier et dans `old` : sert à
    /// ré-indenter le texte de remplacement quand la correspondance est floue.
    pub file_indent: String,
    pub old_indent: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocateError {
    /// `old` est vide ou ne contient que des espaces.
    Empty,
    NotFound,
    /// Plusieurs endroits conviennent (numéros de ligne, 1-based, au plus cinq).
    Ambiguous(Vec<usize>),
}

impl LocateError {
    pub fn message(&self) -> String {
        match self {
            LocateError::Empty => "old_string must not be empty or only whitespace".to_string(),
            LocateError::NotFound => "old_string was not found".to_string(),
            LocateError::Ambiguous(lines) => format!(
                "old_string matches several places (lines {}); add context lines to make it unique",
                lines
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

fn line_of(content: &str, offset: usize) -> usize {
    content[..offset].bytes().filter(|b| *b == b'\n').count() + 1
}

/// `old` pasted with the line-number gutter of `read_file` (`    12|text`): the text without it.
/// `None` when some non-empty line has no gutter, or nothing is left but whitespace (a gutter
/// paste that strips to a blank anchor is never matched by similarity).
pub fn strip_gutter(s: &str) -> Option<String> {
    let mut any = false;
    let mut out: Vec<&str> = Vec::new();
    for l in s.split('\n') {
        let body = l.strip_suffix('\r').unwrap_or(l);
        if body.trim().is_empty() {
            out.push("");
            continue;
        }
        let t = body.trim_start();
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || t.as_bytes().get(digits) != Some(&b'|') {
            return None;
        }
        any = true;
        out.push(&t[digits + 1..]);
    }
    let text = out.join("\n");
    (any && !text.trim().is_empty()).then_some(text)
}

fn lead(s: &str) -> &str {
    &s[..s.len() - s.trim_start_matches([' ', '\t']).len()]
}

/// Cherche `old` dans `content` : d'abord le texte exact, puis (si `fuzzy`) ligne par ligne en
/// ignorant l'indentation et les espaces en bout de ligne, puis en normalisant les espaces
/// internes. Un seul endroit doit convenir, à chaque niveau : sinon `Ambiguous`.
pub fn locate(content: &str, old: &str, fuzzy: bool) -> Result<Located, LocateError> {
    if old.trim().is_empty() {
        return Err(LocateError::Empty);
    }
    let hits: Vec<usize> = content.match_indices(old).map(|(i, _)| i).collect();
    match hits.len() {
        1 => {
            return Ok(Located {
                start: hits[0],
                end: hits[0] + old.len(),
                strategy: "exact",
                file_indent: String::new(),
                old_indent: String::new(),
            })
        }
        n if n > 1 => {
            return Err(LocateError::Ambiguous(
                hits.iter().take(5).map(|i| line_of(content, *i)).collect(),
            ))
        }
        _ => {}
    }
    if !fuzzy {
        return Err(LocateError::NotFound);
    }
    // Lignes du fichier : (début, fin sans la fin de ligne).
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    for l in content.split('\n') {
        lines.push((at, at + l.len()));
        at += l.len() + 1;
    }
    let old = old.strip_suffix('\n').unwrap_or(old);
    let mut pat: Vec<&str> = old.split('\n').collect();
    // Lignes vides en tête et en queue du motif : ignorées.
    while pat.first().is_some_and(|l| l.trim().is_empty()) {
        pat.remove(0);
    }
    while pat.last().is_some_and(|l| l.trim().is_empty()) {
        pat.pop();
    }
    if pat.is_empty() || pat.len() > lines.len() {
        return Err(LocateError::NotFound);
    }
    type Norm = fn(&str) -> String;
    let norms: [(&'static str, Norm); 2] = [
        ("line_trimmed", |l| l.trim().to_string()),
        ("whitespace_normalized", |l| {
            l.split_whitespace().collect::<Vec<_>>().join(" ")
        }),
    ];
    for (name, norm) in norms {
        let want: Vec<String> = pat.iter().map(|l| norm(l)).collect();
        let have: Vec<String> = lines.iter().map(|(s, e)| norm(&content[*s..*e])).collect();
        let mut found: Vec<usize> = Vec::new();
        for i in 0..=(lines.len() - pat.len()) {
            if have[i..i + pat.len()] == want[..] {
                found.push(i);
            }
        }
        match found.len() {
            0 => continue,
            1 => {
                let i = found[0];
                let first_old = pat
                    .iter()
                    .find(|l| !l.trim().is_empty())
                    .copied()
                    .unwrap_or("");
                let (s, e) = (lines[i].0, lines[i + pat.len() - 1].1);
                let first_file = content[s..e]
                    .split('\n')
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("");
                return Ok(Located {
                    start: s,
                    end: e,
                    strategy: name,
                    file_indent: lead(first_file).to_string(),
                    old_indent: lead(first_old).to_string(),
                });
            }
            _ => {
                return Err(LocateError::Ambiguous(
                    found.iter().take(5).map(|i| i + 1).collect(),
                ))
            }
        }
    }
    Err(LocateError::NotFound)
}

/// Le texte de remplacement à écrire : tel quel pour une correspondance exacte ; sinon ré-indenté
/// comme le fichier (les lignes vides restent vides). Un `\n` final de `new` est retiré quand la
/// correspondance floue a pris des lignes entières.
pub fn replacement_for(loc: &Located, new: &str) -> String {
    if loc.strategy == "exact" {
        return new.to_string();
    }
    let new = new.strip_suffix('\n').unwrap_or(new);
    new.split('\n')
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else if let Some(rest) = l.strip_prefix(loc.old_indent.as_str()) {
                format!("{}{rest}", loc.file_indent)
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Le résultat d'un remplacement, avant toute écriture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub text: String,
    /// Endroits remplacés.
    pub count: usize,
    pub strategy: &'static str,
}

impl Edited {
    /// Comment l'endroit a été trouvé, quand ce n'est pas mot pour mot.
    pub fn how(&self) -> String {
        if self.strategy == "exact" {
            String::new()
        } else {
            format!(" (matched by {}, indentation adjusted)", self.strategy)
        }
    }
}

/// `patch_file` sur le texte d'un fichier : `old` remplacé par `new` à son seul endroit, ou partout
/// (`replace_all`), sous les garde-fous de `fp`. Rien n'est écrit ici.
pub fn replace(
    text: &str,
    old: &str,
    new: &str,
    replace_all: bool,
    fp: &super::files::FilePolicy,
) -> Result<Edited, String> {
    // `old` pasted with the gutter of read_file (`    12|text`) when the file has it nowhere.
    let bare = if text.contains(old) {
        None
    } else {
        strip_gutter(old).filter(|b| text.contains(b.as_str()) || fp.fuzzy_patch)
    };
    let new_bare = bare.as_ref().and_then(|_| strip_gutter(new));
    let old = bare.as_deref().unwrap_or(old);
    let new = new_bare.as_deref().unwrap_or(new);
    if fp.refuse_binary && new.as_bytes().contains(&0) {
        return Err("refused: new_string has NUL bytes (binary data)".to_string());
    }
    let exact = text.matches(old).count();
    // `replace_all`: every exact occurrence; with none, the single (possibly fuzzy) match below.
    if replace_all && exact > 0 {
        return Ok(Edited {
            text: text.replace(old, new),
            count: exact,
            strategy: "exact",
        });
    }
    let loc = match locate(text, old, fp.fuzzy_patch) {
        Ok(l) => l,
        Err(LocateError::Ambiguous(lines)) if exact > 1 => {
            return Err(format!(
                "old_string matches {exact} times; it must match exactly once (lines {})",
                lines
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        }
        Err(e) => {
            let mut m = e.message();
            if e == LocateError::NotFound && !fp.fuzzy_patch {
                m.push_str(" (tools.files.fuzzy_patch would tolerate whitespace differences)");
            }
            return Err(m);
        }
    };
    let mut out = text.to_string();
    out.replace_range(loc.start..loc.end, &replacement_for(&loc, new));
    Ok(Edited {
        text: out,
        count: 1,
        strategy: loc.strategy,
    })
}

// ------------------------------------------------------------------------------------------
// Format V4A
// ------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Add,
    Update,
    Delete,
    Move,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkLine {
    /// ' ', '-' ou '+'.
    pub prefix: char,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hunk {
    pub hint: Option<String>,
    pub lines: Vec<HunkLine>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchOp {
    pub kind: OpKind,
    pub path: String,
    pub new_path: Option<String>,
    pub hunks: Vec<Hunk>,
}

/// Opérations d'un patch, au plus.
pub const PATCH_OPS_MAX: usize = 32;
/// Taille du texte d'un patch, octets.
pub const PATCH_TEXT_MAX: usize = 256 * 1024;

fn is_marker(line: &str, word: &str) -> bool {
    // `*** Begin Patch` / `*** End Patch`, la ligne entière (une ligne de contenu qui le mentionne
    // commence par +, - ou espace).
    let Some(r) = line.strip_prefix("***") else {
        return false;
    };
    let Some(r) = r.trim_start().strip_prefix(word) else {
        return false;
    };
    r.starts_with(char::is_whitespace) && r.trim() == "Patch"
}

fn op_marker(line: &str) -> Option<(OpKind, String)> {
    let r = line.strip_prefix("***")?.trim_start();
    for (kw, kind) in [
        ("Update", OpKind::Update),
        ("Add", OpKind::Add),
        ("Delete", OpKind::Delete),
        ("Move", OpKind::Move),
    ] {
        if let Some(rest) = r.strip_prefix(kw) {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            let rest = rest.trim_start().strip_prefix("File:")?;
            return Some((kind, rest.trim().to_string()));
        }
    }
    None
}

/// Lit un patch V4A. `Err` : message pour le modèle.
pub fn parse_patch(text: &str) -> Result<Vec<PatchOp>, String> {
    if text.len() > PATCH_TEXT_MAX {
        return Err(format!(
            "the patch is too large ({} bytes, at most {PATCH_TEXT_MAX})",
            text.len()
        ));
    }
    let lines: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut start: isize = -1;
    let mut end = lines.len();
    for (i, l) in lines.iter().enumerate() {
        if is_marker(l, "Begin") {
            start = i as isize;
        } else if is_marker(l, "End") {
            end = i;
            break;
        }
    }
    let mut ops: Vec<PatchOp> = Vec::new();
    let mut cur: Option<PatchOp> = None;
    let mut hunk: Option<Hunk> = None;
    fn flush_hunk(cur: &mut Option<PatchOp>, hunk: &mut Option<Hunk>) {
        if let (Some(op), Some(h)) = (cur.as_mut(), hunk.take()) {
            if !h.lines.is_empty() {
                op.hunks.push(h);
            }
        }
    }
    for line in &lines[((start + 1) as usize).min(end)..end] {
        if let Some((kind, rest)) = op_marker(line) {
            flush_hunk(&mut cur, &mut hunk);
            if let Some(op) = cur.take() {
                ops.push(op);
            }
            let (path, new_path) = if kind == OpKind::Move {
                match rest.split_once("->") {
                    Some((a, b)) => (a.trim().to_string(), Some(b.trim().to_string())),
                    None => (rest.clone(), None),
                }
            } else {
                (rest, None)
            };
            let op = PatchOp {
                kind,
                path,
                new_path,
                hunks: Vec::new(),
            };
            hunk = (kind == OpKind::Add).then(Hunk::default);
            if matches!(kind, OpKind::Delete | OpKind::Move) {
                ops.push(op);
            } else {
                cur = Some(op);
            }
        } else if line.starts_with("@@") {
            if cur.is_some() {
                flush_hunk(&mut cur, &mut hunk);
                let hint = line
                    .strip_prefix("@@")
                    .and_then(|r| r.trim().strip_suffix("@@"))
                    .map(|h| h.trim().to_string())
                    .filter(|h| !h.is_empty());
                hunk = Some(Hunk {
                    hint,
                    lines: Vec::new(),
                });
            }
        } else if cur.is_some() && !line.is_empty() {
            let h = hunk.get_or_insert_with(Hunk::default);
            let first = line.chars().next().unwrap_or(' ');
            if matches!(first, '+' | '-' | ' ') {
                h.lines.push(HunkLine {
                    prefix: first,
                    text: line[first.len_utf8()..].to_string(),
                });
            } else if first != '\\' {
                h.lines.push(HunkLine {
                    prefix: ' ',
                    text: (*line).to_string(),
                });
            }
        }
    }
    flush_hunk(&mut cur, &mut hunk);
    if let Some(op) = cur.take() {
        ops.push(op);
    }
    let mut errs = Vec::new();
    for op in &ops {
        if op.path.is_empty() {
            errs.push("operation with an empty file path".to_string());
        }
        if op.kind == OpKind::Update && op.hunks.is_empty() {
            errs.push(format!("update of {:?}: no hunks found", op.path));
        }
        if op.kind == OpKind::Move && op.new_path.as_deref().is_none_or(str::is_empty) {
            errs.push(format!(
                "move of {:?}: missing destination (expected `src -> dst`)",
                op.path
            ));
        }
    }
    if !errs.is_empty() {
        return Err(format!("Parse error: {}", errs.join("; ")));
    }
    if ops.is_empty() {
        return Err("the patch contains no operation".to_string());
    }
    if ops.len() > PATCH_OPS_MAX {
        return Err(format!("too many operations (at most {PATCH_OPS_MAX})"));
    }
    Ok(ops)
}

/// Clef d'un chemin pour reconnaître deux écritures du même fichier : segments vides et `.`
/// retirés (les `..` sont gardés, le démon les refuse ou les résout lui-même).
pub fn path_key(p: &str) -> String {
    p.trim()
        .split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect::<Vec<_>>()
        .join("/")
}

/// Le résultat d'un patch, fichier par fichier, dans l'ordre où ils sont touchés : `Some(texte)`
/// à écrire, `None` à supprimer.
pub type Planned = Vec<(String, Option<String>)>;

/// Simule TOUT le patch sans rien écrire. `read` rend le contenu d'un fichier existant (`None` :
/// il n'existe pas). `Err` : une liste d'erreurs (rien n'a été modifié, rien ne le sera).
pub fn plan_patch(
    ops: &[PatchOp],
    fuzzy: bool,
    mut read: impl FnMut(&str) -> Result<Option<String>, String>,
) -> Result<Planned, Vec<String>> {
    let mut overlay: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut changes = 0usize;

    macro_rules! current {
        ($path:expr) => {{
            let key = path_key($path);
            match overlay.get(&key) {
                Some(v) => Ok(v.clone()),
                None => read($path),
            }
        }};
    }
    let mut set =
        |overlay: &mut BTreeMap<String, Option<String>>, path: &str, v: Option<String>| {
            let key = path_key(path);
            if !order.contains(&key) {
                order.push(key.clone());
            }
            overlay.insert(key, v);
        };

    for op in ops {
        match op.kind {
            OpKind::Add => {
                match current!(&op.path) {
                    Ok(Some(_)) => {
                        errors.push(format!(
                            "{}: the file already exists (use Update File, not Add File)",
                            op.path
                        ));
                        continue;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        errors.push(format!("{}: {e}", op.path));
                        continue;
                    }
                }
                let body: Vec<&str> = op
                    .hunks
                    .iter()
                    .flat_map(|h| h.lines.iter())
                    .filter(|l| l.prefix == '+')
                    .map(|l| l.text.as_str())
                    .collect();
                let mut text = body.join("\n");
                if !text.is_empty() {
                    text.push('\n');
                }
                changes += 1;
                set(&mut overlay, &op.path, Some(text));
            }
            OpKind::Delete => match current!(&op.path) {
                Ok(Some(_)) => {
                    changes += 1;
                    set(&mut overlay, &op.path, None);
                }
                Ok(None) => errors.push(format!("{}: file not found for deletion", op.path)),
                Err(e) => errors.push(format!("{}: {e}", op.path)),
            },
            OpKind::Move => {
                let dst = op.new_path.clone().unwrap_or_default();
                let src = match current!(&op.path) {
                    Ok(Some(c)) => c,
                    Ok(None) => {
                        errors.push(format!("{}: source file not found for move", op.path));
                        continue;
                    }
                    Err(e) => {
                        errors.push(format!("{}: {e}", op.path));
                        continue;
                    }
                };
                match current!(&dst) {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        errors.push(format!(
                            "{dst}: the destination already exists (the move would overwrite it)"
                        ));
                        continue;
                    }
                    Err(e) => {
                        errors.push(format!("{dst}: {e}"));
                        continue;
                    }
                }
                changes += 1;
                set(&mut overlay, &dst, Some(src));
                set(&mut overlay, &op.path, None);
            }
            OpKind::Update => {
                let mut content = match current!(&op.path) {
                    Ok(Some(c)) => c,
                    Ok(None) => {
                        errors.push(format!("{}: file not found", op.path));
                        continue;
                    }
                    Err(e) => {
                        errors.push(format!("{}: {e}", op.path));
                        continue;
                    }
                };
                let mut touched = false;
                for (n, h) in op.hunks.iter().enumerate() {
                    let search: Vec<&str> = h
                        .lines
                        .iter()
                        .filter(|l| l.prefix != '+')
                        .map(|l| l.text.as_str())
                        .collect();
                    let replace: Vec<&str> = h
                        .lines
                        .iter()
                        .filter(|l| l.prefix != '-')
                        .map(|l| l.text.as_str())
                        .collect();
                    if search == replace {
                        continue;
                    }
                    let label = match &h.hint {
                        Some(x) => format!("'{x}'"),
                        None => "(no hint)".to_string(),
                    };
                    if search.is_empty() {
                        // Ajout seul : après la ligne de l'indice (unique), sinon en fin de fichier.
                        let add = replace.join("\n");
                        match &h.hint {
                            Some(hint) => {
                                let at: Vec<usize> = content
                                    .split('\n')
                                    .enumerate()
                                    .filter(|(_, l)| l.contains(hint.as_str()))
                                    .map(|(i, _)| i)
                                    .collect();
                                if at.len() != 1 {
                                    errors.push(format!(
                                        "{}: hunk {} addition-only: the context hint {label} {}",
                                        op.path,
                                        n + 1,
                                        if at.is_empty() {
                                            "was not found".to_string()
                                        } else {
                                            format!("is ambiguous ({} places)", at.len())
                                        }
                                    ));
                                    continue;
                                }
                                let mut ls: Vec<&str> = content.split('\n').collect();
                                ls.insert(at[0] + 1, &add);
                                content = ls.join("\n");
                            }
                            None => {
                                if !content.is_empty() && !content.ends_with('\n') {
                                    content.push('\n');
                                }
                                content.push_str(&add);
                                content.push('\n');
                            }
                        }
                        touched = true;
                        continue;
                    }
                    let old = search.join("\n");
                    let new = replace.join("\n");
                    match locate(&content, &old, fuzzy) {
                        Ok(loc) => {
                            let rep = replacement_for(&loc, &new);
                            content.replace_range(loc.start..loc.end, &rep);
                            touched = true;
                        }
                        Err(LocateError::NotFound)
                            if new.trim().len() >= 8
                                && content.contains(&new)
                                && !content.contains(&old) =>
                        {
                            // Déjà appliqué : un rejeu est sans effet.
                        }
                        Err(e) => errors.push(format!(
                            "{}: hunk {} {label}: {}{}",
                            op.path,
                            n + 1,
                            e.message(),
                            if fuzzy || !matches!(e, LocateError::NotFound) {
                                ""
                            } else {
                                " (tools.files.fuzzy_patch would tolerate whitespace differences)"
                            }
                        )),
                    }
                }
                if touched {
                    changes += 1;
                }
                set(&mut overlay, &op.path, Some(content));
            }
        }
    }
    if errors.is_empty() && changes == 0 {
        errors.push("the patch contains no change (only context lines)".to_string());
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(order
        .into_iter()
        .filter_map(|k| overlay.get(&k).cloned().map(|v| (k, v)))
        .collect())
}

// ------------------------------------------------------------------------------------------
// Syntaxe et binaire
// ------------------------------------------------------------------------------------------

/// Une note si `path` est un fichier json que `content` ne rend pas valide. `None` : pas json, ou
/// valide. (YAML et TOML ne sont pas vérifiés : aucun analyseur n'est une dépendance du démon.)
pub fn json_note(path: &str, content: &[u8]) -> Option<String> {
    let lower = path.to_ascii_lowercase();
    if !lower.ends_with(".json") {
        return None;
    }
    match serde_json::from_slice::<serde::de::IgnoredAny>(content) {
        Ok(_) => None,
        Err(e) => Some(format!(
            "[warning: {path} is not valid JSON after this edit: {} (line {}, column {}); the file \
             was written anyway]",
            // Le message de serde_json ne cite pas le contenu du fichier.
            e.to_string().split(" at line ").next().unwrap_or("syntax error"),
            e.line(),
            e.column()
        )),
    }
}

/// Un contenu binaire : un octet NUL dans les premiers 8 Kio.
pub fn looks_binary(data: &[u8]) -> bool {
    data.iter().take(8192).any(|b| *b == 0)
}

// ------------------------------------------------------------------------------------------
// Diff
// ------------------------------------------------------------------------------------------

/// Lignes au plus de chaque côté d'un diff (au-delà : refus de comparer, jamais de coût
/// quadratique non borné).
pub const DIFF_LINES_MAX: usize = 1500;

/// Diff unifié de `old` vers `new` (contexte 3). `Err` si un côté est trop long.
pub fn unified_diff(name: &str, old: &str, new: &str) -> Result<String, String> {
    let a: Vec<&str> = old.split('\n').collect();
    let b: Vec<&str> = new.split('\n').collect();
    if a.len() > DIFF_LINES_MAX || b.len() > DIFF_LINES_MAX {
        return Err(format!(
            "too many lines to compare (more than {DIFF_LINES_MAX}); read both versions instead"
        ));
    }
    let (n, m) = (a.len(), b.len());
    // Plus longue sous-suite commune, de la fin vers le début.
    let mut t = vec![0u16; (n + 1) * (m + 1)];
    let w = m + 1;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i * w + j] = if a[i] == b[j] {
                t[(i + 1) * w + j + 1] + 1
            } else {
                t[(i + 1) * w + j].max(t[i * w + j + 1])
            };
        }
    }
    // Script d'édition : (symbole, ligne).
    let mut script: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] {
            script.push((' ', a[i]));
            i += 1;
            j += 1;
        } else if i < n && (j == m || t[(i + 1) * w + j] >= t[i * w + j + 1]) {
            script.push(('-', a[i]));
            i += 1;
        } else {
            script.push(('+', b[j]));
            j += 1;
        }
    }
    if script.iter().all(|(c, _)| *c == ' ') {
        return Ok("(no difference)".to_string());
    }
    let mut out = format!("--- {name} (checkpoint)\n+++ {name} (current)\n");
    const CTX: usize = 3;
    let changed: Vec<usize> = script
        .iter()
        .enumerate()
        .filter(|(_, (c, _))| *c != ' ')
        .map(|(i, _)| i)
        .collect();
    let mut k = 0;
    while k < changed.len() {
        let from = changed[k].saturating_sub(CTX);
        let mut to = changed[k];
        while k + 1 < changed.len() && changed[k + 1] <= to + 2 * CTX + 1 {
            k += 1;
            to = changed[k];
        }
        let to = (to + CTX + 1).min(script.len());
        let old_start = script[..from].iter().filter(|(c, _)| *c != '+').count() + 1;
        let new_start = script[..from].iter().filter(|(c, _)| *c != '-').count() + 1;
        let old_len = script[from..to].iter().filter(|(c, _)| *c != '+').count();
        let new_len = script[from..to].iter().filter(|(c, _)| *c != '-').count();
        out.push_str(&format!(
            "@@ -{old_start},{old_len} +{new_start},{new_len} @@\n"
        ));
        for (c, l) in &script[from..to] {
            out.push(*c);
            out.push_str(l);
            out.push('\n');
        }
        k += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_file_gutter_is_stripped_or_refused() {
        assert_eq!(
            strip_gutter("     3|fn a() {\n     4|}\n").as_deref(),
            Some("fn a() {\n}\n")
        );
        assert_eq!(strip_gutter("fn a() {\n}"), None);
        assert_eq!(strip_gutter("     3|fn a\n  plain"), None);
        assert_eq!(strip_gutter("     3|   \n"), None);
    }

    // ---- fuzzy_match.py : exact, espaces, indentation --------------------------------------

    #[test]
    fn exact_single_replacement_and_empty_old_rejected() {
        let l = locate("hello world", "world", false).unwrap();
        assert_eq!((l.start, l.end, l.strategy), (6, 11, "exact"));
        assert_eq!(locate("x", "", true), Err(LocateError::Empty));
        assert_eq!(locate("x", "   \n ", true), Err(LocateError::Empty));
    }

    #[test]
    fn multiple_exact_matches_are_ambiguous_with_their_lines() {
        let e = locate("a\nb\na\nb\n", "a", true).unwrap_err();
        assert_eq!(e, LocateError::Ambiguous(vec![1, 3]));
        assert!(e.message().contains("lines 1, 3"));
    }

    #[test]
    fn without_fuzzy_a_whitespace_difference_is_not_found() {
        assert_eq!(
            locate("def f():\n    return 1\n", "def f():\n  return 1", false),
            Err(LocateError::NotFound)
        );
    }

    #[test]
    fn different_indentation_matches_and_the_new_text_is_reindented() {
        let content = "class A:\n    def f(self):\n        return 1\n";
        let loc = locate(content, "def f(self):\n    return 1", true).unwrap();
        assert_eq!(loc.strategy, "line_trimmed");
        let rep = replacement_for(&loc, "def f(self):\n    return 2\n\n    # note");
        assert_eq!(rep, "    def f(self):\n        return 2\n\n        # note");
        let mut c = content.to_string();
        c.replace_range(loc.start..loc.end, &rep);
        assert_eq!(
            c,
            "class A:\n    def f(self):\n        return 2\n\n        # note\n"
        );
    }

    #[test]
    fn internal_whitespace_runs_use_the_normalized_strategy() {
        let loc = locate("a  b   c\nz\n", "a b c", true).unwrap();
        assert_eq!(loc.strategy, "whitespace_normalized");
        assert_eq!(&"a  b   c\nz\n"[loc.start..loc.end], "a  b   c");
    }

    #[test]
    fn a_fuzzy_match_that_fits_two_places_is_refused() {
        let c = "  foo()\nmid\n    foo()\n";
        assert_eq!(
            locate(c, "foo()", true).unwrap_err(),
            LocateError::Ambiguous(vec![1, 3])
        );
    }

    #[test]
    fn leading_and_trailing_blank_lines_of_the_pattern_are_ignored() {
        let loc = locate("a\n  b\nc\n", "\n b \n", true).unwrap();
        assert_eq!(&"a\n  b\nc\n"[loc.start..loc.end], "  b");
    }

    #[test]
    fn half_different_block_does_not_match() {
        assert_eq!(
            locate("one\ntwo\nthree\n", "one\nXXX\nthree", true),
            Err(LocateError::NotFound)
        );
    }

    #[test]
    fn a_huge_file_without_match_is_fast() {
        let big = "line of text\n".repeat(200_000);
        let t = std::time::Instant::now();
        assert_eq!(
            locate(&big, "not here\nat all", true),
            Err(LocateError::NotFound)
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
    }

    // ---- patch_parser.py -------------------------------------------------------------------

    #[test]
    fn parses_update_with_hunks_hint_and_implicit_context() {
        let ops = parse_patch(
            "*** Begin Patch\n*** Update File: a.py\n@@ def f @@\n ctx\n-old\n+new\nbare context\n\
             @@\n+tail\n*** End Patch",
        )
        .unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].hunks.len(), 2);
        assert_eq!(ops[0].hunks[0].hint.as_deref(), Some("def f"));
        assert_eq!(ops[0].hunks[0].lines[3].prefix, ' ');
        assert_eq!(ops[0].hunks[0].lines[3].text, "bare context");
    }

    #[test]
    fn parses_add_delete_move_and_several_operations() {
        let ops = parse_patch(
            "*** Begin Patch\n*** Add File: n.txt\n+one\n+two\n*** Delete File: old.txt\n\
             *** Move File: a -> b\n*** End Patch",
        )
        .unwrap();
        assert_eq!(
            ops.iter().map(|o| o.kind).collect::<Vec<_>>(),
            [OpKind::Add, OpKind::Delete, OpKind::Move]
        );
        assert_eq!(ops[2].new_path.as_deref(), Some("b"));
        assert_eq!(ops[0].hunks[0].lines.len(), 2);
    }

    #[test]
    fn markers_inside_content_lines_do_not_truncate_the_patch() {
        let ops = parse_patch(
            "*** Begin Patch\n*** Add File: n.txt\n+*** End Patch\n+*** Begin Patch\n+tail\n\
             *** End Patch",
        )
        .unwrap();
        assert_eq!(ops[0].hunks[0].lines.len(), 3);
    }

    #[test]
    fn empty_patch_and_update_without_hunks_are_errors() {
        assert!(parse_patch("*** Begin Patch\n*** End Patch").is_err());
        let e = parse_patch("*** Update File: x\n").unwrap_err();
        assert!(e.contains("no hunks"), "{e}");
        let e = parse_patch("*** Move File: x\n").unwrap_err();
        assert!(e.contains("missing destination"), "{e}");
    }

    #[test]
    fn crlf_patch_text_is_tolerated() {
        let ops =
            parse_patch("*** Begin Patch\r\n*** Add File: n\r\n+a\r\n*** End Patch\r\n").unwrap();
        assert_eq!(ops[0].hunks[0].lines[0].text, "a");
    }

    fn files(pairs: &[(&str, &str)]) -> impl FnMut(&str) -> Result<Option<String>, String> {
        let m: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (path_key(k), (*v).to_string()))
            .collect();
        move |p: &str| Ok(m.get(&path_key(p)).cloned())
    }

    #[test]
    fn plan_applies_hunks_in_order_and_is_all_or_nothing() {
        let ops = parse_patch(
            "*** Update File: a.txt\n@@\n-one\n+uno\n@@\n-three\n+tres\n*** Add File: b.txt\n+new\n",
        )
        .unwrap();
        let plan = plan_patch(&ops, false, files(&[("a.txt", "one\ntwo\nthree\n")])).unwrap();
        assert_eq!(plan[0], ("a.txt".into(), Some("uno\ntwo\ntres\n".into())));
        assert_eq!(plan[1], ("b.txt".into(), Some("new\n".into())));

        // Un seul hunk impossible : aucune écriture planifiée, l'erreur nomme le hunk.
        let ops = parse_patch(
            "*** Update File: a.txt\n@@ first @@\n-one\n+uno\n@@ second @@\n-ghost\n+boo\n",
        )
        .unwrap();
        let errs = plan_patch(&ops, false, files(&[("a.txt", "one\ntwo\n")])).unwrap_err();
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].contains("hunk 2 'second'"), "{errs:?}");
    }

    #[test]
    fn add_onto_an_existing_file_and_move_onto_one_are_refused() {
        let ops = parse_patch("*** Add File: a\n+x\n").unwrap();
        let e = plan_patch(&ops, false, files(&[("a", "keep")])).unwrap_err();
        assert!(e[0].contains("already exists"), "{e:?}");
        let ops = parse_patch("*** Move File: a -> b\n").unwrap();
        let e = plan_patch(&ops, false, files(&[("a", "1"), ("b", "2")])).unwrap_err();
        assert!(e[0].contains("destination already exists"), "{e:?}");
    }

    #[test]
    fn delete_then_add_same_path_and_move_then_update_destination_validate() {
        let ops = parse_patch("*** Delete File: a\n*** Add File: a\n+fresh\n").unwrap();
        let plan = plan_patch(&ops, false, files(&[("a", "old")])).unwrap();
        assert_eq!(plan, vec![("a".into(), Some("fresh\n".into()))]);
        let ops = parse_patch("*** Move File: a -> b\n*** Update File: b\n@@\n-x\n+y\n").unwrap();
        let plan = plan_patch(&ops, false, files(&[("a", "x\n")])).unwrap();
        assert!(plan.contains(&("b".into(), Some("y\n".into()))));
        assert!(plan.contains(&("a".into(), None)));
    }

    #[test]
    fn path_aliases_share_one_overlay_entry() {
        let ops = parse_patch(
            "*** Update File: ./a.txt\n@@\n-1\n+2\n*** Update File: a.txt\n@@\n-2\n+3\n",
        )
        .unwrap();
        let plan = plan_patch(&ops, false, files(&[("a.txt", "1\n")])).unwrap();
        assert_eq!(plan, vec![("a.txt".into(), Some("3\n".into()))]);
    }

    #[test]
    fn addition_only_hunk_uses_a_unique_hint_or_appends() {
        let ops = parse_patch("*** Update File: a\n@@ def f @@\n+    pass\n").unwrap();
        let plan = plan_patch(&ops, false, files(&[("a", "def f():\ndef g():\n")])).unwrap();
        assert_eq!(plan[0].1.as_deref(), Some("def f():\n    pass\ndef g():\n"));
        let e = plan_patch(&ops, false, files(&[("a", "def f(): 1\ndef f(): 2\n")])).unwrap_err();
        assert!(e[0].contains("ambiguous"), "{e:?}");
        let ops = parse_patch("*** Update File: a\n@@\n+end\n").unwrap();
        let plan = plan_patch(&ops, false, files(&[("a", "x\n")])).unwrap();
        assert_eq!(plan[0].1.as_deref(), Some("x\nend\n"));
    }

    #[test]
    fn a_replayed_hunk_is_a_noop_and_a_fully_applied_patch_is_refused_as_empty() {
        let ops = parse_patch("*** Update File: a\n@@\n-old line here\n+new line here\n").unwrap();
        let e = plan_patch(&ops, false, files(&[("a", "new line here\n")])).unwrap_err();
        assert!(e[0].contains("no change"), "{e:?}");
        let e = plan_patch(&ops, false, files(&[("a", "unrelated\n")])).unwrap_err();
        assert!(e[0].contains("hunk 1"), "{e:?}");
    }

    #[test]
    fn a_patch_with_only_context_changes_nothing() {
        let ops = parse_patch("*** Update File: a\n@@\n ctx\n").unwrap();
        assert!(plan_patch(&ops, false, files(&[("a", "ctx\n")])).is_err());
    }

    #[test]
    fn long_files_and_long_lines_survive_a_patch() {
        let body: String = (0..3000).map(|i| format!("line {i}\n")).collect();
        let long = "x".repeat(50_000);
        let content = format!("{body}{long}\n");
        let ops = parse_patch("*** Update File: a\n@@\n-line 1500\n+LINE 1500\n").unwrap();
        let plan = plan_patch(&ops, false, files(&[("a", &content)])).unwrap();
        let out = plan[0].1.as_ref().unwrap();
        assert!(out.contains("LINE 1500") && out.contains(&long));
    }

    #[test]
    fn fuzzy_hunks_need_the_setting_and_ambiguous_ones_are_refused() {
        let ops = parse_patch("*** Update File: a\n@@\n-    x = 1\n+    x = 2\n").unwrap();
        let strict = plan_patch(&ops, false, files(&[("a", "  x = 1\n")])).unwrap_err();
        assert!(strict[0].contains("fuzzy_patch"), "{strict:?}");
        let plan = plan_patch(&ops, true, files(&[("a", "  x = 1\n")])).unwrap();
        assert_eq!(plan[0].1.as_deref(), Some("  x = 2\n"));
    }

    // ---- syntaxe, binaire, diff ------------------------------------------------------------

    #[test]
    fn json_is_checked_only_for_json_files_and_the_note_never_quotes_content() {
        assert!(json_note("a.json", b"{\"a\": 1}").is_none());
        assert!(json_note("a.txt", b"{not json").is_none());
        let n = json_note("a.json", b"{\"secret-token-123\": }").unwrap();
        assert!(n.contains("not valid JSON") && n.contains("line 1"), "{n}");
        assert!(!n.contains("secret-token"), "{n}");
    }

    #[test]
    fn binary_means_a_nul_byte_early() {
        assert!(looks_binary(b"ab\0cd"));
        assert!(!looks_binary("héllo\n".as_bytes()));
        let mut late = vec![b'a'; 9000];
        late.push(0);
        assert!(!looks_binary(&late));
    }

    #[test]
    fn unified_diff_shows_changes_with_context_and_is_bounded() {
        let d = unified_diff("f", "a\nb\nc\nd\n", "a\nB\nc\nd\n").unwrap();
        assert!(d.contains("-b\n+B\n"), "{d}");
        assert!(d.contains("@@ -1,5 +1,5 @@"), "{d}");
        assert_eq!(unified_diff("f", "x", "x").unwrap(), "(no difference)");
        let big = "l\n".repeat(DIFF_LINES_MAX + 1);
        assert!(unified_diff("f", &big, "x").is_err());
    }
}
