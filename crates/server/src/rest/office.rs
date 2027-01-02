//! `GET /api/office/word-styles` (#184): the styles of the company's Word template, for the documents the web page
//! makes. The template is `<data folder>/templates/word.docx` (or `.dotx` under that name); only its styles are read.

use std::io::Read;
use std::path::Path;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use super::settings::authed;
use crate::app::AppState;

/// A template and its styles stay small.
const MAX_TEMPLATE: u64 = 5 * 1024 * 1024;
const MAX_STYLES: u64 = 1024 * 1024;

/// `word/styles.xml` of the template under `home`, or `None` (no template, or not a Word file).
fn styles(home: &Path) -> Option<String> {
    let path = home.join("templates").join("word.docx");
    if std::fs::metadata(&path).ok()?.len() > MAX_TEMPLATE {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let entry = zip.by_name("word/styles.xml").ok()?;
    let mut out = String::new();
    entry.take(MAX_STYLES).read_to_string(&mut out).ok()?;
    out.contains("</w:styles>").then_some(out)
}

pub(super) async fn word_styles(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let home = app.db_path.parent().map(Path::to_path_buf);
    let found = tokio::task::spawn_blocking(move || styles(&home.unwrap_or_default()))
        .await
        .ok()
        .flatten();
    match found {
        Some(xml) => ([(header::CONTENT_TYPE, "application/xml")], xml).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn only_the_styles_of_a_word_template_are_read() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(styles(home.path()), None);
        let dir = home.path().join("templates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("word.docx"), "not a zip").unwrap();
        assert_eq!(styles(home.path()), None);
        let file = std::fs::File::create(dir.join("word.docx")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("word/styles.xml", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"<w:styles></w:styles>").unwrap();
        zip.finish().unwrap();
        assert_eq!(
            styles(home.path()).as_deref(),
            Some("<w:styles></w:styles>")
        );
    }
}
