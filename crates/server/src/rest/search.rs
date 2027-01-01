//! One search box over everything a person has here.
//!
//! - `GET /api/search?q=&limit=[&profile=]` → `{conversations, artifacts, tasks, memories}`: what the database
//!   and the memory files answer at once. Each kind keeps its own reading rule: conversations and artifacts of
//!   someone else stay out under isolation; the boards and the memory of an agent are common to its people.
//! - `GET /api/search/documents?q=[&profile=]` → `{documents, late}`: the passages of the documents of the
//!   projects that profile sees. Apart, because a document read for the first time takes seconds; `late` counts
//!   the projects that did not answer in time.
//!
//! The query language is that of the conversations (`neo_store::search_expr`), excerpts are marked
//! `>>>like this<<<`.

use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures::StreamExt;
use neo_extensions::memory::{MemoryTarget, ENTRY_DELIMITER};
use neo_store::{search_text, SearchQuery, StoreError};
use serde_json::{json, Value};

use super::{secs, session_profile, Params, RestError, Validator};
use crate::app::AppState;
use crate::routes_auth::authenticate;

const MAX_CHARS: usize = 200;
/// Projects whose documents are searched, how many at a time, and for how long in all.
const PROJECTS: usize = 20;
const AT_ONCE: usize = 3;
const PATIENCE: Duration = Duration::from_secs(25);
/// Passages kept per project.
const PASSAGES: i64 = 3;

fn failure(_: StoreError) -> RestError {
    RestError::internal()
}

fn query(p: &Params) -> Result<&str, RestError> {
    let q = p.get("q").unwrap_or("").trim();
    if q.is_empty() || q.chars().count() > MAX_CHARS {
        return Err(RestError::bad_request("q must have 1 to 200 characters"));
    }
    Ok(q)
}

fn answer(r: Result<Value, RestError>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /api/search`
pub(super) async fn everything(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match authenticate(&app, &headers).await {
        Ok(id) => answer(find(&app, &id.login, &uri).await),
        Err(e) => e.into_response(),
    }
}

async fn find(app: &AppState, login: &str, uri: &Uri) -> Result<Value, RestError> {
    let p = Params::parse(uri.query())?;
    let mut v = Validator::default();
    let limit = v.int(&p, "limit", 1, Some(30)).unwrap_or(6) as u32;
    v.finish()?;
    let q = query(&p)?;
    let profile = session_profile(app, p.get("profile"))?;
    let profile = profile.as_deref();
    let role = app.governance.role(login).await;
    let only = app.governance.hidden_owner_filter(login, role).await;
    // A sub-agent or a tool that ran alone is not a conversation of the person.
    let left_out = ["tool".to_owned(), "oneshot".to_owned()];
    let (said, artifacts, tasks) = tokio::join!(
        app.store.search_messages(SearchQuery {
            by_relevance: true,
            query: q,
            profile,
            exclude_sources: &left_out,
            owner: only.as_deref(),
            limit,
            ..SearchQuery::default()
        }),
        app.store
            .search_artifacts(q, profile, only.as_deref(), limit),
        app.store.search_tasks(q, limit),
    );
    let conversations: Vec<Value> = said
        .map_err(failure)?
        .hits
        .into_iter()
        .map(|h| {
            json!({
                "id": h.session_id,
                "title": h.title.unwrap_or_default(),
                "snippet": h.snippet,
                "source": h.source,
                "archived": h.archived,
                "at": secs(h.last_active),
            })
        })
        .collect();
    let artifacts: Vec<Value> = artifacts
        .map_err(failure)?
        .into_iter()
        .map(|a| json!({"id": a.id, "title": a.title, "kind": a.kind, "snippet": a.snippet, "at": secs(a.updated_at)}))
        .collect();
    let tasks: Vec<Value> = tasks
        .map_err(failure)?
        .into_iter()
        .map(|t| json!({"id": t.id, "board": t.board, "title": t.title, "status": t.status, "snippet": t.snippet, "at": t.updated_at}))
        .collect();
    Ok(json!({
        "conversations": conversations,
        "artifacts": artifacts,
        "tasks": tasks,
        "memories": memories(app, login, profile, &app.governance.closed_agents(login).await, q, limit as usize),
    }))
}

/// The lines the agents remember that answer: those of `profile`, else of every agent. In `enterprise` mode, those
/// about a person are only searched for that person.
fn memories(
    app: &AppState,
    login: &str,
    profile: Option<&str>,
    closed: &[String],
    q: &str,
    limit: usize,
) -> Vec<Value> {
    let Some(extensions) = app.sessions.extensions.as_ref() else {
        return Vec::new();
    };
    let names = match profile {
        Some(one) => vec![one.to_owned()],
        None => app
            .sessions
            .profiles
            .list()
            .into_iter()
            .map(|p| p.name)
            .collect(),
    };
    let mut read: Vec<std::path::PathBuf> = Vec::new();
    let mut out = Vec::new();
    for name in names.into_iter().filter(|n| !closed.contains(n)) {
        let Some(store) = extensions.memory_of(&name, Some(login)) else {
            continue;
        };
        for target in [MemoryTarget::User, MemoryTarget::Memory] {
            // Agents may share one file: it is read once.
            let file = store.dir_of(target).join(target.file_name());
            if read.contains(&file) {
                continue;
            }
            read.push(file);
            // A memory that is off, or a file that cannot be read, has nothing to say here.
            let text = store.read_text(target).unwrap_or_default();
            for entry in text.split(ENTRY_DELIMITER) {
                if let Some(snippet) = search_text(q, entry) {
                    out.push(
                        json!({"file": target.file_name(), "profile": name, "snippet": snippet}),
                    );
                }
            }
        }
    }
    out.truncate(limit);
    out
}

/// `GET /api/search/documents`
pub(super) async fn documents(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match authenticate(&app, &headers).await {
        Ok(id) => answer(passages(&app, &id.login, &uri).await),
        Err(e) => e.into_response(),
    }
}

async fn passages(app: &AppState, login: &str, uri: &Uri) -> Result<Value, RestError> {
    let p = Params::parse(uri.query())?;
    let q = query(&p)?;
    let viewer = session_profile(app, p.get("profile"))?;
    let viewer = viewer.unwrap_or_else(|| neo_store::profile::DEFAULT_PROFILE.to_owned());
    let mut projects = app
        .store
        .list_projects_visible(&viewer)
        .await
        .map_err(failure)?;
    let closed = app.governance.closed_agents(login).await;
    projects.retain(|p| !closed.contains(&p.profile));
    projects.retain(|p| p.workspace.is_some() || p.primary_path.is_some() || !p.folders.is_empty());
    projects.truncate(PROJECTS);
    let asked = projects.len();
    let mut found: Vec<Option<Vec<Value>>> = vec![None; asked];
    let mut answers = futures::stream::iter(projects.into_iter().enumerate())
        .map(|(i, project)| async move {
            // A project whose folder is gone, or tools that are off: nothing there, and the others still answer.
            let text = super::fs::search_documents(app, &project, q, PASSAGES).await;
            (i, project, text.unwrap_or_default())
        })
        .buffer_unordered(AT_ONCE);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while let Ok(Some((i, project, text))) = tokio::time::timeout_at(deadline, answers.next()).await
    {
        let rows = parse(&text).into_iter().map(|p| {
            json!({
                "project_id": project.id,
                "project": project.name,
                "path": p.path,
                "page": p.page,
                "snippet": search_text(q, &p.text).unwrap_or_else(|| clip(&p.text)),
            })
        });
        found[i] = Some(rows.collect());
    }
    let late = found.iter().filter(|f| f.is_none()).count();
    let documents: Vec<Value> = found.into_iter().flatten().flatten().collect();
    Ok(json!({"documents": documents, "late": late}))
}

fn clip(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(140) {
        Some((at, _)) => format!("{}…", &flat[..at]),
        None => flat,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Passage {
    path: String,
    page: Option<u32>,
    text: String,
}

/// The passages in the answer of `search_files` (target `documents`): `1. [bail.pdf, p. 3](docs/bail.pdf#page=3)
/// (read_file line 12)`, then the text, up to the next number.
fn parse(answer: &str) -> Vec<Passage> {
    let mut out: Vec<Passage> = Vec::new();
    for line in answer.lines().skip(1) {
        let head = line
            .strip_prefix(&format!("{}. [", out.len() + 1))
            .and_then(|l| l.split_once("]("))
            .and_then(|(_, l)| l.split_once(") (read_file line "));
        if let Some((link, _)) = head {
            let (path, page) = match link.rsplit_once("#page=") {
                Some((path, n)) => (path, n.parse().ok()),
                None => (link, None),
            };
            let path = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
            out.push(Passage {
                path: path.into_owned(),
                page,
                text: String::new(),
            });
        } else if let Some(p) = out.last_mut() {
            // The remarks at the end: `[more: offset=3]`, `[only the first…]`.
            if !line.starts_with("[more: ") && !line.starts_with("[only the first ") {
                p.text.push_str(line);
                p.text.push('\n');
            }
        }
    }
    for p in &mut out {
        p.text = p.text.trim().to_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passages_are_read_back_with_their_page() {
        let answer = "[2 passages found in 2 documents; in your answer, cite…]\n\n\
            1. [bail mars.pdf, p. 3](docs/bail%20mars.pdf#page=3) (read_file line 12)\nLe préavis\nest de trois mois.\n\n\
            2. [notes.md](notes.md) (read_file line 1)\n1. [un lien](ailleurs)\n\n[more: offset=2]";
        assert_eq!(
            parse(answer),
            [
                Passage {
                    path: "docs/bail mars.pdf".into(),
                    page: Some(3),
                    text: "Le préavis\nest de trois mois.".into()
                },
                Passage {
                    path: "notes.md".into(),
                    page: None,
                    text: "1. [un lien](ailleurs)".into()
                },
            ]
        );
        assert!(parse("nothing about this in 2 documents: try other words").is_empty());
        assert!(parse("").is_empty());
    }
}
