//! `/api/fs/list`, `/api/fs/read-text`, `/api/fs/write-text` (+ `read-data-url` et `download`, qui
//! répondent 404) : l'explorateur de dossier et l'éditeur de fichiers de hermes-conduit, avec les
//! formes de `hermes_cli/web_routers/files.py` de l'upstream.
//!
//! Le serveur ne voit aucun dossier de l'hôte (`ProtectHome=yes`) : les fichiers de l'agent vivent
//! dans l'espace de travail de chaque session, tenu par le démon d'outils. Ces routes passent donc
//! par ses outils `list_dir`, `read_file` et `write_file`. Comme l'upstream pour le bac à sable d'une
//! session, un chemin est `/workspace[/<chemin relatif>]` avec le paramètre `session_id` ; la forme
//! `/workspace/<session_id>[/<chemin relatif>]` est aussi acceptée (l'app n'envoie pas `session_id`
//! à `/api/fs/list`). Tout autre chemin : `list` répond `{"entries": [], "error": "ENOENT"}`, les
//! autres routes 404.
//!
//! Dossiers de l'hôte : un chemin `@nom[/rel]` ou `/host/nom[/rel]` désigne une racine
//! déclarée dans `tools.roots` ET servie par le démon (`GET /api/fs/roots` les liste, sans chemin
//! réel). Mêmes formes de réponse ; le démon applique le confinement, le mode `ro` et la liste de
//! refus (un fichier sensible : 403, absent des listes). Une racine inconnue ou non offerte : comme
//! un chemin hors de l'espace de travail (`ENOENT` / 404).
//!
//! Octets : `read-data-url` (`{"dataUrl"}`, 16 Mio au plus) et `download` (pièce
//! jointe, 20 Mio au plus) lisent le fichier par l'ordre `read_bytes` du démon (mêmes garanties que
//! les outils fichiers), type de service par extension ET octets, jamais de HTML/SVG servi comme
//! page (voir `neo_core::media`).
//!
//! Écarts assumés : `list` ne donne ni tailles ni dates ; `write-text` ne crée pas de dossier
//! (comme l'upstream) mais le démon décide du reste (quota, liens, fichiers spéciaux) ; pas de
//! diffusion par morceaux (`Range`) ni d'`ETag` : le fichier passe en entier.

use axum::body::{to_bytes, Body};
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::{SessionId, StoreError};
use neo_tools::client::{ToolClient, ToolError};
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::{Params, RestError};
use crate::app::AppState;
use crate::auth::Identity;
use crate::routes_auth::authenticate;

/// Bytes of a file the previewer reads (upstream: 512 KiB).
const PREVIEW_MAX_BYTES: usize = 512 * 1024;
/// Largest text a save may carry (upstream: 8 MiB).
const WRITE_MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_BODY: usize = WRITE_MAX_BYTES + 64 * 1024;
const CALL_TIMEOUT_S: u64 = 20;
const DOCUMENTS_OUTPUT: usize = 48 * 1024;
/// A first search reads every document.
const DOCUMENTS_TIMEOUT_S: u64 = 50;
const LIST_OUTPUT: usize = 1024 * 1024;
const MAX_ID_BYTES: usize = 64;

type Reply = Response;

/// The authenticated login of a request, or its 401/403/429 response.
async fn identity(app: &AppState, headers: &HeaderMap) -> Result<Identity, Response> {
    authenticate(app, headers)
        .await
        .map_err(IntoResponse::into_response)
}

pub(super) async fn authed(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    authenticate(app, headers)
        .await
        .map(|_| ())
        .map_err(IntoResponse::into_response)
}

pub(super) fn done(r: Result<Value, RestError>) -> Reply {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

pub(super) fn detail(status: StatusCode, msg: &str) -> RestError {
    RestError::Detail(status, msg.to_owned())
}

/// A file a route names: the session whose workspace holds it, the path inside it and how the
/// client sees it.
struct Target {
    session: String,
    rel: String,
    shown: String,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_ID_BYTES
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Session id used for a call that touches a host root only (no workspace is created for it).
const ROOT_SESSION: &str = "fs-host";

/// `@name[/rel]` or `/host/name[/rel]` -> `(name, segments)`; `None` for any other path. A `..`
/// segment is refused outright.
pub(super) fn split_root(raw: &str) -> Result<Option<(String, Vec<String>, bool)>, RestError> {
    let raw = raw.trim();
    let (name, rel, alias) = if let Some((n, r)) = neo_core::roots::split_alias(raw) {
        (n, r, true)
    } else if let neo_core::roots::Virtual::Root { name, rel } = neo_core::roots::split_virtual(raw)
    {
        (name, rel, false)
    } else {
        return Ok(None);
    };
    let mut segs = Vec::new();
    for s in rel.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if s == ".." || s.contains('\0') {
            return Err(detail(StatusCode::BAD_REQUEST, "Invalid path"));
        }
        segs.push(s.to_owned());
    }
    Ok(Some((name.to_owned(), segs, alias)))
}

/// `None`: the path is not in a session workspace.
fn split(raw: &str, session: Option<&str>) -> Result<Option<(String, Vec<String>)>, RestError> {
    let raw = raw.trim();
    if raw.contains('\0') {
        return Err(detail(StatusCode::BAD_REQUEST, "Invalid path"));
    }
    let Some(rest) = raw.strip_prefix("/workspace") else {
        return Ok(None);
    };
    if !(rest.is_empty() || rest.starts_with('/')) {
        return Ok(None);
    }
    let mut segs: Vec<String> = Vec::new();
    for s in rest.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if s == ".." {
            return Err(detail(StatusCode::BAD_REQUEST, "Invalid path"));
        }
        segs.push(s.to_owned());
    }
    match session {
        Some(id) => Ok(Some((id.to_owned(), segs))),
        None if segs.is_empty() => Ok(None),
        None => {
            let id = segs.remove(0);
            Ok(Some((id, segs)))
        }
    }
}

async fn resolve(
    app: &AppState,
    login: &str,
    raw: &str,
    session_param: Option<&str>,
) -> Result<Option<Target>, RestError> {
    let session_param = session_param.map(str::trim);
    if let Some(s) = session_param {
        if !valid_id(s) {
            return Err(detail(StatusCode::NOT_FOUND, "Session not found"));
        }
    }
    // A folder of a project whose agent is not open to this login.
    closed_folder(app, login, raw).await?;
    // A host root: only when declared in config.yaml AND served by the daemon.
    if let Some((name, segs, alias)) = split_root(raw)? {
        if let Some(c) = &app.sessions.tools {
            app.sessions.roots.refresh_if_stale(c).await;
        }
        if !app
            .sessions
            .roots
            .effective()
            .iter()
            .any(|e| e.name == name)
        {
            return Ok(None);
        }
        let virt = neo_core::roots::virtual_path(&name, &segs.join("/"));
        let shown = if alias {
            if segs.is_empty() {
                format!("{}/{name}", neo_core::roots::HOST_ALIAS)
            } else {
                format!("{}/{name}/{}", neo_core::roots::HOST_ALIAS, segs.join("/"))
            }
        } else {
            virt.clone()
        };
        return Ok(Some(Target {
            session: ROOT_SESSION.to_owned(),
            rel: virt,
            shown,
        }));
    }
    if let Some(rest) = raw.trim().strip_prefix("/project/") {
        return project_files(app, rest).await;
    }
    let Some((session, segs)) = split(raw, session_param)? else {
        return Ok(None);
    };
    if !valid_id(&session) {
        return Ok(None);
    }
    match app.store.get_session(&SessionId(session.clone())).await {
        Ok(_) => {}
        Err(StoreError::NotFound(_)) => {
            if session_param.is_some() {
                return Err(detail(StatusCode::NOT_FOUND, "Session not found"));
            }
            return orphan_media(app, login, &session, &segs).await;
        }
        Err(_) => return Err(RestError::internal()),
    }
    // `enterprise` mode: the workspace of another login's session does not exist for this one (same
    // answer as an unknown session: no oracle). Ownerless and own sessions, and admins, pass.
    let role = app.governance.role(login).await;
    if !app
        .governance
        .can_access_session(login, role, &session)
        .await
    {
        return if session_param.is_some() {
            Err(detail(StatusCode::NOT_FOUND, "Session not found"))
        } else {
            Ok(None)
        };
    }
    let rel = if segs.is_empty() {
        ".".to_owned()
    } else {
        segs.join("/")
    };
    let prefix = if session_param.is_some() {
        "/workspace".to_owned()
    } else {
        format!("/workspace/{session}")
    };
    let shown = if segs.is_empty() {
        prefix
    } else {
        format!("{prefix}/{}", segs.join("/"))
    };
    Ok(Some(Target {
        session,
        rel,
        shown,
    }))
}

/// `<dir>/<stem>-(edit|cut|gif|frame)-<horodatage>.<ext>`, le nom de ce que le Studio tire d'un média
/// (`editedName` de la WebUI) : `(<dir>/, <stem>)`.
fn derived_media(path: &str) -> Option<(&str, &str)> {
    let (dir, file) = path.split_at(path.rfind('/')? + 1);
    let (name, ext) = file.rsplit_once('.')?;
    let (rest, ts) = name.rsplit_once('-')?;
    let (stem, tag) = rest.rsplit_once('-')?;
    let known = MEDIA_EXTENSIONS.contains(&ext)
        && matches!(tag, "edit" | "cut" | "gif" | "frame")
        && !ts.is_empty()
        && ts.bytes().all(|b| b.is_ascii_alphanumeric());
    (known && !stem.is_empty()).then_some((dir, stem))
}

/// `/project/<id>[/rel]`: the files of a project that lives in a shared workspace. Whoever may open a
/// conversation in this project already reads and writes them there; the role of the login is judged by the
/// middleware, as for every route.
/// Refuses a path inside the folders, or the files, of a project of an agent closed to `login`
/// (`enterprise.agent_access`).
async fn closed_folder(app: &AppState, login: &str, raw: &str) -> Result<(), RestError> {
    let closed = app.governance.closed_agents(login).await;
    if closed.is_empty() {
        return Ok(());
    }
    let refused = || detail(StatusCode::NOT_FOUND, "Path not found");
    if let Some(id) = raw
        .trim()
        .strip_prefix("/project/")
        .and_then(|rest| rest.split('/').find(|s| !s.is_empty()))
    {
        let owner = app.store.project_owner(id).await;
        return match owner.map_err(|_| RestError::internal())? {
            Some(agent) if closed.contains(&agent) => Err(refused()),
            _ => Ok(()),
        };
    }
    let Some((name, segs, _)) = split_root(raw)? else {
        return Ok(());
    };
    for agent in &closed {
        let projects = app.store.list_projects(agent).await;
        for project in projects.map_err(|_| RestError::internal())? {
            for folder in &project.folders {
                let Some(virt) = app.sessions.roots.designate(folder) else {
                    continue;
                };
                if let Some((n, under, _)) = split_root(&virt)? {
                    if n == name && segs.starts_with(&under) {
                        return Err(refused());
                    }
                }
            }
        }
    }
    Ok(())
}

async fn project_files(app: &AppState, rest: &str) -> Result<Option<Target>, RestError> {
    let mut segs = rest.split('/').filter(|s| !s.is_empty() && *s != ".");
    let Some(id) = segs.next() else {
        return Ok(None);
    };
    let segs: Vec<&str> = segs.collect();
    if segs.contains(&"..") || rest.contains('\0') {
        return Err(detail(StatusCode::BAD_REQUEST, "Invalid path"));
    }
    let name = app.store.project_workspace(id).await;
    let Some(name) = name.map_err(|_| RestError::internal())? else {
        return Ok(None);
    };
    let base = format!("/project/{id}");
    let (rel, shown) = if segs.is_empty() {
        (".".to_owned(), base)
    } else {
        let rel = segs.join("/");
        let shown = format!("{base}/{rel}");
        (rel, shown)
    };
    Ok(Some(Target {
        session: format!("{}{name}", neo_tools::client::PROJECT_FILES_PREFIX),
        rel,
        shown,
    }))
}

/// Le fichier d'un artefact image ou vidéo dont la session n'existe plus : l'artefact survit à sa session et le
/// fichier reste dans l'espace de travail du profil (`p_<profil>`). Lisible seulement quand un artefact visible
/// par ce login renvoie à CE chemin exactement : ce n'est pas un accès libre aux espaces de travail.
async fn orphan_media(
    app: &AppState,
    login: &str,
    session: &str,
    segs: &[String],
) -> Result<Option<Target>, RestError> {
    if segs.is_empty() {
        return Ok(None);
    }
    let rel = segs.join("/");
    let path = format!("/workspace/{session}/{rel}");
    let mut found = app
        .store
        .media_artifact_owner(&path)
        .await
        .map_err(|_| RestError::internal())?;
    if found.is_none() {
        if let Some((dir, stem)) = derived_media(&path) {
            found = app
                .store
                .media_artifact_owner_of_stem(dir, stem)
                .await
                .map_err(|_| RestError::internal())?;
        }
    }
    let Some((profile, owner)) = found else {
        return Ok(None);
    };
    let role = app.governance.role(login).await;
    if let (Some(only), Some(owner)) =
        (app.governance.hidden_owner_filter(login, role).await, owner)
    {
        if !owner.eq_ignore_ascii_case(&only) {
            return Ok(None);
        }
    }
    Ok(Some(Target {
        session: neo_tools::client::profile_workspace_key(&profile),
        rel,
        shown: path,
    }))
}

pub(super) fn client(app: &AppState) -> Result<std::sync::Arc<ToolClient>, RestError> {
    app.sessions.tools.clone().ok_or_else(|| {
        detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "Files are not available: tools are off",
        )
    })
}

async fn call(
    app: &AppState,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
) -> Result<String, ToolError> {
    call_within(app, session, tool, args, max_output, CALL_TIMEOUT_S).await
}

async fn call_within(
    app: &AppState,
    session: &str,
    tool: &str,
    args: Value,
    max_output: usize,
    timeout_s: u64,
) -> Result<String, ToolError> {
    let (tx, _rx) = mpsc::channel(1);
    client(app)
        .map_err(|_| ToolError::Unavailable)?
        .exec(
            session,
            &format!("fs-{}", uuid_like()),
            tool,
            args,
            Limits {
                timeout_s,
                max_output,
            },
            tx,
        )
        .await
        .map(|o| o.content)
}

/// The session and the path through which the documents of `project` are searched.
async fn documents_of(
    app: &AppState,
    project: &neo_store::Project,
) -> Result<(String, String), RestError> {
    let tools = client(app)?;
    Ok(match &project.workspace {
        Some(name) => (
            format!("{}{name}", neo_tools::client::PROJECT_FILES_PREFIX),
            ".".to_owned(),
        ),
        None => {
            let roots = &app.sessions.roots;
            roots.refresh_if_stale(&tools).await;
            let folder = project.primary_path.as_deref();
            let folder = folder.or(project.folders.first().map(String::as_str));
            let path = folder.and_then(|f| roots.designate(f)).ok_or_else(|| {
                detail(
                    StatusCode::NOT_FOUND,
                    "this project has no folder that Neo can open",
                )
            })?;
            (ROOT_SESSION.to_owned(), path)
        }
    })
}

/// What the search by meaning makes of the documents of `project`: see `Semantic::folder`.
pub(super) async fn semantic_scope(
    app: &AppState,
    project: &neo_store::Project,
) -> Result<Value, RestError> {
    let Some(s) = &app.semantic else {
        return Ok(json!({"enabled": false}));
    };
    let (session, path) = documents_of(app, project).await?;
    s.folder(&session, &path)
        .await
        .map_err(|_| RestError::internal())
}

/// The passages of the documents of `project` that speak of `query`, as the agent gets them. Its files are in its
/// shared workspace, else in the folder of the host that is its own; a project without either has none here.
pub(super) async fn search_documents(
    app: &AppState,
    project: &neo_store::Project,
    query: &str,
    limit: i64,
) -> Result<String, RestError> {
    let (session, path) = documents_of(app, project).await?;
    let mut args = json!({"target": "documents", "pattern": query, "path": path, "limit": limit});
    let said = match &app.semantic {
        Some(s) => neo_tools::proxy::ByMeaning::rank(&**s, &session, &mut args).await,
        None => None,
    };
    let (out, within) = (DOCUMENTS_OUTPUT, DOCUMENTS_TIMEOUT_S);
    let mut text = call_within(app, &session, "search_files", args, out, within)
        .await
        .map_err(tool_failure)?;
    if let Some(s) = said {
        text.push_str(&format!("\n[{s}]"));
    }
    Ok(text)
}

pub(super) fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{:x}", N.fetch_add(1, Ordering::Relaxed))
}

fn tool_failure(e: ToolError) -> RestError {
    match e {
        ToolError::Failed(msg) => {
            let lower = msg.to_lowercase();
            if lower.contains("not found") || lower.contains("no such") {
                detail(StatusCode::NOT_FOUND, "File not found")
            } else if lower.contains("sensitive")
                || lower.contains("read-only")
                || lower.contains("denied")
                || lower.contains("permission")
            {
                detail(StatusCode::FORBIDDEN, "Access to this file is not allowed")
            } else {
                RestError::Detail(StatusCode::BAD_REQUEST, msg.chars().take(200).collect())
            }
        }
        ToolError::RequestTooLarge => detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"),
        _ => detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "The file service is unavailable",
        ),
    }
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('u') => {
                let hex: String = it.by_ref().skip(1).take_while(|c| *c != '}').collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// One entry of the daemon's `list_dir` text: `(relative path, is directory)`.
pub(crate) fn parse_list(text: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() || line == "(empty)" || line.starts_with('[') {
            continue;
        }
        let line = line
            .strip_suffix(" [name is not valid UTF-8]")
            .unwrap_or(line);
        if let Some(dir) = line.strip_suffix('/') {
            out.push((unescape(dir), true));
            continue;
        }
        // `name (N bytes)`, `name (symlink)` or `name (special file)`.
        let name = match line.rfind(" (") {
            Some(i) if line.ends_with(')') => &line[..i],
            _ => line,
        };
        out.push((unescape(name), false));
    }
    out
}

/// `GET /api/fs/list?path=[&profile=]`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(list_inner(&app, &who.login, uri.query()).await)
}

async fn list_inner(app: &AppState, login: &str, query: Option<&str>) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let path = p
        .get("path")
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let Some(t) = resolve(app, login, path, p.get("session_id")).await? else {
        return Ok(json!({"entries": [], "error": "ENOENT"}));
    };
    let text = match call(
        app,
        &t.session,
        "list_dir",
        json!({"path": t.rel, "depth": 1}),
        LIST_OUTPUT,
    )
    .await
    {
        Ok(text) => text,
        Err(ToolError::Failed(msg)) => {
            let lower = msg.to_lowercase();
            let code = if lower.contains("not a directory") {
                "ENOTDIR"
            } else if lower.contains("not found") || lower.contains("no such") {
                "ENOENT"
            } else if lower.contains("denied")
                || lower.contains("permission")
                || lower.contains("sensitive")
            {
                "EACCES"
            } else {
                "read-error"
            };
            return Ok(json!({"entries": [], "error": code}));
        }
        Err(e) => return Err(tool_failure(e)),
    };
    let mut entries: Vec<Value> = parse_list(&text)
        .into_iter()
        .map(|(rel, is_dir)| {
            let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
            let base = t.shown.trim_end_matches('/');
            json!({"name": name, "path": format!("{base}/{name}"), "isDirectory": is_dir})
        })
        .collect();
    entries.sort_by(|a, b| {
        let key = |v: &Value| {
            (
                !v["isDirectory"].as_bool().unwrap_or(false),
                v["name"].as_str().unwrap_or("").to_lowercase(),
                v["name"].as_str().unwrap_or("").to_owned(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(json!({"entries": entries}))
}

fn ext(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rfind('.') {
        Some(i) if i > 0 => name[i..].to_lowercase(),
        _ => String::new(),
    }
}

fn language(ext: &str) -> &'static str {
    match ext {
        ".c" | ".h" => "c",
        ".cpp" | ".hpp" => "cpp",
        ".css" => "css",
        ".csv" => "csv",
        ".go" => "go",
        ".html" => "html",
        ".java" => "java",
        ".js" | ".mjs" => "javascript",
        ".json" => "json",
        ".jsx" => "jsx",
        ".kt" => "kotlin",
        ".md" => "markdown",
        ".py" => "python",
        ".rb" => "ruby",
        ".rs" => "rust",
        ".sh" | ".zsh" => "shell",
        ".sql" => "sql",
        ".svg" | ".xml" => "xml",
        ".toml" => "toml",
        ".ts" => "typescript",
        ".tsx" => "tsx",
        ".yaml" | ".yml" => "yaml",
        _ => "text",
    }
}

fn mime(ext: &str) -> &'static str {
    match ext {
        ".html" => "text/html",
        ".json" => "application/json",
        ".md" => "text/markdown",
        ".csv" => "text/csv",
        ".css" => "text/css",
        ".js" | ".mjs" => "text/javascript",
        ".xml" => "application/xml",
        ".svg" => "image/svg+xml",
        ".png" => "image/png",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".pdf" => "application/pdf",
        _ => "text/plain",
    }
}

/// What a `read_file` result holds once its framing is taken off.
struct ParsedRead {
    text: String,
    /// Size of the whole file, when the old footer said it.
    size: Option<u64>,
    /// Some bytes were not valid UTF-8 and were replaced.
    lossy: bool,
    /// Only the beginning of the file was read.
    truncated: bool,
}

/// Takes the `LINE|` gutter off every line of `read_file` output (`   12|text`: the daemon numbers each line).
/// Only when ALL lines carry it, counting up by one: text that merely looks numbered here and there is left as it is.
fn strip_gutter(text: &str) -> Option<String> {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let mut expect: Option<u64> = None;
    let mut out = String::with_capacity(text.len());
    for line in body.split('\n') {
        let t = line.trim_start_matches(' ');
        let digits = t.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || t.as_bytes().get(digits) != Some(&b'|') {
            return None;
        }
        let n: u64 = t[..digits].parse().ok()?;
        if expect.is_some_and(|e| e != n) {
            return None;
        }
        expect = Some(n + 1);
        out.push_str(&t[digits + 1..]);
        out.push('\n');
    }
    expect.map(|_| out)
}

/// The text of a `read_file` result: footers split off, the line numbers removed, the placeholders of an empty
/// file or an offset past the end read as no text.
fn parse_read(content: &str) -> ParsedRead {
    let mut text = content.to_owned();
    let mut lossy = false;
    let mut size = None;
    let mut truncated = false;
    if let Some(i) = text.rfind("\n[some bytes were not valid UTF-8") {
        text.truncate(i);
        lossy = true;
    }
    // Current footer: `[truncated: continue with offset=N]`, at the start of a line.
    if let Some(i) = text.rfind("[truncated: continue with offset=") {
        if i == 0 || text.as_bytes()[i - 1] == b'\n' {
            text.truncate(i);
            truncated = true;
        }
    }
    // Older footer, with the size of the file.
    if let Some(i) = text.rfind("\n[truncated: read up to byte ") {
        let footer = &text[i..];
        size = footer
            .split(" of ")
            .nth(1)
            .and_then(|r| r.split(';').next())
            .and_then(|n| n.trim().parse::<u64>().ok());
        text.truncate(i);
        truncated = true;
    }
    if text == "(empty file)" || text.starts_with("(no lines at this offset") {
        text.clear();
    } else if let Some(bare) = strip_gutter(&text) {
        text = bare;
    }
    ParsedRead {
        text,
        size,
        lossy,
        truncated,
    }
}

/// `GET /api/fs/read-text?path=[&session_id=][&profile=]`
pub(super) async fn read_text(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(read_text_inner(&app, &who.login, uri.query()).await)
}

async fn read_text_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
) -> Result<Value, RestError> {
    let p = Params::parse(query)?;
    let path = p
        .get("path")
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let t = resolve(app, login, path, p.get("session_id"))
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "File not found"))?;
    let content = call(
        app,
        &t.session,
        "read_file",
        json!({"path": t.rel, "offset": 1, "limit": PREVIEW_MAX_BYTES}),
        PREVIEW_MAX_BYTES + 4096,
    )
    .await
    .map_err(tool_failure)?;
    let ParsedRead {
        text,
        size: total,
        lossy,
        truncated,
    } = parse_read(&content);
    let e = ext(path);
    let byte_size = total.unwrap_or(text.len() as u64);
    Ok(json!({
        "binary": lossy,
        "byteSize": byte_size,
        "language": language(&e),
        "mimeType": mime(&e),
        "path": t.shown,
        "text": if lossy { String::new() } else { text },
        "truncated": truncated || total.is_some_and(|n| n > PREVIEW_MAX_BYTES as u64),
    }))
}

/// `POST /api/fs/write-text {path, content, session_id?}`
pub(super) async fn write_text(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(write_text_inner(&app, &who.login, uri.query(), req).await)
}

async fn write_text_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"))?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "the body must be a JSON object",
        ));
    };
    let path = body
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let content = body.get("content").and_then(Value::as_str).unwrap_or("");
    let session = body
        .get("session_id")
        .and_then(Value::as_str)
        .or_else(|| qp.get("session_id"));
    if content.len() > WRITE_MAX_BYTES {
        return Err(detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"));
    }
    let t = resolve(app, login, path, session)
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    if t.rel == "."
        || (t.session == ROOT_SESSION && t.rel.trim_start_matches('@').find('/').is_none())
    {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "Path points to a directory",
        ));
    }
    call(
        app,
        &t.session,
        "write_file",
        json!({"path": t.rel, "content": content}),
        4096,
    )
    .await
    .map_err(tool_failure)?;
    Ok(json!({"ok": true, "path": t.shown, "byteSize": content.len()}))
}

/// `POST /api/fs/delete {path, session_id?}` : deletes a file or an EMPTY folder the person chose in
/// the explorer. Not an agent tool: the daemon op `workspace_delete` is never in the model's registry.
pub(super) async fn delete_path(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(delete_path_inner(&app, &who.login, uri.query(), req).await)
}

async fn delete_path_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let bytes = to_bytes(req.into_body(), 16 * 1024)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"))?;
    let Ok(Value::Object(body)) = serde_json::from_slice::<Value>(&bytes) else {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "the body must be a JSON object",
        ));
    };
    let path = body
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let session = body
        .get("session_id")
        .and_then(Value::as_str)
        .or_else(|| qp.get("session_id"));
    let t = resolve(app, login, path, session)
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    if t.rel == "."
        || (t.session == ROOT_SESSION && t.rel.trim_start_matches('@').find('/').is_none())
    {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "The root of a folder cannot be deleted",
        ));
    }
    call(
        app,
        &t.session,
        "workspace_delete",
        json!({"path": t.rel, "recursive": body.get("recursive").and_then(Value::as_bool).unwrap_or(false)}),
        4096,
    )
    .await
    .map_err(tool_failure)?;
    Ok(json!({"ok": true, "path": t.shown}))
}

/// The target of a mutating route: refuses the root of a workspace or of a host root.
fn not_root(t: &Target) -> Result<(), RestError> {
    if t.rel == "."
        || (t.session == ROOT_SESSION && t.rel.trim_start_matches('@').find('/').is_none())
    {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "The root of a folder cannot be changed",
        ));
    }
    Ok(())
}

async fn json_body(req: Request<Body>) -> Result<serde_json::Map<String, Value>, RestError> {
    let bytes = to_bytes(req.into_body(), 16 * 1024)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "Content too large"))?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(detail(
            StatusCode::BAD_REQUEST,
            "the body must be a JSON object",
        )),
    }
}

/// `POST /api/fs/mkdir {path, session_id?}` : creates a folder (it must not exist).
pub(super) async fn mkdir(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(mkdir_inner(&app, &who.login, uri.query(), req).await)
}

async fn mkdir_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let body = json_body(req).await?;
    let path = body
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let session = body
        .get("session_id")
        .and_then(Value::as_str)
        .or_else(|| qp.get("session_id"));
    let t = resolve(app, login, path, session)
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    not_root(&t)?;
    call(
        app,
        &t.session,
        "workspace_mkdir",
        json!({"path": t.rel}),
        4096,
    )
    .await
    .map_err(tool_failure)?;
    Ok(json!({"ok": true, "path": t.shown}))
}

/// `POST /api/fs/rename {from, to, session_id?}` : renames or moves inside the same workspace or
/// host root. Never replaces an existing entry.
pub(super) async fn rename(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(rename_inner(&app, &who.login, uri.query(), req).await)
}

async fn rename_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    let qp = Params::parse(query)?;
    let body = json_body(req).await?;
    let get = |k: &str| {
        body.get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| detail(StatusCode::BAD_REQUEST, &format!("{k} is required")))
    };
    let (from, to) = (get("from")?, get("to")?);
    let session = body
        .get("session_id")
        .and_then(Value::as_str)
        .or_else(|| qp.get("session_id"));
    let a = resolve(app, login, from, session)
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    let b = resolve(app, login, to, session)
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    not_root(&a)?;
    not_root(&b)?;
    if a.session != b.session {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "A file cannot be moved to another workspace",
        ));
    }
    call(
        app,
        &a.session,
        "workspace_rename",
        json!({"from": a.rel, "to": b.rel}),
        4096,
    )
    .await
    .map_err(tool_failure)?;
    Ok(json!({"ok": true, "path": b.shown}))
}

/// `POST /api/fs/upload?path=&session_id=` with the raw bytes as the body (10 MiB at most) : writes
/// the file (replacing one of the same name). Not for an agent: it is the person's file.
pub(super) async fn upload(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(upload_inner(&app, &who.login, uri.query(), req).await)
}

async fn upload_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    use neo_tools::bytes_client::{write_all, BytesError};
    let qp = Params::parse(query)?;
    let path = qp
        .get("path")
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let max = neo_tools::daemon::bytes::WRITE_MAX_BYTES as usize;
    let bytes = to_bytes(req.into_body(), max)
        .await
        .map_err(|_| detail(StatusCode::PAYLOAD_TOO_LARGE, "File too large"))?;
    let t = resolve(app, login, path, qp.get("session_id"))
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    not_root(&t)?;
    let c = client(app)?;
    write_all(
        &c,
        &t.session,
        &t.rel,
        None,
        &bytes,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .map_err(|e| match e {
        BytesError::TooLarge => detail(StatusCode::PAYLOAD_TOO_LARGE, "File too large"),
        BytesError::Failed(m) => tool_failure(ToolError::Failed(m)),
        BytesError::Unavailable(_) => detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "The file service is unavailable",
        ),
    })?;
    Ok(json!({"ok": true, "path": t.shown, "byteSize": bytes.len()}))
}

/// Extensions que `POST /api/fs/upload-media` accepte : ce que les éditeurs d'image et de vidéo du Studio écrivent.
const MEDIA_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "webp", "gif", "webm", "mp4"];

/// `POST /api/fs/upload-media?path=` with the raw bytes as the body and a `Content-Length` : like `upload`
/// for a media file of the Studio, up to `media.studio.max_mb` (200 by default). The body is streamed to the file
/// service in 256 KiB slices : the server never holds the file. A session workspace only.
pub(super) async fn upload_media(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    req: Request<Body>,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    done(upload_media_inner(&app, &who.login, uri.query(), req).await)
}

async fn upload_media_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
    req: Request<Body>,
) -> Result<Value, RestError> {
    use futures::StreamExt;
    use neo_tools::bytes_client::Upload;
    let qp = Params::parse(query)?;
    let path = qp
        .get("path")
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if !MEDIA_EXTENSIONS.contains(&ext.as_str()) {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "Only image and video files (png, jpg, webp, gif, webm, mp4) are accepted here",
        ));
    }
    let max = app.config.media.studio.max_bytes();
    let total = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or_else(|| detail(StatusCode::LENGTH_REQUIRED, "Content-Length is required"))?;
    if total == 0 {
        return Err(detail(StatusCode::BAD_REQUEST, "The file is empty"));
    }
    if total > max {
        return Err(detail(StatusCode::PAYLOAD_TOO_LARGE, "File too large"));
    }
    let t = resolve(app, login, path, qp.get("session_id"))
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "Path not found"))?;
    not_root(&t)?;
    if t.session == ROOT_SESSION {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "A media file goes to a session workspace",
        ));
    }
    let c = client(app)?;
    let cancel = tokio_util::sync::CancellationToken::new();
    // The media of a deleted session lives in the profile's workspace, read-only by key: what the Studio
    // derives from it is written through its own route.
    let session = match t
        .session
        .strip_prefix(neo_tools::client::PROFILE_WORKSPACE_PREFIX)
    {
        Some(profile) => format!("{}{profile}", neo_tools::client::ORPHAN_MEDIA_PREFIX),
        None => t.session.clone(),
    };
    let mut up = Upload::new(&c, &session, &t.rel, total).map_err(bytes_error)?;
    let slice = neo_tools::daemon::bytes::WRITE_CHUNK;
    let mut buf: Vec<u8> = Vec::with_capacity(slice);
    let mut body = req.into_body().into_data_stream();
    while let Some(part) = body.next().await {
        let part =
            part.map_err(|_| detail(StatusCode::BAD_REQUEST, "The upload was interrupted"))?;
        if up.sent() + (buf.len() + part.len()) as u64 > total {
            return Err(detail(
                StatusCode::BAD_REQUEST,
                "The body is longer than Content-Length",
            ));
        }
        buf.extend_from_slice(&part);
        while buf.len() >= slice {
            up.send(&buf[..slice], &cancel).await.map_err(bytes_error)?;
            buf.drain(..slice);
        }
    }
    if !buf.is_empty() {
        up.send(&buf, &cancel).await.map_err(bytes_error)?;
    }
    if !up.complete() {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "The body is shorter than Content-Length",
        ));
    }
    Ok(json!({"ok": true, "path": t.shown, "byteSize": total}))
}

/// `GET /api/fs/roots` -> `{"roots": [{name, mode, path, virtual}]}` : the host folders offered
/// (declared in `tools.roots` and served by the daemon, stricter mode), never a real path.
pub(super) async fn roots(State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    if let Some(c) = &app.sessions.tools {
        app.sessions.roots.refresh_if_stale(c).await;
    }
    let list: Vec<Value> = app
        .sessions
        .roots
        .effective()
        .into_iter()
        .map(|e| {
            json!({
                "name": e.name,
                "mode": e.mode.as_str(),
                "path": format!("{}/{}", neo_core::roots::HOST_ALIAS, e.name),
                "virtual": format!("@{}", e.name),
            })
        })
        .collect();
    Json(json!({"roots": list})).into_response()
}

/// Plus gros fichier qu'`read-data-url` renvoie (upstream : `_FS_DATA_URL_MAX_BYTES`, 16 Mio).
const DATA_URL_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Plus gros fichier qu'un `download` sert : la borne de lecture du démon (20 Mio). L'upstream
/// diffuse sans borne ; ici le fichier passe en entier par le démon.
const DOWNLOAD_MAX_BYTES: u64 = neo_tools::daemon::bytes::READ_MAX_BYTES;

/// Lit le fichier d'une cible par `read_bytes` (confinement et refus du démon).
async fn read_target(app: &AppState, t: &Target, max: u64) -> Result<Vec<u8>, RestError> {
    use neo_tools::bytes_client::read_all;
    let c = client(app)?;
    if t.rel == "." || (t.session == ROOT_SESSION && !t.rel.trim_start_matches('@').contains('/')) {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "Path points to a directory",
        ));
    }
    read_all(
        &c,
        &t.session,
        &t.rel,
        None,
        max,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
    .map_err(bytes_error)
}

fn bytes_error(e: neo_tools::bytes_client::BytesError) -> RestError {
    use neo_tools::bytes_client::BytesError;
    match e {
        BytesError::TooLarge => detail(StatusCode::PAYLOAD_TOO_LARGE, "File too large"),
        BytesError::Failed(m) => tool_failure(ToolError::Failed(m)),
        BytesError::Unavailable(_) => detail(
            StatusCode::SERVICE_UNAVAILABLE,
            "The file service is unavailable",
        ),
    }
}

/// `GET /api/fs/read-data-url?path=[&session_id=][&profile=]` -> `{"dataUrl": "data:<mime>;base64,..."}`
/// (forme de `hermes_cli/web_routers/files.py`). Le type vient de l'extension ET des octets
/// ([`neo_core::media::served_type`]) : un fichier actif (HTML, SVG, XML, script) est rendu
/// `text/plain`, une image dont les octets ne sont pas ceux d'une image `application/octet-stream`.
pub(super) async fn read_data_url(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    match read_data_url_inner(&app, &who.login, uri.query()).await {
        Ok(v) => (
            [
                (header::CACHE_CONTROL, "private, no-cache"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            Json(v),
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

async fn read_data_url_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
) -> Result<Value, RestError> {
    use base64::Engine;
    let p = Params::parse(query)?;
    let path = p
        .get("path")
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let t = resolve(app, login, path, p.get("session_id"))
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "File not found"))?;
    let bytes = read_target(app, &t, DATA_URL_MAX_BYTES).await?;
    // Le nom demandé donne le type (comme l'upstream : `report.html` reste un nom de HTML).
    let served = neo_core::media::served_type(path, &bytes, true);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(json!({"dataUrl": format!("data:{};base64,{encoded}", served.mime)}))
}

/// Nom de fichier proposé : sans séparateur, guillemet, antislash ni caractère de contrôle.
fn download_name(shown: &str) -> String {
    let last = shown.rsplit('/').next().unwrap_or(shown);
    let clean: String = last
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '\\' | '/'))
        .take(120)
        .collect();
    if clean.trim_matches('.').trim().is_empty() {
        "download".to_owned()
    } else {
        clean
    }
}

/// `filename*=UTF-8''...` (RFC 5987) : tout octet hors `attr-char` est encodé en `%XX`.
fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `GET /api/fs/download?path=[&session_id=][&profile=]` : le fichier en pièce jointe. Jamais
/// affiché comme une page : `Content-Disposition: attachment`, `X-Content-Type-Options: nosniff`,
/// type sûr ([`neo_core::media::served_type`]), `Content-Security-Policy: sandbox`.
pub(super) async fn download(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Reply {
    let who = match identity(&app, &headers).await {
        Ok(i) => i,
        Err(r) => return r,
    };
    match download_inner(&app, &who.login, uri.query()).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    }
}

/// L'état d'une lecture en flux (voir `download_inner`).
struct Pump {
    c: std::sync::Arc<ToolClient>,
    session: String,
    rel: String,
    offset: u64,
    size: u64,
    max: u64,
    /// La première tranche, déjà lue pour juger la taille et le type.
    first: Option<Vec<u8>>,
}

async fn next_chunk(
    p: Option<Pump>,
) -> Option<(Result<axum::body::Bytes, std::io::Error>, Option<Pump>)> {
    let mut p = p?;
    let data = match p.first.take() {
        Some(d) => d,
        None => {
            let cancel = tokio_util::sync::CancellationToken::new();
            match neo_tools::bytes_client::read_chunk(
                &p.c, &p.session, &p.rel, p.offset, p.max, &cancel,
            )
            .await
            {
                Ok(ch) if ch.size == p.size => ch.data,
                _ => {
                    return Some((
                        Err(std::io::Error::other("the file changed while it was read")),
                        None,
                    ))
                }
            }
        }
    };
    p.offset += data.len() as u64;
    let next = (p.offset < p.size).then_some(p);
    Some((Ok(axum::body::Bytes::from(data)), next))
}

async fn download_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
) -> Result<Response, RestError> {
    let p = Params::parse(query)?;
    let path = p
        .get("path")
        .ok_or_else(|| detail(StatusCode::BAD_REQUEST, "path is required"))?;
    let t = resolve(app, login, path, p.get("session_id"))
        .await?
        .ok_or_else(|| detail(StatusCode::NOT_FOUND, "File not found"))?;
    if t.rel == "." || (t.session == ROOT_SESSION && !t.rel.trim_start_matches('@').contains('/')) {
        return Err(detail(
            StatusCode::BAD_REQUEST,
            "Path points to a directory",
        ));
    }
    // En flux : un média du Studio peut peser des centaines de Mo, le serveur n'en garde qu'une tranche.
    let max = DOWNLOAD_MAX_BYTES.max(app.config.media.studio.max_bytes());
    let c = client(app)?;
    let cancel = tokio_util::sync::CancellationToken::new();
    let first = neo_tools::bytes_client::read_chunk(&c, &t.session, &t.rel, 0, max, &cancel)
        .await
        .map_err(bytes_error)?;
    let served = neo_core::media::served_type(&t.shown, &first.data, false);
    let name = download_name(&t.shown);
    let ascii: String = name
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    let disposition = format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        pct_encode(&name)
    );
    let size = first.size;
    let body = if first.eof {
        Body::from(first.data)
    } else {
        let pump = Pump {
            c,
            session: t.session.clone(),
            rel: t.rel.clone(),
            offset: 0,
            size,
            max,
            first: Some(first.data),
        };
        Body::from_stream(futures::stream::unfold(Some(pump), next_chunk))
    };
    let mut resp = Response::new(body);
    let h = resp.headers_mut();
    let put = |h: &mut HeaderMap, k: header::HeaderName, v: &str| {
        if let Ok(v) = header::HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    };
    put(h, header::CONTENT_TYPE, &served.mime);
    put(h, header::CONTENT_DISPOSITION, &disposition);
    put(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    put(
        h,
        header::CONTENT_SECURITY_POLICY,
        "sandbox; default-src 'none'",
    );
    put(h, header::CONTENT_LENGTH, &size.to_string());
    put(h, header::CACHE_CONTROL, "private, no-store");
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_text_is_parsed_back() {
        let text = "src/\nsrc/main.rs (12 bytes)\nREADME.md (3 bytes)\nweird\\nname (1 bytes)\nln (symlink)\n[listing truncated at 5 entries]";
        assert_eq!(
            parse_list(text),
            vec![
                ("src".into(), true),
                ("src/main.rs".into(), false),
                ("README.md".into(), false),
                ("weird\nname".into(), false),
                ("ln".into(), false),
            ]
        );
        assert!(parse_list("(empty)").is_empty());
    }

    #[test]
    fn read_footers_are_split_off() {
        let p = parse_read("abc\n[truncated: read up to byte 3 of 900; continue with offset=3]");
        assert_eq!(
            (p.text.as_str(), p.size, p.lossy, p.truncated),
            ("abc", Some(900), false, true)
        );
        let p = parse_read("x\n[some bytes were not valid UTF-8 and were replaced]");
        assert!(p.lossy);
    }

    #[test]
    fn the_line_numbers_of_read_file_are_taken_off() {
        // What the daemon returns: `{n:>6}|line`, one per line, a blank line is `     3|`.
        let p = parse_read("     1|# Title\n     2|\n     3|- a | b\n     4|10|20\n");
        assert_eq!(p.text, "# Title\n\n- a | b\n10|20\n");
        assert!(!p.truncated);
        // The footer of a long file, right after the last row.
        let p = parse_read("     1|a\n     2|b\n[truncated: continue with offset=3]");
        assert_eq!((p.text.as_str(), p.truncated), ("a\nb\n", true));
        // The placeholders of an empty file and of an offset past the end are no text.
        assert_eq!(parse_read("(empty file)").text, "");
        assert_eq!(
            parse_read("(no lines at this offset: past the end of the file)").text,
            ""
        );
    }

    #[test]
    fn text_that_is_not_numbered_throughout_is_left_alone() {
        // Raw text, text numbered here and there, numbers that do not count up: not a gutter.
        for raw in ["fn main() {}\n", "1|a\nplain\n", "1|a\n3|b\n", "# 1|x\n"] {
            assert_eq!(parse_read(raw).text, raw, "{raw:?}");
        }
    }

    #[test]
    fn paths_split_into_session_and_relative_path() {
        let s = |p: &str, sid: Option<&str>| split(p, sid).ok().unwrap();
        assert_eq!(
            s("/workspace/abc/src/a.rs", None),
            Some(("abc".into(), vec!["src".into(), "a.rs".into()]))
        );
        assert_eq!(
            s("/workspace/a.rs", Some("abc")),
            Some(("abc".into(), vec!["a.rs".into()]))
        );
        assert_eq!(s("/workspace", Some("abc")), Some(("abc".into(), vec![])));
        assert_eq!(s("/workspace", None), None);
        assert_eq!(s("/etc/passwd", Some("abc")), None);
        assert_eq!(s("/workspaces/x", None), None);
        assert!(split("/workspace/abc/../x", None).is_err());
    }
}
