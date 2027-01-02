//! `GET /api/office/word-styles`, `/api/office/powerpoint-theme` and `/api/office/excel-theme` (#184): the styles of the
//! company's Word template and the theme of its PowerPoint and Excel ones, for the files the web page makes. The
//! templates are `<data folder>/templates/word.docx`, `powerpoint.pptx` and `excel.xlsx` (a `.dotx`, `.potx` or `.xltx`
//! under those names); only these parts are read.

use std::io::Read;
use std::path::Path;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use super::settings::authed;
use crate::app::AppState;

/// A template and the part read in it stay small.
const MAX_TEMPLATE: u64 = 5 * 1024 * 1024;
const MAX_PART: u64 = 1024 * 1024;

/// A part of a template: its file in `templates`, the entry in it, and how that entry ends.
struct Part(&'static str, &'static str, &'static str);
const WORD_STYLES: Part = Part("word.docx", "word/styles.xml", "</w:styles>");
const POWERPOINT_THEME: Part = Part("powerpoint.pptx", "ppt/theme/theme1.xml", "</a:theme>");
const EXCEL_THEME: Part = Part("excel.xlsx", "xl/theme/theme1.xml", "</a:theme>");

/// The part of the template under `home`, or `None` (no template, or not a file of that kind).
fn read(home: &Path, Part(file, name, end): &Part) -> Option<String> {
    let path = home.join("templates").join(file);
    if std::fs::metadata(&path).ok()?.len() > MAX_TEMPLATE {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let entry = zip.by_name(name).ok()?;
    let mut out = String::new();
    entry.take(MAX_PART).read_to_string(&mut out).ok()?;
    out.contains(end).then_some(out)
}

async fn part(app: AppState, headers: HeaderMap, part: Part) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let home = app.db_path.parent().map(Path::to_path_buf);
    let found = tokio::task::spawn_blocking(move || read(&home.unwrap_or_default(), &part))
        .await
        .ok()
        .flatten();
    match found {
        Some(xml) => ([(header::CONTENT_TYPE, "application/xml")], xml).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(super) async fn word_styles(State(app): State<AppState>, headers: HeaderMap) -> Response {
    part(app, headers, WORD_STYLES).await
}

pub(super) async fn powerpoint_theme(State(app): State<AppState>, headers: HeaderMap) -> Response {
    part(app, headers, POWERPOINT_THEME).await
}

pub(super) async fn excel_theme(State(app): State<AppState>, headers: HeaderMap) -> Response {
    part(app, headers, EXCEL_THEME).await
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn only_one_part_of_a_template_is_read() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(read(home.path(), &WORD_STYLES), None);
        let dir = home.path().join("templates");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("word.docx"), "not a zip").unwrap();
        assert_eq!(read(home.path(), &WORD_STYLES), None);
        let file = std::fs::File::create(dir.join("word.docx")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("word/styles.xml", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"<w:styles></w:styles>").unwrap();
        zip.finish().unwrap();
        assert_eq!(
            read(home.path(), &WORD_STYLES).as_deref(),
            Some("<w:styles></w:styles>")
        );
        assert_eq!(read(home.path(), &POWERPOINT_THEME), None);
        let file = std::fs::File::create(dir.join("powerpoint.pptx")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file(
            "ppt/theme/theme1.xml",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"<a:theme></a:theme>").unwrap();
        zip.finish().unwrap();
        assert!(read(home.path(), &POWERPOINT_THEME).is_some());
        assert_eq!(read(home.path(), &EXCEL_THEME), None);
    }
}
