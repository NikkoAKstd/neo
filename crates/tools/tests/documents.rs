//! `read_file` on documents: PDF, Word, Excel, PowerPoint and EPUB come back as text,
//! judged on the bytes; bombs, garbage are refused without harming the daemon.
#![cfg(target_os = "linux")]

use std::io::Write;

use neo_tools::daemon::docs::{detect, extract, Kind};
use neo_tools::daemon::files::run_file_tool;
use neo_tools::daemon::workspace::{Stop, WorkspaceRoot};
use serde_json::{json, Value};

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut out));
        let opts = zip::write::SimpleFileOptions::default();
        for (n, c) in files {
            w.start_file(*n, opts).unwrap();
            w.write_all(c.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }
    out
}

fn docx() -> Vec<u8> {
    zip_of(&[(
        "word/document.xml",
        r#"<w:document xmlns:w="x"><w:body>
           <w:p><w:r><w:t>Hello</w:t></w:r><w:r><w:tab/><w:t>world &amp; co</w:t></w:r></w:p>
           <w:p><w:r><w:t>Second paragraph</w:t></w:r></w:p>
           <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B1</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
           </w:body></w:document>"#,
    )])
}

fn xlsx() -> Vec<u8> {
    zip_of(&[
        ("xl/workbook.xml", "<workbook/>"),
        (
            "xl/sharedStrings.xml",
            r#"<sst><si><t>name</t></si><si><t>Ada</t></si></sst>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet><sheetData>
               <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1"><v>42</v></c></row>
               <row r="2"><c r="A2" t="s"><v>1</v></c><c r="B2" t="inlineStr"><is><t>inline</t></is></c></row>
               </sheetData></worksheet>"#,
        ),
    ])
}

fn pptx() -> Vec<u8> {
    zip_of(&[
        ("ppt/presentation.xml", "<p/>"),
        (
            "ppt/slides/slide2.xml",
            r#"<s><a:p><a:r><a:t>Second</a:t></a:r></a:p></s>"#,
        ),
        (
            "ppt/slides/slide10.xml",
            r#"<s><a:p><a:r><a:t>Tenth</a:t></a:r></a:p></s>"#,
        ),
        (
            "ppt/slides/slide1.xml",
            r#"<s><a:p><a:r><a:t>First</a:t></a:r></a:p></s>"#,
        ),
    ])
}

fn epub() -> Vec<u8> {
    zip_of(&[
        ("mimetype", "application/epub+zip"),
        ("META-INF/container.xml", "<container/>"),
        (
            "OEBPS/ch1.xhtml",
            "<html><body><h1>Chapter One</h1><p>It was a dark night.</p></body></html>",
        ),
    ])
}

/// A one-page PDF with `text`, its cross-reference table computed.
fn pdf(text: &str) -> Vec<u8> {
    let content = format!("BT /F1 18 Tf 72 700 Td ({text}) Tj ET");
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn every_kind_is_recognised_on_its_bytes_and_read_as_text() {
    assert_eq!(detect(&docx()), Some(Kind::Docx));
    assert_eq!(detect(&xlsx()), Some(Kind::Xlsx));
    assert_eq!(detect(&pptx()), Some(Kind::Pptx));
    assert_eq!(detect(&epub()), Some(Kind::Epub));
    assert_eq!(detect(&pdf("x")), Some(Kind::Pdf));
    assert_eq!(detect(b"plain text"), None);
    assert_eq!(detect(&zip_of(&[("a.txt", "x")])), None);

    let t = extract(Kind::Docx, &docx()).unwrap();
    assert!(t.contains("Hello\tworld & co\nSecond paragraph\n"), "{t:?}");
    assert!(t.contains("A1\tB1"), "{t:?}");
    let t = extract(Kind::Xlsx, &xlsx()).unwrap();
    assert!(t.contains("name\t42\nAda\tinline"), "{t:?}");
    let t = extract(Kind::Pptx, &pptx()).unwrap();
    // Natural order: slide2 before slide10.
    let (a, b, c) = (
        t.find("First").unwrap(),
        t.find("Second").unwrap(),
        t.find("Tenth").unwrap(),
    );
    assert!(a < b && b < c, "{t:?}");
    let t = extract(Kind::Epub, &epub()).unwrap();
    assert!(
        t.contains("Chapter One") && t.contains("dark night"),
        "{t:?}"
    );
    let t = extract(Kind::Pdf, &pdf("Hello PDF")).unwrap();
    assert!(t.contains("Hello PDF"), "{t:?}");
}

fn read(root: &WorkspaceRoot, path: &str) -> (bool, String) {
    let o = run_file_tool(
        root,
        "s1",
        "read_file",
        json!({"path": path}),
        64 * 1024,
        &Stop::none(),
    );
    (o.ok, o.content)
}

fn put(root: &WorkspaceRoot, name: &str, bytes: &[u8]) {
    let ws = root.workspace("s1").unwrap();
    ws.write_atomic(name, bytes, &Stop::none()).unwrap();
}

#[test]
fn read_file_returns_numbered_lines_of_the_text_whatever_the_file_name() {
    let tmp = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&tmp.path().join("ws"), 64 << 20).unwrap();
    put(&root, "report.bin", &docx());
    let (ok, out) = read(&root, "report.bin");
    assert!(ok, "{out}");
    assert!(out.starts_with("1|[Word document: text extracted"), "{out}");
    assert!(out.contains("|Hello\tworld & co"), "{out}");
    // Pagination works on the extracted lines.
    let o = run_file_tool(
        &root,
        "s1",
        "read_file",
        json!({"path": "report.bin", "offset": 3, "limit": 1}),
        4096,
        &Stop::none(),
    );
    assert!(o.content.starts_with("3|"), "{}", o.content);
    // Plain binary is still refused, and says documents are read.
    put(&root, "blob", &[0u8, 1, 2, 3, 0, 0]);
    let (ok, m) = read(&root, "blob");
    assert!(!ok && m.contains("PDF, Word, Excel"), "{m}");
}

#[test]
fn garbage_and_bombs_are_refused_not_fatal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&tmp.path().join("ws"), 256 << 20).unwrap();
    // Looks like a PDF, is not.
    put(&root, "bad.pdf", b"%PDF-1.7\nnot really\n");
    let (ok, m) = read(&root, "bad.pdf");
    assert!(!ok && m.contains("could not be read"), "{m}");
    // A truncated archive with a Word entry name.
    let mut z = docx();
    z.truncate(z.len() / 2);
    put(&root, "cut.docx", &z);
    let (ok, _) = read(&root, "cut.docx");
    assert!(!ok);
    // A zip bomb: a 40 MiB entry of zeros (compresses to ~40 KiB) is cut, not inflated.
    let big = "0".repeat(40 << 20);
    let bomb = zip_of(&[("word/document.xml", &format!("<w:t>{big}</w:t>"))]);
    assert!(
        bomb.len() < 1 << 20,
        "the fixture must be small: {}",
        bomb.len()
    );
    put(&root, "bomb.docx", &bomb);
    let (ok, m) = read(&root, "bomb.docx");
    assert!(!ok, "{}", &m[..m.len().min(200)]);
    // The daemon-side code is still usable after all of that.
    put(&root, "ok.docx", &docx());
    assert!(read(&root, "ok.docx").0);
    let _ = Value::Null;
}

#[test]
fn references_are_decoded_in_the_text_of_a_document() {
    // quick-xml reports `&amp;` and `&#233;` as events of their own between pieces of text: none may be lost.
    let doc = zip_of(&[(
        "word/document.xml",
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
           <w:p><w:r><w:t>caf&#233; &lt;b&gt; &#x41;&amp;B &quot;q&quot; &apos;a&apos; end</w:t></w:r></w:p>
           <w:p><w:r><w:t>x&unknown;y</w:t></w:r></w:p>
           </w:body></w:document>"#,
    )]);
    let t = extract(Kind::Docx, &doc).unwrap();
    assert!(t.contains("caf\u{e9} <b> A&B \"q\" 'a' end\n"), "{t:?}");
    // An entity the format does not define gives nothing, and the rest of the text is kept.
    assert!(t.contains("xy\n"), "{t:?}");
}

fn find(root: &WorkspaceRoot, session: &str, args: Value) -> (bool, String) {
    let mut a = json!({"target": "documents"});
    for (k, v) in args.as_object().unwrap() {
        a[k] = v.clone();
    }
    let o = run_file_tool(root, session, "search_files", a, 64 * 1024, &Stop::none());
    (o.ok, o.content)
}

/// The number the documentation gives is the one that is searched.
#[test]
fn a_thousand_documents_are_searched() {
    let dir = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&dir.path().join("ws"), 64 << 20).unwrap();
    for i in 0..1000 {
        put(&root, &format!("n{i:04}.md"), b"Le bail");
    }
    put(&root, "n0999.md", b"Un tracteur");
    let ask = json!({"pattern": "tracteur"});
    let (ok, mut out) = find(&root, "s1", ask.clone());
    assert!(ok, "{out}");
    // A slow machine still reads some of them after the first answer.
    for _ in 0..20 {
        if out.contains("1 passage found in 1000 documents") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
        out = find(&root, "s1", ask.clone()).1;
    }
    assert!(out.contains("1 passage found in 1000 documents"), "{out}");
    assert!(!out.contains("only the first"), "{out}");
    put(&root, "n1000.md", b"Un tracteur");
    let (_, out) = find(&root, "s1", ask);
    assert!(out.contains("only the first 1000 documents"), "{out}");
}

#[test]
fn documents_are_searched_together_and_the_page_is_cited() {
    let dir = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&dir.path().join("ws"), 64 << 20).unwrap();
    put(
        &root,
        "contrat bail.pdf",
        &pdf("Le preavis est de trois mois"),
    );
    put(&root, "budget.xlsx", &xlsx());
    put(&root, "cours.pptx", &pptx());
    put(
        &root,
        "note.md",
        "# Réunion\nLe préavis a été évoqué.\n".as_bytes(),
    );
    put(&root, "main.rs", b"// preavis");
    put(&root, "scan.pdf", &pdf(""));

    let (ok, out) = find(&root, "s1", json!({"pattern": "durée des préavis en mois"}));
    assert!(ok, "{out}");
    let cited: Vec<_> = out.lines().filter(|l| l.contains("](")).collect();
    assert_eq!(
        cited,
        [
            "1. [contrat bail.pdf, p. 1](contrat%20bail.pdf#page=1) (read_file line 3)",
            "2. [note.md](note.md) (read_file line 1)",
        ],
        "{out}"
    );
    assert!(out.contains("Le preavis est de trois mois"), "{out}");
    assert!(
        out.contains("scan.pdf (scanned images, without text)"),
        "{out}"
    );
    // The line given is the one `read_file` shows.
    let (_, page) = read(&root, "contrat bail.pdf");
    let third = page.lines().nth(2).unwrap();
    assert!(third.contains("Le preavis"), "{page}");

    let (_, out) = find(&root, "s1", json!({"pattern": "Ada"}));
    assert!(out.contains("[budget.xlsx, sheet 1](budget.xlsx)"), "{out}");
    let (_, out) = find(
        &root,
        "s1",
        json!({"pattern": "préavis", "file_glob": "*.md"}),
    );
    assert!(out.starts_with("[1 passage found in 1 document;"), "{out}");
    let (_, out) = find(
        &root,
        "s1",
        json!({"pattern": "préavis", "path": "note.md"}),
    );
    assert!(out.contains("[note.md](note.md)"), "{out}");

    let name = json!({"pattern": "*.md", "target": "files", "path": "note.md"});
    let o = run_file_tool(&root, "s1", "search_files", name, 1000, &Stop::none());
    assert_eq!((o.ok, o.content.as_str()), (true, "note.md"));

    // A changed document is read again; another workspace sees nothing of this one.
    put(&root, "note.md", b"Rien d'autre.");
    put(&root, "contrat bail.pdf", &pdf("Le delai est de six mois"));
    let (_, out) = find(&root, "s1", json!({"pattern": "préavis"}));
    assert!(
        out.starts_with("nothing about this in 4 documents"),
        "{out}"
    );
    let (_, out) = find(&root, "s2", json!({"pattern": "délai"}));
    assert!(out.starts_with("no document here"), "{out}");

    let (ok, out) = find(&root, "s1", json!({"pattern": "x", "path": "../s2"}));
    assert!(!ok, "{out}");
    let bad = json!({"pattern": "x", "target": "books"});
    let o = run_file_tool(&root, "s1", "search_files", bad, 1000, &Stop::none());
    assert!(!o.ok && o.content.contains("documents"), "{}", o.content);
}

/// Two pages that are pictures (JPEG), made for this test: a lease, then its inventory.
const SCANNED: &[u8] = include_bytes!("fixtures/scan.pdf");

/// Whether the machine can read pictures; the rest of what these tests say does not depend on it.
fn can_read_scans() -> bool {
    match neo_tools::daemon::ocr::languages_here() {
        Ok(l) if l.contains("fra") => true,
        Ok(l) => {
            neo_testkit::skip(format!("tesseract has no French here ({l})"));
            false
        }
        Err(why) => {
            neo_testkit::skip(format!("reading scanned pages is not tested: {why}"));
            false
        }
    }
}

#[test]
fn scanned_pages_are_read_or_the_answer_says_what_to_install() {
    let text = extract(Kind::Pdf, SCANNED).unwrap();
    assert_eq!(text.matches("[scanned page: no text layer]").count(), 2);

    let tmp = tempfile::tempdir().unwrap();
    let root = WorkspaceRoot::open(&tmp.path().join("ws"), 256 << 20).unwrap();
    put(&root, "bail.pdf", SCANNED);
    let (ok, m) = read(&root, "bail.pdf");
    assert!(ok, "{m}");
    if !can_read_scans() {
        assert!(m.contains("to read them: "), "{m}");
        return;
    }
    assert!(
        m.contains("read by OCR, names and figures may be wrong: pages 1-2"),
        "{m}"
    );
    assert!(
        m.contains("--- page 1 ---") && m.contains("742 euros"),
        "{m}"
    );
    assert!(m.contains("--- page 2 ---") && m.contains("octobre"), "{m}");
    assert!(!m.contains("no text layer"), "{m}");

    // The search finds it, on its page.
    let mut out = String::new();
    for _ in 0..60 {
        out = find(&root, "s1", json!({"pattern": "chaudière révisée"})).1;
        if out.contains("](") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    assert!(out.contains("[bail.pdf, p. 2](bail.pdf#page=2)"), "{out}");
}

#[test]
fn what_is_not_read_yet_is_said_and_comes_with_the_next_call() {
    use neo_tools::daemon::ocr::complete;
    use std::time::Duration;
    if !can_read_scans() {
        return;
    }
    // Another document than the other test's: a comment at the end changes nothing to read.
    let mut data = SCANNED.to_vec();
    data.extend_from_slice(b"\n% twin\n");
    let text = extract(Kind::Pdf, SCANNED).unwrap();
    let first = complete(text.clone(), &data, Duration::ZERO);
    assert!(!first.finished);
    assert!(
        first
            .text
            .contains("[scanned pages 1-2 are still being read"),
        "{}",
        first.text
    );
    let then = complete(text, &data, Duration::from_secs(60));
    assert!(then.finished && then.scanned == "1-2");
    assert!(then.text.contains("742 euros") && !then.text.contains("still being read"));
}
