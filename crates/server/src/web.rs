//! The browser UI: the static export of `web/` (Next.js), served by this same server.
//!
//! Same origin on purpose: the page, `/api/*` and the WebSocket share the tailnet name that
//! `tailscale serve` publishes, so there is no CORS and no second port to expose. The identity
//! still comes from `tailscale serve` (see [`crate::auth::identity`]); the page trades it for an
//! access token at `POST /auth/web/session` ([`crate::routes_auth`]).
//!
//! The files are plain public assets (the UI holds no secret), read from a directory:
//! `$NEO_WEB_DIR`, else `<data dir>/web`. Without an `index.html` there, nothing is
//! served and every unknown path stays the usual JSON 404. Files are read per request, so
//! `npm run build` (or a copy of a new `out/`) takes effect without a restart.
//!
//! Paths are decoded, refused when they contain `..`, a backslash, a NUL or a hidden segment, and
//! the resolved file must stay under the canonical root (a symbolic link out of it is refused).

use std::path::{Path, PathBuf};

use axum::http::header::{
    HeaderValue, ACCEPT_LANGUAGE, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY,
    CONTENT_TYPE, COOKIE, REFERRER_POLICY, VARY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use percent_encoding::percent_decode_str;

/// Environment variable naming the directory of the exported UI.
pub const WEB_DIR_ENV: &str = "NEO_WEB_DIR";
/// Biggest file served (the UI's own assets are far below).
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Where the UI lives, when it is installed.
pub fn web_dir(data_dir: &Path) -> Option<PathBuf> {
    let dir = match std::env::var_os(WEB_DIR_ENV) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => data_dir.join("web"),
    };
    dir.join("index.html").is_file().then_some(dir)
}

/// The paths the JSON API owns: never answered with a page.
fn is_api_path(path: &str) -> bool {
    path == "/api" || path.starts_with("/api/") || path.starts_with("/auth/")
}

/// Does this visitor read the UI in English? The page records an explicit choice in the
/// `neo.locale` cookie; without one, the first language of `Accept-Language` decides, as the page
/// does with `navigator.languages` (French for a French browser, English otherwise; French when
/// the browser says nothing). Serving the matching prerender spares React a full re-render.
pub fn wants_english(headers: &HeaderMap) -> bool {
    let cookie = headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().strip_prefix("neo.locale="))
        .next_back();
    match cookie {
        Some("en") => return true,
        Some("fr") => return false,
        _ => {}
    }
    let Some(langs) = headers.get(ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    // The tag with the highest weight (first among equals), as the browser ranks its languages.
    let mut best: Option<(f32, &str)> = None;
    for part in langs.split(',') {
        let mut it = part.split(';');
        let tag = it.next().unwrap_or("").trim();
        if tag.is_empty() || tag == "*" {
            continue;
        }
        let q = it
            .find_map(|p| p.trim().strip_prefix("q="))
            .and_then(|q| q.parse::<f32>().ok())
            .unwrap_or(1.0);
        if best.is_none_or(|(b, _)| q > b) {
            best = Some((q, tag));
        }
    }
    best.is_some_and(|(_, tag)| !tag.to_ascii_lowercase().starts_with("fr"))
}

/// Fallback handler: a file of the UI, or the JSON 404 of the API.
pub async fn serve(
    root: Option<PathBuf>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let not_found = || crate::rest::not_found();
    let Some(root) = root else {
        return not_found().await;
    };
    if is_api_path(uri.path()) {
        return not_found().await;
    }
    if method != Method::GET && method != Method::HEAD {
        return crate::rest::method_not_allowed().await;
    }
    let head = method == Method::HEAD;
    // The English prerender (`out/_en/`, built by `npm run build`) for pages and their navigation
    // data; scripts, styles and images are shared.
    if wants_english(&headers) && !uri.path().starts_with("/_next/") {
        let path = format!("/_en{}", uri.path());
        if let Some((file, immutable)) = resolve(&root, &path).await {
            if file.extension().is_some_and(|e| e == "html" || e == "txt") {
                return vary(respond(&file, immutable, head).await);
            }
        }
    }
    match resolve(&root, uri.path()).await {
        Some((file, immutable)) => vary(respond(&file, immutable, head).await),
        None => not_found().await,
    }
}

/// A page differs by language: caches keep one copy per cookie and `Accept-Language`.
fn vary(mut r: Response) -> Response {
    let html = r
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
    if html {
        r.headers_mut()
            .insert(VARY, HeaderValue::from_static("Cookie, Accept-Language"));
    }
    r
}

/// The file a request path names (and whether it is a fingerprinted, cache-forever asset).
async fn resolve(root: &Path, request_path: &str) -> Option<(PathBuf, bool)> {
    let decoded = percent_decode_str(request_path).decode_utf8().ok()?;
    if decoded.contains(['\\', '\0']) {
        return None;
    }
    let mut rel = PathBuf::new();
    for seg in decoded.split('/').filter(|s| !s.is_empty()) {
        // `..` and `.x` (hidden files, `.git`, `.env`) are never part of the UI.
        if seg.starts_with('.') {
            return None;
        }
        rel.push(seg);
    }
    let immutable = decoded.starts_with("/_next/static/");
    let root = tokio::fs::canonicalize(root).await.ok()?;
    let base = root.join(&rel);
    // `/chat`, `/chat/` and `/chat.html` all find the exported page.
    let mut candidates = vec![base.clone()];
    candidates.push(base.join("index.html"));
    if !rel.as_os_str().is_empty() {
        let mut html = base.clone().into_os_string();
        html.push(".html");
        candidates.push(PathBuf::from(html));
    }
    for cand in candidates {
        let Ok(real) = tokio::fs::canonicalize(&cand).await else {
            continue;
        };
        if !real.starts_with(&root) {
            return None;
        }
        if tokio::fs::metadata(&real).await.is_ok_and(|m| m.is_file()) {
            return Some((real, immutable));
        }
    }
    None
}

async fn respond(file: &Path, immutable: bool, head: bool) -> Response {
    let Ok(meta) = tokio::fs::metadata(file).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if meta.len() > MAX_FILE_BYTES {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(bytes) = tokio::fs::read(file).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let ctype = content_type(file);
    let mut resp = if head {
        let mut r = StatusCode::OK.into_response();
        if let Ok(len) = HeaderValue::from_str(&bytes.len().to_string()) {
            r.headers_mut().insert(CONTENT_LENGTH, len);
        }
        r
    } else {
        (StatusCode::OK, bytes).into_response()
    };
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(ctype));
    h.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(if immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    if ctype.starts_with("text/html") {
        // Next's static export inlines its bootstrap script and styles: `'unsafe-inline'` is the
        // price; everything else is same-origin (page, API, WebSocket), no framing, no plugins.
        h.insert(
            CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self' 'unsafe-inline'; \
                 style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; \
                 connect-src 'self'; font-src 'self' data:; object-src 'none'; \
                 base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
            ),
        );
    }
    resp
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("index.html"), "<h1>home</h1>").unwrap();
        std::fs::create_dir_all(d.path().join("chat")).unwrap();
        std::fs::write(d.path().join("chat/index.html"), "chat").unwrap();
        std::fs::write(d.path().join("cron.html"), "cron").unwrap();
        std::fs::create_dir_all(d.path().join("_next/static")).unwrap();
        std::fs::write(d.path().join("_next/static/a.js"), "x").unwrap();
        std::fs::write(d.path().join(".env"), "SECRET").unwrap();
        d
    }

    async fn found(d: &tempfile::TempDir, path: &str) -> Option<String> {
        resolve(d.path(), path)
            .await
            .map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned())
    }

    #[tokio::test]
    async fn pages_resolve_with_and_without_slash() {
        let d = site();
        assert_eq!(found(&d, "/").await.as_deref(), Some("index.html"));
        assert_eq!(found(&d, "/chat").await.as_deref(), Some("index.html"));
        assert_eq!(found(&d, "/chat/").await.as_deref(), Some("index.html"));
        assert_eq!(found(&d, "/cron").await.as_deref(), Some("cron.html"));
        assert!(found(&d, "/nope").await.is_none());
    }

    fn langs(cookie: Option<&str>, accept: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(c) = cookie {
            h.insert(COOKIE, HeaderValue::from_str(c).unwrap());
        }
        if let Some(a) = accept {
            h.insert(ACCEPT_LANGUAGE, HeaderValue::from_str(a).unwrap());
        }
        h
    }

    #[test]
    fn the_language_comes_from_the_cookie_then_the_browser() {
        assert!(!wants_english(&langs(None, None)));
        assert!(!wants_english(&langs(
            None,
            Some("fr-FR,fr;q=0.9,en;q=0.8")
        )));
        assert!(wants_english(&langs(None, Some("en-US,en;q=0.9,fr;q=0.8"))));
        assert!(wants_english(&langs(None, Some("de-DE"))));
        assert!(!wants_english(&langs(None, Some("en;q=0.5, fr-CA"))));
        assert!(wants_english(&langs(
            Some("a=1; neo.locale=en"),
            Some("fr-FR")
        )));
        assert!(!wants_english(&langs(Some("neo.locale=fr"), Some("en-US"))));
    }

    #[tokio::test]
    async fn english_visitors_get_the_english_prerender() {
        let d = site();
        std::fs::create_dir_all(d.path().join("_en/chat")).unwrap();
        std::fs::write(d.path().join("_en/chat/index.html"), "chat en").unwrap();
        let body = |r: Response| async move {
            use http_body_util::BodyExt;
            let b = r.into_body().collect().await.unwrap().to_bytes();
            String::from_utf8_lossy(&b).into_owned()
        };
        let root = Some(d.path().to_path_buf());
        let get =
            |uri: &str, h: HeaderMap| serve(root.clone(), Method::GET, uri.parse().unwrap(), h);
        let r = get("/chat/", langs(None, Some("en-US"))).await;
        assert_eq!(r.headers().get(VARY).unwrap(), "Cookie, Accept-Language");
        assert_eq!(body(r).await, "chat en");
        assert_eq!(
            body(get("/chat/", langs(None, Some("fr-FR"))).await).await,
            "chat"
        );
        // No English page: the French one; scripts are shared.
        assert_eq!(
            body(get("/cron", langs(None, Some("en"))).await).await,
            "cron"
        );
        assert_eq!(
            body(get("/_next/static/a.js", langs(None, Some("en"))).await).await,
            "x"
        );
    }

    #[tokio::test]
    async fn fingerprinted_assets_are_immutable() {
        let d = site();
        let (_, immutable) = resolve(d.path(), "/_next/static/a.js").await.unwrap();
        assert!(immutable);
        let (_, immutable) = resolve(d.path(), "/chat").await.unwrap();
        assert!(!immutable);
    }

    #[tokio::test]
    async fn traversal_and_hidden_files_are_refused() {
        let d = site();
        for p in [
            "/../etc/passwd",
            "/%2e%2e/etc/passwd",
            "/chat/../../x",
            "/.env",
            "/%2eenv",
            "/a%5cb",
            "/a%00b",
            "/_next/%2e%2e/%2e%2e/x",
        ] {
            assert!(found(&d, p).await.is_none(), "{p} must not resolve");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_out_of_the_root_is_refused() {
        let d = site();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "s").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.txt"), d.path().join("leak.txt"))
            .unwrap();
        assert!(found(&d, "/leak.txt").await.is_none());
    }

    #[test]
    fn api_paths_are_never_pages() {
        assert!(is_api_path("/api/nothing"));
        assert!(is_api_path("/auth/web/session"));
        assert!(!is_api_path("/chat"));
        assert!(!is_api_path("/apiary"));
    }
}
