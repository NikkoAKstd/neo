//! Types de fichiers par EXTENSION et par OCTETS : les images des artefacts
//! (`/api/fs/read-data-url`, `/api/fs/download`) et les images que `vision_analyze` envoie à un
//! modèle.
//!
//! Règle de sécurité : un fichier de l'agent n'est jamais servi avec un type qui permet à un
//! navigateur d'exécuter son contenu. HTML, XHTML, SVG, XML et JavaScript sont « actifs » : leur
//! type de service est neutralisé (`application/octet-stream` pour un téléchargement, `text/plain`
//! dans une URL de données). Un fichier qui se dit image par son extension mais dont les octets
//! disent autre chose est servi `application/octet-stream` (jamais le type de l'extension).

/// Une image que `vision_analyze` accepte, reconnue par ses octets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageKind {
    pub fn mime(self) -> &'static str {
        match self {
            ImageKind::Png => "image/png",
            ImageKind::Jpeg => "image/jpeg",
            ImageKind::Gif => "image/gif",
            ImageKind::Webp => "image/webp",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            ImageKind::Png => "png",
            ImageKind::Jpeg => "jpg",
            ImageKind::Gif => "gif",
            ImageKind::Webp => "webp",
        }
    }
}

/// Le type d'image que disent les premiers octets (signatures), `None` pour tout le reste.
pub fn sniff_image(b: &[u8]) -> Option<ImageKind> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageKind::Png)
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageKind::Jpeg)
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some(ImageKind::Gif)
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some(ImageKind::Webp)
    } else {
        None
    }
}

/// Une vidéo que `video_generate` accepte, reconnue par ses octets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoKind {
    Mp4,
    Mov,
    Webm,
}

impl VideoKind {
    pub fn mime(self) -> &'static str {
        match self {
            VideoKind::Mp4 => "video/mp4",
            VideoKind::Mov => "video/quicktime",
            VideoKind::Webm => "video/webm",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            VideoKind::Mp4 => "mp4",
            VideoKind::Mov => "mov",
            VideoKind::Webm => "webm",
        }
    }
}

/// Le type de vidéo que disent les premiers octets (`ftyp` ISO/QuickTime, EBML Matroska/WebM).
pub fn sniff_video(b: &[u8]) -> Option<VideoKind> {
    if b.len() >= 12 && &b[4..8] == b"ftyp" {
        if &b[8..12] == b"qt  " {
            Some(VideoKind::Mov)
        } else {
            Some(VideoKind::Mp4)
        }
    } else if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some(VideoKind::Webm)
    } else {
        None
    }
}

/// Le type que disent les octets, pour les formats courants de pièces jointes.
pub fn sniff(b: &[u8]) -> Option<&'static str> {
    if let Some(k) = sniff_image(b) {
        return Some(k.mime());
    }
    let riff = |tag: &[u8]| b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == tag;
    if b.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else if b.starts_with(b"BM") && b.len() > 14 {
        Some("image/bmp")
    } else if b.starts_with(&[0, 0, 1, 0]) && b.len() > 6 {
        Some("image/x-icon")
    } else if riff(b"WAVE") {
        Some("audio/wav")
    } else if riff(b"AVI ") {
        Some("video/x-msvideo")
    } else if b.starts_with(b"OggS") {
        Some("audio/ogg")
    } else if b.starts_with(b"fLaC") {
        Some("audio/flac")
    } else if b.starts_with(b"ID3") || b.starts_with(&[0xFF, 0xFB]) || b.starts_with(&[0xFF, 0xF3])
    {
        Some("audio/mpeg")
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" {
        Some("video/mp4")
    } else if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some("video/webm")
    } else if b.starts_with(b"PK\x03\x04") {
        Some("application/zip")
    } else if b.starts_with(&[0x1F, 0x8B]) {
        Some("application/gzip")
    } else {
        None
    }
}

/// Le type d'après l'extension du nom (minuscules), `None` quand elle n'en nomme aucun.
pub fn mime_for_extension(name: &str) -> Option<&'static str> {
    let base = name.rsplit('/').next().unwrap_or(name);
    let ext = base
        .rsplit_once('.')
        .map(|(stem, e)| (stem, e.to_ascii_lowercase()))?;
    if ext.0.is_empty() {
        return None;
    }
    Some(match ext.1.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "html" | "htm" => "text/html",
        "xhtml" => "application/xhtml+xml",
        "xml" => "application/xml",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "md" | "markdown" => "text/markdown",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "opus" => "audio/ogg; codecs=opus",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        _ => return None,
    })
}

/// Un type dont un navigateur exécute le contenu s'il est affiché comme une page.
pub fn is_active_mime(mime: &str) -> bool {
    let m = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        m.as_str(),
        "text/html"
            | "application/xhtml+xml"
            | "image/svg+xml"
            | "application/xml"
            | "text/xml"
            | "text/javascript"
            | "application/javascript"
    ) || m.ends_with("+xml")
}

/// Les octets ressemblent à une page (HTML, SVG, XML, script), quelle que soit l'extension : un
/// début de document de balisage après espaces, BOM et commentaires.
pub fn looks_active(b: &[u8]) -> bool {
    let head = &b[..b.len().min(2048)];
    let text = String::from_utf8_lossy(head);
    let t = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let lower = t.to_ascii_lowercase();
    lower.starts_with("<!doctype html")
        || lower.starts_with("<html")
        || lower.starts_with("<svg")
        || lower.starts_with("<?xml")
        || lower.starts_with("<script")
        || lower.starts_with("<!--")
        || lower.contains("<script")
        || lower.contains("<iframe")
        || lower.contains("<svg")
        || lower.contains("<html")
        || lower.contains("onerror=")
}

/// Comment un fichier est servi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    /// Le `Content-Type` à envoyer (jamais un type actif).
    pub mime: String,
    /// Le fichier est actif (HTML, SVG...) : il ne doit jamais s'afficher comme une page.
    pub active: bool,
}

/// Le type de service d'un fichier : extension ET octets, jamais un type actif.
/// - extension d'une image mais octets qui disent autre chose : `application/octet-stream` ;
/// - octets qui sont une image/pièce jointe reconnue : leur type, même si l'extension dit autre
///   chose (un `.txt` qui est un PNG reste un PNG) ;
/// - type actif (par l'extension ou par le contenu) : `application/octet-stream`
///   (`text_for_active` : `text/plain` pour une URL de données, qui doit rester lisible comme texte).
pub fn served_type(name: &str, bytes: &[u8], text_for_active: bool) -> Served {
    let by_ext = mime_for_extension(name);
    let by_bytes = sniff(bytes);
    let neutral = if text_for_active {
        "text/plain"
    } else {
        "application/octet-stream"
    };
    let active_by_ext = by_ext.is_some_and(is_active_mime);
    let active_by_bytes = by_bytes.is_none() && looks_active(bytes);
    if active_by_ext || active_by_bytes {
        return Served {
            mime: neutral.into(),
            active: true,
        };
    }
    let mime = match (by_ext, by_bytes) {
        // Les octets font foi quand ils sont reconnus.
        (Some(e), Some(b)) if e.starts_with("image/") && e != b => "application/octet-stream",
        (_, Some(b)) => b,
        // Une image annoncée par l'extension sans octets d'image : pas une image.
        (Some(e), None) if e.starts_with("image/") => "application/octet-stream",
        (Some(e), None) => e,
        (None, None) => "application/octet-stream",
    };
    Served {
        mime: mime.into(),
        active: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    #[test]
    fn images_are_recognised_by_their_bytes() {
        assert_eq!(sniff_image(PNG), Some(ImageKind::Png));
        assert_eq!(
            sniff_image(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]),
            Some(ImageKind::Jpeg)
        );
        assert_eq!(sniff_image(b"GIF89a\x01\0"), Some(ImageKind::Gif));
        assert_eq!(
            sniff_image(b"RIFF\x24\0\0\0WEBPVP8 "),
            Some(ImageKind::Webp)
        );
        assert_eq!(sniff_image(b"RIFF\x24\0\0\0WAVEfmt "), None);
        assert_eq!(sniff_image(b"<svg xmlns='x'/>"), None);
        assert_eq!(sniff_image(b""), None);
        assert_eq!(sniff_image(b"\x89PNG"), None);
    }

    #[test]
    fn active_content_is_never_served_as_itself() {
        for (name, body) in [
            ("a.html", &b"<html><script>alert(1)</script>"[..]),
            ("a.svg", b"<svg onload=alert(1)>"),
            ("a.xml", b"<?xml version='1.0'?><x/>"),
            ("a.js", b"alert(1)"),
            // Une extension anodine ne cache rien.
            ("a.txt", b"  \n<!DOCTYPE html><p>"),
            ("a.png", b"<html><body>not a png"),
            ("a.bin", b"<svg><script>1</script></svg>"),
            ("noext", b"<script>alert(1)</script>"),
            ("a.XHTML", b"<x/>"),
            ("a.HTML", b"hi"),
        ] {
            let s = served_type(name, body, false);
            assert!(s.active, "{name}");
            assert_eq!(s.mime, "application/octet-stream", "{name}");
            let t = served_type(name, body, true);
            assert_eq!(t.mime, "text/plain", "{name}");
        }
    }

    #[test]
    fn extension_and_bytes_must_agree_for_images() {
        // Extension d'image, octets d'un autre format ou rien.
        assert_eq!(
            served_type("a.png", b"hello", false).mime,
            "application/octet-stream"
        );
        assert_eq!(
            served_type("a.png", &[0xFF, 0xD8, 0xFF, 0xE0], false).mime,
            "application/octet-stream"
        );
        // Accord.
        assert_eq!(served_type("a.png", PNG, false).mime, "image/png");
        assert_eq!(
            served_type("A.JPG", &[0xFF, 0xD8, 0xFF, 0xE0], false).mime,
            "image/jpeg"
        );
        // Les octets font foi : un PNG nommé .txt reste un PNG.
        assert_eq!(served_type("a.txt", PNG, false).mime, "image/png");
        // Texte ordinaire : l'extension.
        assert_eq!(served_type("a.md", b"# hi", false).mime, "text/markdown");
        assert_eq!(served_type("a.json", b"{}", false).mime, "application/json");
        assert_eq!(
            served_type("a.pdf", b"%PDF-1.7 x", false).mime,
            "application/pdf"
        );
        assert_eq!(
            served_type("unknown.zzz", b"abc", false).mime,
            "application/octet-stream"
        );
        assert_eq!(
            served_type(".hidden", b"abc", false).mime,
            "application/octet-stream"
        );
    }

    #[test]
    fn mime_by_extension_is_case_insensitive_and_needs_a_stem() {
        assert_eq!(mime_for_extension("x/y/Photo.JPEG"), Some("image/jpeg"));
        assert_eq!(mime_for_extension("a.tar.gz"), Some("application/gzip"));
        assert_eq!(mime_for_extension("png"), None);
        assert_eq!(mime_for_extension(".png"), None);
        assert!(is_active_mime("image/svg+xml; charset=utf-8"));
        assert!(is_active_mime("application/rss+xml"));
        assert!(!is_active_mime("image/png"));
    }
}

#[cfg(test)]
mod video_tests {
    use super::*;

    #[test]
    fn sniff_video_reads_the_bytes() {
        let mut mp4 = vec![0, 0, 0, 0x18];
        mp4.extend_from_slice(b"ftypisom");
        assert_eq!(sniff_video(&mp4), Some(VideoKind::Mp4));
        let mut mov = vec![0, 0, 0, 0x14];
        mov.extend_from_slice(b"ftypqt  ");
        assert_eq!(sniff_video(&mov), Some(VideoKind::Mov));
        assert_eq!(
            sniff_video(&[0x1A, 0x45, 0xDF, 0xA3, 0]),
            Some(VideoKind::Webm)
        );
        assert_eq!(sniff_video(b"<html>not a video at all"), None);
        assert_eq!(VideoKind::Mp4.extension(), "mp4");
        assert_eq!(VideoKind::Mov.mime(), "video/quicktime");
    }
}
