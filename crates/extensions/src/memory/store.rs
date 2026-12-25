//! Stockage des deux fichiers de mémoire et instantané figé.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::threat::threat_findings;

/// Séparateur d'entrées (celui d'upstream).
pub const ENTRY_DELIMITER: &str = "\n§\n";
/// Nombre maximal d'opérations par appel.
pub const MAX_OPERATIONS: usize = 20;
/// Taille maximale lue d'un fichier de mémoire (au-delà : illisible, jamais écrasé).
const MAX_FILE_BYTES: u64 = 262_144;

/// Verrou du processus : toutes les instances écrivent l'une après l'autre.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryTarget {
    Memory,
    User,
}

impl MemoryTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            MemoryTarget::Memory => "memory",
            MemoryTarget::User => "user",
        }
    }

    pub fn parse(s: &str) -> Option<MemoryTarget> {
        match s {
            "memory" => Some(MemoryTarget::Memory),
            "user" => Some(MemoryTarget::User),
            _ => None,
        }
    }

    pub fn file_name(self) -> &'static str {
        match self {
            MemoryTarget::Memory => "MEMORY.md",
            MemoryTarget::User => "USER.md",
        }
    }

    fn title(self) -> &'static str {
        match self {
            MemoryTarget::Memory => "MEMORY (your personal notes)",
            MemoryTarget::User => "USER PROFILE (who the user is)",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct MemoryLimits {
    pub memory_chars: usize,
    pub user_chars: usize,
    pub memory_enabled: bool,
    pub user_enabled: bool,
}

impl MemoryLimits {
    pub fn enabled(&self, t: MemoryTarget) -> bool {
        match t {
            MemoryTarget::Memory => self.memory_enabled,
            MemoryTarget::User => self.user_enabled,
        }
    }

    pub fn limit(&self, t: MemoryTarget) -> usize {
        match t {
            MemoryTarget::Memory => self.memory_chars,
            MemoryTarget::User => self.user_chars,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryOp {
    Add {
        content: String,
    },
    Patch {
        old_text: String,
        content: String,
    },
    /// Upstream's `replace`: the whole entry that `old_text` identifies becomes `content`.
    Replace {
        old_text: String,
        content: String,
    },
    Remove {
        old_text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryOutcome {
    /// `"<pct>% — <n>/<limite> chars"`.
    pub usage: String,
    pub entry_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryRefusal {
    pub error: String,
    pub current_entries: Option<Vec<String>>,
    pub usage: Option<String>,
}

impl MemoryRefusal {
    fn msg(e: impl Into<String>) -> Self {
        MemoryRefusal {
            error: e.into(),
            current_entries: None,
            usage: None,
        }
    }
}

/// Blocs de prompt figés au moment de la création de la session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemorySnapshot {
    pub memory: Option<String>,
    pub user: Option<String>,
}

impl MemorySnapshot {
    pub fn render(&self) -> String {
        [self.memory.as_deref(), self.user.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

pub struct MemoryStore {
    dir: PathBuf,
    /// Where `USER.md` is when it is not in `dir` (one folder per person); made at the first write.
    user_dir: Option<PathBuf>,
    limits: MemoryLimits,
}

/// Entiers avec séparateur de milliers `,`.
fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn usage_pct(n: usize, limit: usize) -> String {
    let pct = if limit > 0 {
        (n * 100 / limit).min(100)
    } else {
        0
    };
    format!("{pct}% — {}/{} chars", thousands(n), thousands(limit))
}

fn joined_chars(entries: &[String]) -> usize {
    entries.iter().map(|e| e.chars().count()).sum::<usize>()
        + entries.len().saturating_sub(1) * ENTRY_DELIMITER.chars().count()
}

/// Motifs que le contenu ajouté ne doit jamais porter : le filtre de menace plus ce qui
/// fabriquerait un séparateur d'entrée ou un en-tête de bloc dans le prompt.
fn content_findings(text: &str) -> Vec<&'static str> {
    let mut f = threat_findings(text);
    if text.contains(ENTRY_DELIMITER) || text.lines().any(|l| l.trim() == "§") {
        f.push("entry_delimiter");
    }
    if text.contains("═══") {
        f.push("block_delimiter");
    }
    f
}

fn parse_entries(raw: &str) -> Vec<String> {
    raw.split(ENTRY_DELIMITER)
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Creates a folder that only this account reads.
fn make_private(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

impl MemoryStore {
    /// Crée le dossier (0700 sous unix) s'il manque.
    pub fn open(dir: &Path, limits: MemoryLimits) -> io::Result<MemoryStore> {
        make_private(dir)?;
        Ok(MemoryStore {
            dir: dir.to_path_buf(),
            user_dir: None,
            limits,
        })
    }

    /// The same notes with the `USER.md` of one person, kept in `user_dir`; `None`: with no `USER.md` at all.
    pub fn for_person(&self, user_dir: Option<PathBuf>) -> MemoryStore {
        let mut limits = self.limits;
        limits.user_enabled &= user_dir.is_some();
        MemoryStore {
            dir: self.dir.clone(),
            user_dir,
            limits,
        }
    }

    /// The folder of a target's file: two stores with the same one share it.
    pub fn dir_of(&self, t: MemoryTarget) -> &Path {
        match (t, &self.user_dir) {
            (MemoryTarget::User, Some(d)) => d,
            _ => &self.dir,
        }
    }

    pub fn limits(&self) -> MemoryLimits {
        self.limits
    }

    fn path(&self, t: MemoryTarget) -> PathBuf {
        self.dir_of(t).join(t.file_name())
    }

    /// Entrées du disque ; fichier absent : vide ; lien, non-UTF-8 ou trop gros : erreur.
    fn read_entries(&self, t: MemoryTarget) -> io::Result<Vec<String>> {
        let p = self.path(t);
        match fs::symlink_metadata(&p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e),
            Ok(m) if !m.file_type().is_file() => {
                return Err(io::Error::other("not a regular file"));
            }
            Ok(_) => {}
        }
        let mut raw = Vec::new();
        fs::File::open(&p)?
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_FILE_BYTES {
            return Err(io::Error::other("memory file too large"));
        }
        let s = String::from_utf8(raw).map_err(|_| io::Error::other("memory file is not UTF-8"))?;
        Ok(parse_entries(&s))
    }

    fn write_entries(&self, t: MemoryTarget, entries: &[String]) -> io::Result<()> {
        let p = self.path(t);
        let dir = self.dir_of(t);
        if self.user_dir.is_some() {
            make_private(dir)?;
        }
        let tmp = dir.join(format!("{}.tmp", t.file_name()));
        let _ = fs::remove_file(&tmp);
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let res = (|| {
            let mut f = o.open(&tmp)?;
            f.write_all(entries.join(ENTRY_DELIMITER).as_bytes())?;
            f.sync_all()?;
            fs::rename(&tmp, &p)?;
            // Le renommage lui-même doit survivre à une coupure.
            fs::File::open(dir)?.sync_all()
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        res
    }

    /// Instantané relu du disque (cible désactivée, vide ou illisible : `None`).
    pub fn snapshot(&self) -> MemorySnapshot {
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        MemorySnapshot {
            memory: self.block(MemoryTarget::Memory),
            user: self.block(MemoryTarget::User),
        }
    }

    fn block(&self, t: MemoryTarget) -> Option<String> {
        if !self.limits.enabled(t) {
            return None;
        }
        let entries = self.read_entries(t).ok()?;
        if entries.is_empty() {
            return None;
        }
        let used = joined_chars(&entries);
        let shown: Vec<String> = entries
            .into_iter()
            .map(|e| {
                let f = content_findings(&e);
                if f.is_empty() {
                    e
                } else {
                    format!(
                        "[BLOCKED: {} entry contained threat pattern(s): {}. Removed from system prompt; use memory(action=remove, target='{}') to delete the original.]",
                        t.file_name(),
                        f.join(", "),
                        t.as_str()
                    )
                }
            })
            .collect();
        // Budget de la spec : jamais plus que le plafond dans le prompt, les plus anciennes d'abord.
        let limit = self.limits.limit(t);
        let total = shown.len();
        let mut kept: Vec<String> = Vec::new();
        let mut len = 0usize;
        for e in shown {
            let add = e.chars().count()
                + if kept.is_empty() {
                    0
                } else {
                    ENTRY_DELIMITER.chars().count()
                };
            if len + add > limit {
                break;
            }
            len += add;
            kept.push(e);
        }
        let hidden = total - kept.len();
        let mut body = kept.join(ENTRY_DELIMITER);
        if hidden > 0 {
            if !body.is_empty() {
                body.push_str(ENTRY_DELIMITER);
            }
            body.push_str(&format!(
                "[TRUNCATED: {hidden} entries over the limit not shown; use memory(action=remove, target='{}') to shrink the file.]",
                t.as_str()
            ));
        }
        let bar = "═".repeat(46);
        Some(format!(
            "{bar}\n{} [{}]\n{bar}\n{body}",
            t.title(),
            usage_pct(used, limit),
        ))
    }

    /// Le texte du fichier tel que [`MemoryStore::write_entries`] l'écrit (entrées nettoyées, séparées
    /// par [`ENTRY_DELIMITER`]) ; fichier absent : texte vide. C'est ce que l'éditeur de l'app lit.
    pub fn read_text(&self, target: MemoryTarget) -> Result<String, MemoryRefusal> {
        if !self.limits.enabled(target) {
            return Err(MemoryRefusal::msg(format!(
                "target {} is disabled",
                target.as_str()
            )));
        }
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        self.read_entries(target)
            .map(|e| e.join(ENTRY_DELIMITER))
            .map_err(|e| MemoryRefusal::msg(format!("cannot read {}: {e}", target.file_name())))
    }

    /// Remplace tout le fichier par `text` (l'éditeur de l'app) : entrées nettoyées, vides et doubles
    /// retirées, mêmes refus que [`MemoryStore::apply`] (cible désactivée, motif de menace) et même
    /// plafond (un texte qui ne grossit pas le fichier passe, même au-dessus : nettoyage).
    pub fn replace_all(
        &self,
        target: MemoryTarget,
        text: &str,
    ) -> Result<MemoryOutcome, MemoryRefusal> {
        if !self.limits.enabled(target) {
            return Err(MemoryRefusal::msg(format!(
                "target {} is disabled",
                target.as_str()
            )));
        }
        let mut entries: Vec<String> = Vec::new();
        for e in parse_entries(text.strip_prefix('\u{FEFF}').unwrap_or(text)) {
            let c = checked(&e)?;
            if !entries.contains(&c) {
                entries.push(c);
            }
        }
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let before = self
            .read_entries(target)
            .map_err(|e| MemoryRefusal::msg(format!("cannot read {}: {e}", target.file_name())))?;
        let limit = self.limits.limit(target);
        let n = joined_chars(&entries);
        if n > limit && n > joined_chars(&before) {
            return Err(MemoryRefusal {
                error: format!(
                    "{} is full ({n}/{limit} chars); shorten the text",
                    target.as_str()
                ),
                usage: Some(format!(
                    "{}/{}",
                    thousands(joined_chars(&before)),
                    thousands(limit)
                )),
                current_entries: None,
            });
        }
        if entries != before {
            self.write_entries(target, &entries).map_err(|e| {
                MemoryRefusal::msg(format!("cannot write {}: {e}", target.file_name()))
            })?;
        }
        Ok(MemoryOutcome {
            usage: usage_pct(n, limit),
            entry_count: entries.len(),
        })
    }

    /// Applique le lot en bloc (tout ou rien) contre le plafond du résultat final.
    pub fn apply(
        &self,
        target: MemoryTarget,
        ops: Vec<MemoryOp>,
    ) -> Result<MemoryOutcome, MemoryRefusal> {
        if !self.limits.enabled(target) {
            return Err(MemoryRefusal::msg(format!(
                "target {} is disabled",
                target.as_str()
            )));
        }
        if ops.len() > MAX_OPERATIONS {
            return Err(MemoryRefusal::msg(format!(
                "at most {MAX_OPERATIONS} operations per call"
            )));
        }
        let _g = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries = self
            .read_entries(target)
            .map_err(|e| MemoryRefusal::msg(format!("cannot read {}: {e}", target.file_name())))?;
        let before = entries.clone();
        for op in ops {
            if let Err(mut r) = apply_op(&mut entries, op) {
                if r.error.starts_with("old_text matches") || r.error.starts_with("old_text occurs")
                {
                    r.usage = Some(format!(
                        "{}/{}",
                        thousands(joined_chars(&before)),
                        thousands(self.limits.limit(target))
                    ));
                    r.current_entries = Some(before);
                }
                return Err(r);
            }
        }
        let limit = self.limits.limit(target);
        let n = joined_chars(&entries);
        // Un lot qui ne fait pas grossir le total passe, même au-dessus du plafond (nettoyage).
        if n > limit && n > joined_chars(&before) {
            return Err(MemoryRefusal {
                error: format!(
                    "{} is full ({n}/{limit} chars); remove or shorten entries in the same call",
                    target.as_str()
                ),
                usage: Some(format!(
                    "{}/{}",
                    thousands(joined_chars(&before)),
                    thousands(limit)
                )),
                current_entries: Some(before),
            });
        }
        if entries != before {
            self.write_entries(target, &entries).map_err(|e| {
                MemoryRefusal::msg(format!("cannot write {}: {e}", target.file_name()))
            })?;
        }
        Ok(MemoryOutcome {
            usage: usage_pct(n, limit),
            entry_count: entries.len(),
        })
    }
}

fn checked(content: &str) -> Result<String, MemoryRefusal> {
    let c = content.trim();
    if c.is_empty() {
        return Err(MemoryRefusal::msg("content is required for add and patch"));
    }
    let f = content_findings(c);
    if !f.is_empty() {
        return Err(MemoryRefusal::msg(format!(
            "content rejected: {}",
            f.join(", ")
        )));
    }
    Ok(c.to_owned())
}

/// Index de l'unique entrée visée ; une entrée égale à `old` l'emporte sur les sous-chaînes.
fn find_one(entries: &[String], old: &str) -> Result<usize, MemoryRefusal> {
    if old.trim().is_empty() {
        return Err(MemoryRefusal::msg(
            "old_text is required for patch and remove",
        ));
    }
    let exact: Vec<usize> = (0..entries.len()).filter(|&i| entries[i] == old).collect();
    let hits = if exact.is_empty() {
        (0..entries.len())
            .filter(|&i| entries[i].contains(old))
            .collect()
    } else {
        exact
    };
    match hits.as_slice() {
        [] => Err(MemoryRefusal::msg("old_text matches no entry")),
        [i] => Ok(*i),
        many => {
            if many.iter().all(|&i| entries[i] == entries[many[0]]) {
                Ok(many[0])
            } else {
                Err(MemoryRefusal::msg("old_text matches more than one entry"))
            }
        }
    }
}

fn apply_op(entries: &mut Vec<String>, op: MemoryOp) -> Result<(), MemoryRefusal> {
    match op {
        MemoryOp::Add { content } => {
            let c = checked(&content)?;
            if !entries.contains(&c) {
                entries.push(c);
            }
        }
        MemoryOp::Patch { old_text, content } => {
            if content.trim().is_empty() {
                return Err(MemoryRefusal::msg("content is required for add and patch"));
            }
            let i = find_one(entries, &old_text)?;
            if entries[i].matches(&old_text).count() > 1 {
                return Err(MemoryRefusal::msg(
                    "old_text occurs more than once in the entry",
                ));
            }
            let patched = entries[i].replacen(&old_text, &content, 1);
            entries[i] = checked(&patched)?;
        }
        MemoryOp::Replace { old_text, content } => {
            if content.trim().is_empty() {
                return Err(MemoryRefusal::msg(
                    "content is required for add, patch and replace",
                ));
            }
            let i = find_one(entries, &old_text)?;
            entries[i] = checked(&content)?;
        }
        MemoryOp::Remove { old_text } => {
            let i = find_one(entries, &old_text)?;
            entries.remove(i);
        }
    }
    Ok(())
}
