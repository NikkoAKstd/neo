//! Search in the documents of a folder (`search_files`, target `documents`): PDF, Word, Excel, PowerPoint,
//! EPUB and notes. The answer is a list of passages, best first, each with the place it comes from (page,
//! slide, line), so that the agent can cite it.
//!
//! There is no index to keep up to date: a document is read the first time it is searched and its text is
//! kept in memory under the identity of the file (inode, size, times), so a changed file is read again. What a
//! caller may search is decided before, by the walk that lists the files; this module opens nothing.
//!
//! The server may add a second ranking, by meaning (`near`): it has the model and the vectors, this module has the
//! text. [`list`] and [`texts`] give it what it needs, [`search`] merges both rankings.
//!
//! A document is untrusted: it is parsed by `docs`, under its limits, on a thread of its own.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::{docs, ocr};

/// Documents looked at by one search.
pub const DOCUMENTS_MAX: usize = 1000;
/// Which files are documents, as a glob of `search_files`.
pub const GLOB: &str =
    "*.{pdf,PDF,docx,DOCX,xlsx,XLSX,pptx,PPTX,epub,EPUB,md,MD,markdown,txt,TXT,rst,org,csv,CSV}";
/// Largest document read.
pub const BYTES_MAX: u64 = 32 * 1024 * 1024;
/// How long one search waits for documents never read before; the others are ready at the next one.
const PATIENCE: Duration = Duration::from_secs(20);
/// Documents parsed at the same time, and how long one may take before it is given up.
const READERS: usize = 3;
const STUCK: Duration = Duration::from_secs(90);
const STUCK_MAX: usize = 8;
/// Text kept in memory, all folders together.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
/// A passage: closed at the first line end past `PASSAGE`, never longer than `PASSAGE_MAX`.
const PASSAGE: usize = 900;
const PASSAGE_MAX: usize = 1500;
const LIMIT: usize = 8;
const LIMIT_MAX: usize = 30;

/// A file that may be searched.
pub struct Source<'a> {
    /// As shown to the model.
    pub name: String,
    /// The identity of its content.
    pub key: String,
    pub read: Box<dyn Fn() -> Result<Vec<u8>, String> + 'a>,
}

struct Passage {
    /// What the vectors of the server are kept under: the beginning of the SHA-256 of the text.
    id: u64,
    /// `p. 12`, `slide 3`; empty when the document has no such division.
    place: String,
    /// Line in what `read_file` shows of the document.
    line: usize,
    text: String,
    words: usize,
    /// Terms (hashed) and how often they come, sorted.
    terms: Vec<(u64, u16)>,
}

#[derive(Default)]
struct Document {
    passages: Vec<Passage>,
    /// Why it has no text.
    problem: Option<String>,
}

impl Document {
    fn weight(&self) -> usize {
        let all = self.passages.iter();
        all.map(|p| p.text.len() + p.terms.len() * 16 + 96)
            .sum::<usize>()
            + 256
    }
}

enum Slot {
    Reading(Instant),
    /// Its scanned pages are being read, one at a time for the whole machine: minutes for a book.
    Scanning,
    Ready(Arc<Document>),
}

#[derive(Default)]
struct Shelf {
    slots: HashMap<String, (Slot, u64)>,
    clock: u64,
}

static SHELF: LazyLock<Mutex<Shelf>> = LazyLock::new(Mutex::default);
static READ: Condvar = Condvar::new();

fn shelf() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shelf {
    /// The document, or `None` while it is being read.
    fn get(&mut self, key: &str) -> Option<Option<Arc<Document>>> {
        self.clock += 1;
        let (slot, used) = self.slots.get_mut(key)?;
        *used = self.clock;
        Some(match slot {
            Slot::Ready(d) => Some(d.clone()),
            Slot::Reading(since) if since.elapsed() > STUCK => Some(Arc::new(Document {
                problem: Some("it takes too long to read".into()),
                ..Document::default()
            })),
            Slot::Reading(_) | Slot::Scanning => None,
        })
    }

    fn put(&mut self, key: String, slot: Slot) {
        self.clock += 1;
        self.slots.insert(key, (slot, self.clock));
        let weight = |s: &Slot| match s {
            Slot::Ready(d) => d.weight(),
            Slot::Reading(_) | Slot::Scanning => 0,
        };
        let mut total: usize = self.slots.values().map(|(s, _)| weight(s)).sum();
        while total > KEPT_BYTES {
            let ready = self.slots.iter().filter(|(_, (s, _))| weight(s) > 0);
            let Some(oldest) = ready.min_by_key(|(_, (_, used))| *used) else {
                break;
            };
            let oldest = oldest.0.clone();
            total -= self.slots.remove(&oldest).map_or(0, |(s, _)| weight(&s));
        }
    }

    /// Readers at work, and those that will never end.
    fn readers(&self) -> (usize, usize) {
        let since = self.slots.values().filter_map(|(s, _)| match s {
            Slot::Reading(since) => Some(since.elapsed() > STUCK),
            Slot::Ready(_) | Slot::Scanning => None,
        });
        since.fold((0, 0), |(on, stuck), over| {
            if over {
                (on, stuck + 1)
            } else {
                (on + 1, stuck)
            }
        })
    }
}

/// Lowercase, without accents: `Échéance` and `echeance` are the same word.
fn fold(c: char, out: &mut String) {
    for c in c.to_lowercase() {
        out.push_str(match c {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => "a",
            'ç' => "c",
            'é' | 'è' | 'ê' | 'ë' => "e",
            'í' | 'ì' | 'î' | 'ï' => "i",
            'ñ' => "n",
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => "o",
            'ú' | 'ù' | 'û' | 'ü' => "u",
            'ý' | 'ÿ' => "y",
            'œ' => "oe",
            'æ' => "ae",
            'ß' => "ss",
            'ﬁ' => "fi",
            'ﬂ' => "fl",
            // A combining accent after its letter, as some PDF write it.
            '\u{300}'..='\u{36f}' => "",
            c => {
                out.push(c);
                continue;
            }
        });
    }
}

/// `facture`, `factures`, `facturation` → `factur`: enough for French and English.
fn stem(w: &str) -> &str {
    const ENDINGS: [&str; 17] = [
        "ements", "ations", "ement", "ation", "ments", "ings", "ment", "ing", "ees", "ers", "ed",
        "ee", "es", "er", "s", "x", "e",
    ];
    if w.bytes().any(|b| b.is_ascii_digit()) {
        return w;
    }
    let cut = ENDINGS.iter().find_map(|e| {
        let rest = w.strip_suffix(e)?;
        (rest.chars().count() >= 4).then_some(rest)
    });
    cut.unwrap_or(w)
}

fn is_ideograph(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}')
}

fn words(text: &str) -> Vec<String> {
    let (mut out, mut word) = (Vec::new(), String::new());
    let mut end = |word: &mut String| {
        if word.chars().count() > 1 || word.bytes().any(|b| b.is_ascii_digit()) {
            out.push(stem(word).to_owned());
        }
        word.clear();
    };
    for c in text.chars() {
        if is_ideograph(c) {
            // No space between words: each sign is one.
            end(&mut word);
            word.push(c);
            word.push(c);
            end(&mut word);
        } else if c.is_alphanumeric() || ('\u{300}'..='\u{36f}').contains(&c) {
            fold(c, &mut word);
        } else {
            end(&mut word);
        }
    }
    end(&mut word);
    out
}

fn hash(word: &str) -> u64 {
    let mut h = DefaultHasher::new();
    word.hash(&mut h);
    h.finish()
}

fn id_of(text: &str) -> u64 {
    let digest = Sha256::digest(text.as_bytes());
    digest
        .iter()
        .take(8)
        .fold(0, |id, b| (id << 8) | u64::from(*b))
}

fn passage(place: &str, line: usize, text: &str) -> Option<Passage> {
    let text = text.trim_end();
    let found = words(text);
    if found.is_empty() {
        return None;
    }
    let mut count: HashMap<u64, u16> = HashMap::new();
    for w in &found {
        let n = count.entry(hash(w)).or_default();
        *n = n.saturating_add(1);
    }
    let mut terms: Vec<_> = count.into_iter().collect();
    terms.sort_unstable();
    Some(Passage {
        id: id_of(text),
        place: place.to_owned(),
        line,
        text: text.to_owned(),
        words: found.len(),
        terms,
    })
}

/// The place a marker of `docs` opens: `--- page 12 ---`.
fn marker(line: &str) -> Option<String> {
    let inside = line.strip_prefix("--- ")?.strip_suffix(" ---")?;
    Some(match inside.split_once(' ') {
        Some(("page", n)) => format!("p. {n}"),
        _ => inside.to_owned(),
    })
}

/// Cuts a text into passages. `first`: the line of `read_file` its first line is on. `marked`: the text has the
/// markers of `docs`; a note may hold a line of the same form, which is only text there.
fn cut(text: &str, first: usize, marked: bool) -> Vec<Passage> {
    let mut out = Vec::new();
    let (mut place, mut from, mut held) = (String::new(), first, String::new());
    for (i, line) in text.lines().enumerate() {
        let at = first + i;
        if let Some(next) = marked.then(|| marker(line)).flatten() {
            out.extend(passage(&place, from, &held));
            held.clear();
            (place, from) = (next, at + 1);
            continue;
        }
        let heading = !marked && line.starts_with('#');
        if held.len() >= PASSAGE || (heading && !held.trim().is_empty()) {
            out.extend(passage(&place, from, &held));
            held.clear();
        }
        if held.trim().is_empty() {
            held.clear();
            from = at;
        }
        let mut rest = line;
        while held.len() + rest.len() > PASSAGE_MAX {
            let mut end = PASSAGE_MAX.saturating_sub(held.len()).min(rest.len());
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            // At a space when there is one, not in the middle of a word.
            let end = rest[..end].rfind(' ').map_or(end, |s| s + 1);
            held.push_str(&rest[..end]);
            rest = &rest[end..];
            out.extend(passage(&place, from, &held));
            held.clear();
            from = at;
            if end == 0 && rest.len() > PASSAGE_MAX {
                continue;
            }
        }
        held.push_str(rest);
        held.push('\n');
    }
    out.extend(passage(&place, from, &held));
    out
}

/// `scanning` is told when the pages of the document are images, which takes long.
fn read(data: &[u8], scanning: &dyn Fn()) -> Document {
    let problem = |why: &str| Document {
        problem: Some(why.to_owned()),
        ..Document::default()
    };
    let passages = match docs::detect(data) {
        // `read_file` puts one line of its own before the text.
        Some(kind) => match docs::extract_all(kind, data) {
            Ok(mut text) => {
                if text.contains(docs::SCAN) {
                    scanning();
                    text = loop {
                        let r = ocr::complete(text.clone(), data, Duration::from_secs(30));
                        if r.finished {
                            break r.text;
                        }
                    };
                }
                // What is said in place of a page is not in the document; the lines keep their number.
                let said = |l: &str| l.starts_with("[scanned page") || l.starts_with(docs::NO_TEXT);
                if text.lines().any(said) {
                    let kept = |l| if said(l) { "" } else { l };
                    text = text.lines().map(kept).collect::<Vec<_>>().join("\n");
                    if text.lines().all(|l| l.is_empty() || marker(l).is_some()) {
                        return problem("scanned images, without text");
                    }
                }
                cut(&text, 2, true)
            }
            Err(why) => return problem(&why),
        },
        None if data.contains(&0) => return problem("not a text"),
        None => cut(&String::from_utf8_lossy(data), 1, false),
    };
    Document {
        passages,
        problem: None,
    }
}

/// Starts to read `source` on a thread, which puts the document on the shelf.
fn start(source: &Source<'_>) {
    let data = match (source.read)() {
        Ok(d) => d,
        Err(why) => {
            let gone = Document {
                problem: Some(why),
                ..Document::default()
            };
            shelf().put(source.key.clone(), Slot::Ready(Arc::new(gone)));
            return;
        }
    };
    shelf().put(source.key.clone(), Slot::Reading(Instant::now()));
    let key = source.key.clone();
    let spawned = std::thread::Builder::new()
        .name("doc-index".into())
        .spawn(move || {
            let doc = std::panic::catch_unwind(|| {
                read(&data, &|| shelf().put(key.clone(), Slot::Scanning))
            })
            .unwrap_or_else(|_| Document {
                problem: Some("it could not be parsed".into()),
                ..Document::default()
            });
            shelf().put(key, Slot::Ready(Arc::new(doc)));
            READ.notify_all();
        });
    if spawned.is_err() {
        shelf().slots.remove(&source.key);
    }
}

/// The documents, in the order of `sources`; `None`: not read yet when patience ran out.
fn gather(
    sources: &[Source<'_>],
    patience: Duration,
    stopped: &dyn Fn() -> bool,
) -> Result<Vec<Option<Arc<Document>>>, String> {
    let end = Instant::now() + patience;
    let mut got: Vec<Option<Arc<Document>>> = vec![None; sources.len()];
    loop {
        if stopped() {
            return Err("the call was cancelled".into());
        }
        let mut waiting = false;
        for (i, s) in sources
            .iter()
            .enumerate()
            .filter(|(i, _)| got[*i].is_none())
            .collect::<Vec<_>>()
        {
            let there = shelf().get(&s.key);
            match there {
                Some(Some(doc)) => got[i] = Some(doc),
                Some(None) => waiting = true,
                None => {
                    let (on, stuck) = shelf().readers();
                    if on < READERS && stuck < STUCK_MAX {
                        start(s);
                    }
                    waiting = true;
                }
            }
        }
        let left = end.saturating_duration_since(Instant::now());
        if !waiting || left.is_zero() {
            return Ok(got);
        }
        let tick = left.min(Duration::from_millis(50));
        drop(READ.wait_timeout(shelf(), tick));
    }
}

/// `[contract.pdf, p. 12](docs/contract.pdf#page=12)`, ready to be copied into an answer.
fn citation(name: &str, p: &Passage) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    let label: String = file.chars().filter(|c| !matches!(c, '[' | ']')).collect();
    let target = percent(name);
    match (p.place.strip_prefix("p. "), p.place.is_empty()) {
        (Some(n), _) => format!("[{label}, p. {n}]({target}#page={n})"),
        (None, false) => format!("[{label}, {}]({target})", p.place),
        (None, true) => format!("[{label}]({target})"),
    }
}

/// A path as the target of a Markdown link.
fn percent(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '/' | '.' | '-' | '_' | '@' => out.push(c),
            c if c.is_alphanumeric() => out.push(c),
            c => {
                let mut b = [0; 4];
                for b in c.encode_utf8(&mut b).bytes() {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
        }
    }
    out
}

fn many(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Articles, pronouns and link words of French and English, without accents.
const SMALL: &str = "a an and are as at au aux avec be by ce ces cette comment dans de des did do does du elle \
    en est et for from has have how if il ils in is it its je la le les leur leurs mais mon ne nos notre nous of on \
    or ou our par pas pour qu quand que quel quelle quelles quels qui sa se ses si son sont sur the their to un une \
    vos votre vous was were what when where which who will with you your";

fn is_small(stemmed: &str) -> bool {
    static STEMS: std::sync::LazyLock<std::collections::HashSet<&str>> =
        std::sync::LazyLock::new(|| SMALL.split_whitespace().map(stem).collect());
    STEMS.contains(stemmed)
}

/// The documents, for the server: `[name, identity, place]` from the `from`-th one, as many as `room` bytes hold.
/// `next`: where to go on. Nothing is read.
pub fn list(sources: &[Source<'_>], from: usize, room: usize) -> Value {
    let rows = sources
        .iter()
        .map(|s| json!([s.name, identity(&s.key), identity(place_of(&s.key))]));
    let (rows, next) = page(rows, from, room);
    json!({"documents": rows, "next": next})
}

/// What of `rows` fits in `room` bytes from the `from`-th one (at least one), and where to go on.
fn page(
    rows: impl Iterator<Item = Value>,
    from: usize,
    room: usize,
) -> (Vec<Value>, Option<usize>) {
    let (mut out, mut used) = (Vec::new(), 200);
    for row in rows.skip(from) {
        used += row.to_string().len() + 1;
        if !out.is_empty() && used > room {
            let next = from + out.len();
            return (out, Some(next));
        }
        out.push(row);
    }
    (out, None)
}

/// The identity of a document as the server knows it: the names of files and sessions stay here.
fn identity(key: &str) -> String {
    let digest = Sha256::digest(key.as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The passages of one document, for the server: `[id, text]` from the `from`-th one, as many as `room` bytes hold.
/// `next`: where to go on. `late`: it is still being read.
pub fn texts(
    source: &Source<'_>,
    from: usize,
    room: usize,
    stopped: &dyn Fn() -> bool,
) -> Result<Value, String> {
    let read = gather(std::slice::from_ref(source), PATIENCE, stopped)?.pop();
    let Some(Some(doc)) = read else {
        return Ok(json!({"late": true}));
    };
    let rows = doc
        .passages
        .iter()
        .map(|p| json!([format!("{:016x}", p.id), p.text]));
    let (rows, next) = page(rows, from, room);
    Ok(json!({"identity": identity(&source.key), "passages": rows, "next": next}))
}

/// The key of a source ends with what changes when the document does: inode, size, time.
fn place_of(key: &str) -> &str {
    key.rsplitn(4, '\0').last().unwrap_or(key)
}

/// How much a rank counts when two rankings are merged: the first ones are close to each other, so that being well
/// placed in both is worth more than being first in one.
const MERGE: f64 = 60.0;
/// The first passages by words that stay first when they hold exactly what was asked.
const EXACT: usize = 3;

/// Merges the ranking by words (`hits`, best first) with the one by meaning. Someone who asks for a name or a number
/// wants the passages that hold it: the first of them stay before what only comes close.
fn merge<'a>(
    hits: Vec<Hit<'a>>,
    all: &[(usize, &'a Passage, Vec<f64>)],
    near: &[u64],
) -> Vec<Hit<'a>> {
    let meaning: HashMap<u64, usize> = near.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let at = |rank: usize| 1.0 / (MERGE + rank as f64);
    let mut seen: HashSet<(usize, usize, u64)> = HashSet::new();
    let mut out: Vec<Hit<'a>> = Vec::new();
    let mut exact = 0;
    for (rank, h) in hits.into_iter().enumerate() {
        seen.insert((h.doc, h.passage.line, h.passage.id));
        let score = if h.exact && exact < EXACT {
            exact += 1;
            // Above any sum of two ranks, in their order.
            (EXACT - exact + 1) as f64
        } else {
            at(rank) + meaning.get(&h.passage.id).map_or(0.0, |r| at(*r))
        };
        out.push(Hit { score, ..h });
    }
    for (doc, passage, _) in all {
        if let Some(rank) = meaning.get(&passage.id) {
            if seen.insert((*doc, passage.line, passage.id)) {
                out.push(Hit {
                    score: at(*rank),
                    doc: *doc,
                    passage,
                    exact: false,
                });
            }
        }
    }
    out
}

/// What of a question is a name or a number rather than a word: a setting, an option, a version, an acronym.
fn precise(query: &str) -> Vec<String> {
    let edge = |c: char| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '/' | '@' | '%');
    query
        .split_whitespace()
        .map(|w| w.trim_matches(edge))
        .filter(|w| {
            let capitals = w.chars().filter(|c| c.is_uppercase()).count();
            w.len() > 1
                && (capitals > 1
                    || w.starts_with('-')
                    || w.contains(|c: char| c.is_ascii_digit() || matches!(c, '_' | '/' | ':')))
        })
        .map(str::to_lowercase)
        .collect()
}

fn holds(text: &str, precise: &[String]) -> bool {
    if precise.is_empty() {
        return false;
    }
    let text = text.to_lowercase();
    precise.iter().all(|w| text.contains(w))
}

struct Hit<'a> {
    score: f64,
    doc: usize,
    passage: &'a Passage,
    /// It holds every word asked, or every name and number of the question as they are written.
    exact: bool,
}

/// The passages of `sources` that speak of `query`, best first (BM25), within `max_output` bytes. `near`: the passages
/// closest in meaning, best first, as the server ranked them; empty: words only.
pub fn search(
    query: &str,
    sources: &[Source<'_>],
    limit: Option<usize>,
    offset: usize,
    max_output: usize,
    near: &[u64],
    stopped: &dyn Fn() -> bool,
) -> Result<(String, bool), String> {
    let mut all = words(query);
    // Small words are everywhere: they count only when the question has nothing else.
    if all.iter().any(|w| !is_small(w)) {
        all.retain(|w| !is_small(w));
    }
    let mut asked: Vec<u64> = all.iter().map(|w| hash(w)).collect();
    asked.sort_unstable();
    asked.dedup();
    if asked.is_empty() {
        return Err("invalid arguments: `pattern` must hold the words to look for".into());
    }
    if sources.is_empty() {
        return Ok((
            "no document here (PDF, Word, Excel, PowerPoint, EPUB, Markdown, text, CSV)".into(),
            false,
        ));
    }
    let docs = gather(sources, PATIENCE, stopped)?;
    let late = docs.iter().filter(|d| d.is_none()).count();
    let mut problems = Vec::new();
    let mut read = 0;
    // Each passage with the count of every asked word, the name of its document included.
    let mut all: Vec<(usize, &Passage, Vec<f64>)> = Vec::new();
    for (i, doc) in docs.iter().enumerate() {
        let Some(doc) = doc else { continue };
        if let Some(why) = &doc.problem {
            problems.push(format!("{} ({why})", sources[i].name));
            continue;
        }
        read += 1;
        let named: HashSet<u64> = words(&sources[i].name).iter().map(|w| hash(w)).collect();
        for p in &doc.passages {
            let counts = asked.iter().map(|t| {
                let inside = p.terms.binary_search_by_key(t, |(h, _)| *h);
                inside.map_or(0.0, |k| f64::from(p.terms[k].1))
                    + if named.contains(t) { 0.5 } else { 0.0 }
            });
            all.push((i, p, counts.collect()));
        }
    }
    let total = all.len().max(1) as f64;
    let mean = all.iter().map(|(_, p, _)| p.words).sum::<usize>() as f64 / total;
    let idf: Vec<f64> = (0..asked.len())
        .map(|t| {
            let with = all.iter().filter(|(_, _, c)| c[t] > 0.0).count() as f64;
            (1.0 + (total - with + 0.5) / (with + 0.5)).ln()
        })
        .collect();
    let precise = precise(query);
    let mut hits: Vec<Hit<'_>> = all
        .iter()
        .filter_map(|(i, p, counts)| {
            let long = 0.25 + 0.75 * p.words as f64 / mean.max(1.0);
            let sum: f64 = counts
                .iter()
                .zip(&idf)
                .map(|(c, idf)| idf * c * 2.2 / (c + 1.2 * long))
                .sum();
            // A passage that answers the whole question goes before one that repeats a word of it.
            let share = counts.iter().filter(|c| **c > 0.0).count() as f64 / asked.len() as f64;
            (sum > 0.0).then_some(Hit {
                score: sum * (0.4 + 0.6 * share),
                doc: *i,
                passage: p,
                exact: share == 1.0 || holds(&p.text, &precise),
            })
        })
        .collect();
    let best = |a: &Hit<'_>, b: &Hit<'_>| {
        let place = |h: &Hit<'_>| (h.doc, h.passage.line);
        b.score
            .total_cmp(&a.score)
            .then_with(|| place(a).cmp(&place(b)))
    };
    hits.sort_by(best);
    if !near.is_empty() {
        hits = merge(hits, &all, near);
        hits.sort_by(best);
    }

    let mut tail = Vec::new();
    if late > 0 {
        tail.push(format!(
            "[{} still being read: search again in a moment for a complete answer]",
            many(late, "document")
        ));
    }
    if !problems.is_empty() {
        let shown = problems.len().min(10);
        let more = match problems.len() - shown {
            0 => String::new(),
            n => format!(", and {n} more"),
        };
        tail.push(format!(
            "[not readable: {}{more}]",
            problems[..shown].join(", ")
        ));
    }
    let tail = tail.join("\n");
    let limit = limit.unwrap_or(LIMIT).clamp(1, LIMIT_MAX);
    let page: Vec<_> = hits.iter().skip(offset).take(limit).collect();
    if page.is_empty() {
        let mut out = match hits.len() {
            0 => format!(
                "nothing about this in {}: try other words, or synonyms",
                many(read, "document")
            ),
            n => format!("no more passages ({n} in all)"),
        };
        if !tail.is_empty() {
            out = format!("{out}\n{tail}");
        }
        return Ok((out, late > 0));
    }
    let mut out = format!(
        "[{} found in {}; in your answer, cite the source of each fact by copying its link]\n",
        many(hits.len(), "passage"),
        many(read, "document")
    );
    let room = max_output.saturating_sub(tail.len() + 160);
    let mut shown = 0;
    for h in page {
        let (name, p) = (&sources[h.doc].name, h.passage);
        let block = format!(
            "\n{}. {} (read_file line {})\n{}\n",
            offset + shown + 1,
            citation(name, p),
            p.line,
            p.text
        );
        if shown > 0 && out.len() + block.len() > room {
            break;
        }
        out.push_str(&block);
        shown += 1;
    }
    let next = offset + shown;
    if next < hits.len() {
        out.push_str(&format!("\n[more: offset={next}]"));
    }
    if !tail.is_empty() {
        out.push('\n');
        out.push_str(&tail);
    }
    Ok((out, next < hits.len() || late > 0))
}

/// Whether `path` is worth searching: neither hidden nor what a build or a package manager put there.
pub fn wanted(path: &str) -> bool {
    path.split('/').all(|c| {
        !c.starts_with('.')
            && !matches!(
                c,
                "node_modules" | "target" | "vendor" | "dist" | "venv" | "__pycache__"
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source<'a>(name: &str, text: &'a [u8]) -> Source<'a> {
        Source {
            name: name.into(),
            key: format!("{name}:{}", hash(&String::from_utf8_lossy(text))),
            read: Box::new(move || Ok(text.to_vec())),
        }
    }

    fn find(query: &str, sources: &[Source<'_>]) -> String {
        search(query, sources, None, 0, 60_000, &[], &|| false)
            .unwrap()
            .0
    }

    #[test]
    fn words_meet_whatever_their_accents_and_endings() {
        assert_eq!(words("Échéances"), words("echeance"));
        assert_eq!(words("E\u{301}che\u{301}ance"), words("échéance"));
        assert_eq!(words("factures facturation"), ["factur", "factur"]);
        assert_eq!(words("l'œuvre n° 12"), ["oeuvr", "12"]);
        assert_eq!(words("契約"), ["契契", "約約"]);
        assert_eq!(words("A4S2"), ["a4s2"]);
    }

    #[test]
    fn small_words_bring_no_passage_unless_they_are_the_whole_question() {
        let docs = [
            source("a.md", b"Le bail de la maison."),
            source("b.md", b"Le pr\xc3\xa9avis."),
        ];
        let ask = |q| search(q, &docs, None, 0, 9000, &[], &|| false).unwrap().0;
        assert!(ask("le pr\u{e9}avis de la vente").starts_with("[1 passage found in 2"));
        assert!(ask("de la").starts_with("[1 passage found in 2"));
    }

    #[test]
    fn the_passage_that_answers_comes_first_with_a_link_to_copy() {
        let lease = b"# Bail\n\nLe loyer est de 900 euros.\n\n# Fin du bail\n\nLe pr\xc3\xa9avis est de trois mois.\n";
        let other = b"Le bail, le bail, le bail : rien sur la fin.\n";
        let docs = [
            source("notes/bail mars.md", lease),
            source("divers.txt", other),
        ];
        let out = find("préavis de fin du bail", &docs);
        let first = out.lines().nth(2).unwrap();
        assert_eq!(
            first,
            "1. [bail mars.md](notes/bail%20mars.md) (read_file line 5)"
        );
        assert!(out.contains("trois mois"), "{out}");
        assert!(find("loyer", &docs).contains("1 passage found in 2 documents"));
        assert!(find("tracteur", &docs).starts_with("nothing about this in 2 documents"));
        assert!(search("? !", &docs, None, 0, 1000, &[], &|| false).is_err());
    }

    #[test]
    fn pages_are_followed_and_a_note_cannot_pretend_to_have_some() {
        let text = "--- page 1 ---\nIntro\n--- page 2 ---\nLa garantie dure deux ans.\n";
        let got = cut(text, 2, true);
        let seen: Vec<_> = got.iter().map(|p| (p.place.as_str(), p.line)).collect();
        assert_eq!(seen, [("p. 1", 3), ("p. 2", 5)]);
        assert_eq!(
            citation("a/b(1).pdf", &got[1]),
            "[b(1).pdf, p. 2](a/b%281%29.pdf#page=2)"
        );
        assert_eq!(cut(text, 1, false).len(), 1);
    }

    #[test]
    fn long_texts_are_cut_and_nothing_is_lost() {
        let line = "mot ".repeat(3000);
        let got = cut(&line, 1, false);
        assert!(got.iter().all(|p| p.text.len() <= PASSAGE_MAX));
        assert_eq!(got.iter().map(|p| p.words).sum::<usize>(), 3000);
        let solid = "x".repeat(5000);
        assert_eq!(
            cut(&solid, 1, false)
                .iter()
                .map(|p| p.text.len())
                .sum::<usize>(),
            5000
        );
        let many: String = (0..500).map(|i| format!("ligne numero {i}\n")).collect();
        let got = cut(&many, 1, false);
        assert!(got.len() > 5);
        assert!(got.iter().all(|p| p
            .text
            .starts_with(&format!("ligne numero {}\n", p.line - 1))));
    }

    #[test]
    fn what_cannot_be_read_is_said_and_the_page_goes_on() {
        let notes: Vec<Vec<u8>> = (0..12)
            .map(|i| format!("réunion {i}").into_bytes())
            .collect();
        let mut docs: Vec<_> = notes
            .iter()
            .enumerate()
            .map(|(i, t)| source(&format!("n{i}.md"), t))
            .collect();
        docs.push(source("photo.txt", b"a\0b"));
        docs.push(Source {
            name: "gone.md".into(),
            key: "gone".into(),
            read: Box::new(|| Err("no such file".into())),
        });
        let (out, more) = search("réunion", &docs, None, 0, 60_000, &[], &|| false).unwrap();
        assert!(more && out.contains("[more: offset=8]"), "{out}");
        assert!(out.contains("photo.txt (not a text), gone.md (no such file)"));
        let (out, more) = search("réunion", &docs, None, 8, 60_000, &[], &|| false).unwrap();
        assert!(!more && out.contains("\n12. "), "{out}");
        // The output keeps to its room, and still gives something.
        let (out, more) = search("réunion", &docs, None, 0, 300, &[], &|| false).unwrap();
        assert!(more && out.len() < 500, "{out}");
        assert!(search("réunion", &docs, None, 0, 300, &[], &|| true).is_err());
    }

    #[test]
    fn a_second_ranking_adds_what_words_miss() {
        let docs = [
            source("leave.md", b"Annual leave: 25 days a year."),
            source("time.md", b"Time off the clock is not paid. Time is time."),
            source("printer.md", b"The printer is on the second floor."),
        ];
        let id = |doc: usize| {
            let got = texts(&docs[doc], 0, 9000, &|| false).unwrap();
            assert!(got["next"].is_null() && got["late"].is_null());
            u64::from_str_radix(got["passages"][0][0].as_str().unwrap(), 16).unwrap()
        };
        assert!(!find("time off", &docs).contains("leave.md"));
        let near = [id(0), id(1), 7];
        let ask = |q| search(q, &docs, None, 0, 9000, &near, &|| false).unwrap().0;
        let both = ask("time off");
        assert!(both.starts_with("[2 passages found"), "{both}");
        assert!(both.contains("leave.md") && !both.contains("printer.md"));
        // Nothing by words: the meaning alone, in its order.
        let far = ask("holiday");
        assert!(far.find("leave.md") < far.find("time.md"), "{far}");
    }

    #[test]
    fn a_document_is_given_in_pieces() {
        let many: String = (0..500).map(|i| format!("ligne numero {i}\n")).collect();
        let doc = source("long.txt", many.as_bytes());
        let (mut from, mut text) = (0, String::new());
        loop {
            let got = texts(&doc, from, 3000, &|| false).unwrap();
            assert!(got.to_string().len() <= 3000);
            for p in got["passages"].as_array().unwrap() {
                text.push_str(p[1].as_str().unwrap());
                text.push('\n');
            }
            match got["next"].as_u64() {
                Some(n) => from = n as usize,
                None => break,
            }
        }
        assert_eq!(text, many);
        let all = list(&[doc], 0, 9000);
        assert_eq!(all["documents"][0][0], "long.txt");
        assert!(!all.to_string().contains("numero"));
    }

    #[test]
    fn hidden_and_generated_folders_are_left_out() {
        assert!(wanted("docs/contrat.pdf") && wanted("a.md"));
        for no in [
            ".git/x.md",
            "web/node_modules/p/README.md",
            "a/.cache/b.txt",
        ] {
            assert!(!wanted(no), "{no}");
        }
    }
}
