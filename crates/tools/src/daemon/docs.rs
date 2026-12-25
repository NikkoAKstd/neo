//! Text of a document for `read_file`: PDF, Word (.docx), Excel (.xlsx), PowerPoint
//! (.pptx) and EPUB. The kind is judged on the BYTES (never on the file name). The parsers are
//! memory-safe Rust and run under hard limits, because a document is untrusted input:
//!
//! - the file is at most 32 MiB (the caller's cap), an archive has at most 5 000 entries and
//!   each entry is read through a size limit (a zip bomb is cut, not inflated);
//! - a PDF is read up to 300 pages; one that needs a password is refused (only the empty user
//!   password, which is how such files open for everyone, is ever tried);
//! - the whole extraction runs on its own thread under a 20 s watchdog and a panic of a parser
//!   is an error of that call, never of the daemon; the text is at most 1 MiB;
//! - nothing is executed, fetched or opened: macros, links, embedded files and images are
//!   ignored, only text is read.

use std::io::{Cursor, Read};
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::Reader;

/// Longest extracted text, in bytes.
pub const TEXT_MAX: usize = 1024 * 1024;
const ENTRY_MAX: u64 = 16 * 1024 * 1024;
const ENTRIES_MAX: usize = 5000;
const PDF_PAGES_MAX: usize = 300;
const PARTS_MAX: usize = 500;
const WATCHDOG: Duration = Duration::from_secs(20);
/// The same for a search (`library`), which reads a book once and shows a passage of it.
const ALL_PAGES_MAX: usize = 3000;
const ALL_TEXT_MAX: usize = 8 * 1024 * 1024;
/// Starts the line that ends the text of a PDF without any, when its pages cannot be read either (`ocr`).
pub const NO_TEXT: &str = "[no text layer: this PDF is made of scanned images; to read them";
/// Stands for the text of a page that is an image.
pub const SCAN: &str = "[scanned page: no text layer]";

#[derive(Clone, Copy)]
struct Reach {
    pages: usize,
    text: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    Docx,
    Xlsx,
    Pptx,
    Epub,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Pdf => "PDF",
            Kind::Docx => "Word document",
            Kind::Xlsx => "Excel workbook",
            Kind::Pptx => "PowerPoint presentation",
            Kind::Epub => "EPUB book",
        }
    }
}

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

fn open_zip(data: &[u8]) -> Option<Zip<'_>> {
    if !data.starts_with(b"PK\x03\x04") {
        return None;
    }
    let z = zip::ZipArchive::new(Cursor::new(data)).ok()?;
    (z.len() <= ENTRIES_MAX).then_some(z)
}

/// What kind of document these bytes are, if any.
pub fn detect(data: &[u8]) -> Option<Kind> {
    if data.starts_with(b"%PDF-") {
        return Some(Kind::Pdf);
    }
    let z = open_zip(data)?;
    // `zip` 9: a name that cannot be decoded is an `Err` (it matches nothing).
    let names = || z.file_names().filter_map(Result::ok);
    let has = |n: &str| names().any(|f| f == n);
    if has("word/document.xml") {
        Some(Kind::Docx)
    } else if has("xl/workbook.xml") {
        Some(Kind::Xlsx)
    } else if has("ppt/presentation.xml") {
        Some(Kind::Pptx)
    } else if has("META-INF/container.xml") && names().any(|f| f == "mimetype") {
        Some(Kind::Epub)
    } else {
        None
    }
}

/// The text of the document, or why it cannot be read. Blocking: call it from a worker thread.
pub fn extract(kind: Kind, data: &[u8]) -> Result<String, String> {
    let data = data.to_vec();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("doc-extract".into())
        .spawn(move || {
            let reach = Reach {
                pages: PDF_PAGES_MAX,
                text: TEXT_MAX,
            };
            let r = std::panic::catch_unwind(|| run(kind, &data, reach)).unwrap_or_else(|_| {
                Err("the document could not be parsed (parser failure)".into())
            });
            let _ = tx.send(r);
        })
        .map_err(|_| "the document reader could not start".to_owned())?;
    match rx.recv_timeout(WATCHDOG) {
        Ok(r) => r.map(cap_text),
        Err(_) => Err(format!(
            "the document took more than {} s to read and was abandoned",
            WATCHDOG.as_secs()
        )),
    }
}

/// The text of the whole document, on the thread of the caller, who watches over it (time, panics).
pub(crate) fn extract_all(kind: Kind, data: &[u8]) -> Result<String, String> {
    let reach = Reach {
        pages: ALL_PAGES_MAX,
        text: ALL_TEXT_MAX,
    };
    run(kind, data, reach)
}

fn cap_text(mut t: String) -> String {
    if t.len() > TEXT_MAX {
        let mut end = TEXT_MAX;
        while !t.is_char_boundary(end) {
            end -= 1;
        }
        t.truncate(end);
        t.push_str("\n[text truncated at 1 MiB]");
    }
    t
}

fn run(kind: Kind, data: &[u8], reach: Reach) -> Result<String, String> {
    match kind {
        Kind::Pdf => pdf(data, reach),
        k => {
            let mut z = open_zip(data).ok_or("the archive could not be opened")?;
            match k {
                Kind::Docx => docx(&mut z, reach.text),
                Kind::Xlsx => xlsx(&mut z, reach.text),
                Kind::Pptx => pptx(&mut z, reach.text),
                _ => epub(&mut z, reach.text),
            }
        }
    }
}

fn pdf(data: &[u8], reach: Reach) -> Result<String, String> {
    let doc =
        lopdf::Document::load_mem(data).map_err(|_| "the PDF could not be read".to_owned())?;
    if doc.is_encrypted() {
        return Err("the PDF needs a password".into());
    }
    let pages = doc.get_pages();
    let total = pages.len();
    let (mut read, mut size) = (Vec::new(), 0);
    for (n, id) in pages.into_iter().take(reach.pages) {
        if size > reach.text {
            break;
        }
        let text = doc.extract_text(&[n]).unwrap_or_default();
        size += text.len();
        read.push((n, id, text));
    }
    // A page without text is blank, unless it shows an image; in a document without any text, every page is one
    // (some scanners draw the page another way).
    let none = read.iter().all(|(_, _, t)| t.trim().is_empty());
    let mut out = String::new();
    for (n, id, text) in read {
        let scan = text.trim().is_empty()
            && (none || doc.get_page_images(id).is_ok_and(|i| !i.is_empty()));
        let text = if scan { SCAN } else { text.trim_end() };
        out.push_str(&format!("--- page {n} ---\n{text}\n"));
    }
    if total > reach.pages {
        out.push_str(&format!("[{} more pages not read]\n", total - reach.pages));
    }
    Ok(out)
}

fn entry(z: &mut Zip<'_>, name: &str) -> Option<String> {
    let f = z.by_name(name).ok()?;
    if f.size() > ENTRY_MAX {
        return None;
    }
    let mut s = String::new();
    f.take(ENTRY_MAX).read_to_string(&mut s).ok()?;
    Some(s)
}

/// Names of the entries matching `prefix`/`suffix`, in natural order (slide2 before slide10).
fn parts(z: &Zip<'_>, prefix: &str, suffix: &str) -> Vec<String> {
    let mut v: Vec<String> = z
        .file_names()
        .filter_map(Result::ok)
        .filter(|n| n.starts_with(prefix) && n.ends_with(suffix))
        .map(std::borrow::Cow::into_owned)
        .collect();
    v.sort_by_key(|n| {
        let digits: String = n.chars().filter(char::is_ascii_digit).collect();
        (digits.parse::<u64>().unwrap_or(0), n.clone())
    });
    v.truncate(PARTS_MAX);
    v
}

fn local(e: &quick_xml::name::QName<'_>) -> String {
    e.local_name().as_ref().to_owned()
}

/// The text of a reference (`&amp;`, `&#233;`): since quick-xml 0.38 the reader reports them as events of their own
/// between the pieces of text, which no longer hold escapes. An unknown entity gives nothing.
fn reference(r: &quick_xml::events::BytesRef<'_>) -> String {
    quick_xml::escape::unescape(&format!("&{};", &**r))
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

fn attr(e: &quick_xml::events::BytesStart<'_>, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == key)
        .map(|a| a.value.into_owned())
}

fn docx(z: &mut Zip<'_>, max: usize) -> Result<String, String> {
    let xml = entry(z, "word/document.xml").ok_or("the document body could not be read")?;
    let mut r = Reader::from_str(&xml);
    let (mut out, mut in_t, mut in_cell) = (String::new(), false, 0usize);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => match local(&e.name()).as_str() {
                "t" => in_t = true,
                "tc" => in_cell += 1,
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                _ => {}
            },
            Ok(Event::Empty(e)) => match local(&e.name()).as_str() {
                "tab" => out.push('\t'),
                "br" | "cr" => out.push('\n'),
                _ => {}
            },
            Ok(Event::End(e)) => match local(&e.name()).as_str() {
                "t" => in_t = false,
                // A paragraph inside a table cell stays on the row's line.
                "p" if in_cell > 0 => out.push(' '),
                "p" => out.push('\n'),
                "tc" => {
                    in_cell = in_cell.saturating_sub(1);
                    let t = out.trim_end_matches(' ').len();
                    out.truncate(t);
                    out.push('\t');
                }
                "tr" => {
                    let t = out.trim_end_matches('\t').len();
                    out.truncate(t);
                    out.push('\n');
                }
                _ => {}
            },
            Ok(Event::Text(t)) if in_t => out.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if in_t => out.push_str(&reference(&r)),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        if out.len() > max * 2 {
            break;
        }
    }
    Ok(out)
}

fn shared_strings(z: &mut Zip<'_>) -> Vec<String> {
    let Some(xml) = entry(z, "xl/sharedStrings.xml") else {
        return Vec::new();
    };
    let mut r = Reader::from_str(&xml);
    let (mut v, mut cur, mut in_t) = (Vec::new(), String::new(), false);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) if local(&e.name()) == "t" => in_t = true,
            Ok(Event::End(e)) => match local(&e.name()).as_str() {
                "t" => in_t = false,
                "si" => v.push(std::mem::take(&mut cur)),
                _ => {}
            },
            Ok(Event::Text(t)) if in_t => cur.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if in_t => cur.push_str(&reference(&r)),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        if v.len() > 200_000 {
            break;
        }
    }
    v
}

fn xlsx(z: &mut Zip<'_>, max: usize) -> Result<String, String> {
    let shared = shared_strings(z);
    let mut out = String::new();
    for (i, name) in parts(z, "xl/worksheets/sheet", ".xml")
        .into_iter()
        .enumerate()
    {
        let Some(xml) = entry(z, &name) else { continue };
        out.push_str(&format!("--- sheet {} ---\n", i + 1));
        let mut r = Reader::from_str(&xml);
        let (mut cell_type, mut in_v, mut in_t, mut val) =
            (String::new(), false, false, String::new());
        loop {
            match r.read_event() {
                Ok(Event::Start(e)) => match local(&e.name()).as_str() {
                    "c" => {
                        cell_type = attr(&e, "t").unwrap_or_default();
                        val.clear();
                    }
                    "v" => in_v = true,
                    "t" => in_t = true,
                    _ => {}
                },
                Ok(Event::End(e)) => match local(&e.name()).as_str() {
                    "v" => in_v = false,
                    "t" => in_t = false,
                    "c" => {
                        let shown = if cell_type == "s" {
                            val.trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| shared.get(i))
                                .cloned()
                                .unwrap_or_default()
                        } else {
                            val.clone()
                        };
                        out.push_str(&shown);
                        out.push('\t');
                    }
                    "row" => {
                        let t = out.trim_end_matches('\t').len();
                        out.truncate(t);
                        out.push('\n');
                    }
                    _ => {}
                },
                Ok(Event::Text(t)) if in_v || in_t => val.push_str(&t.xml10_content()),
                Ok(Event::GeneralRef(r)) if in_v || in_t => val.push_str(&reference(&r)),
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            if out.len() > max * 2 {
                break;
            }
        }
        if out.len() > max * 2 {
            break;
        }
    }
    Ok(out)
}

fn pptx(z: &mut Zip<'_>, max: usize) -> Result<String, String> {
    let mut out = String::new();
    for (i, name) in parts(z, "ppt/slides/slide", ".xml").into_iter().enumerate() {
        let Some(xml) = entry(z, &name) else { continue };
        out.push_str(&format!("--- slide {} ---\n", i + 1));
        let mut r = Reader::from_str(&xml);
        let mut in_t = false;
        loop {
            match r.read_event() {
                Ok(Event::Start(e)) if local(&e.name()) == "t" => in_t = true,
                Ok(Event::End(e)) => match local(&e.name()).as_str() {
                    "t" => in_t = false,
                    "p" => out.push('\n'),
                    _ => {}
                },
                Ok(Event::Text(t)) if in_t => out.push_str(&t.xml10_content()),
                Ok(Event::GeneralRef(r)) if in_t => out.push_str(&reference(&r)),
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            if out.len() > max * 2 {
                break;
            }
        }
    }
    Ok(out)
}

fn epub(z: &mut Zip<'_>, max: usize) -> Result<String, String> {
    let mut names: Vec<String> = z
        .file_names()
        .filter_map(Result::ok)
        .filter(|n| {
            let l = n.to_ascii_lowercase();
            l.ends_with(".xhtml") || l.ends_with(".html") || l.ends_with(".htm")
        })
        .map(std::borrow::Cow::into_owned)
        .collect();
    names.sort();
    names.truncate(PARTS_MAX);
    let mut out = String::new();
    for n in names {
        let Some(html) = entry(z, &n) else { continue };
        let text = super::web::html::html_to_text(&html);
        if !text.trim().is_empty() {
            out.push_str(&format!("--- {n} ---\n{}\n", text.trim()));
        }
        if out.len() > max * 2 {
            break;
        }
    }
    Ok(out)
}
