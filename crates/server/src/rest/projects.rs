//! `GET /api/projects`, `GET|PUT /api/projects/{id}/shares` : les projets que voit un profil et leur
//! partage entre profils (voir `methods/projects.rs` pour le modèle). hermex passe par les RPC
//! `projects.*` ; ces routes servent à piloter le partage hors de l'app.
//!
//! - `GET /api/projects?profile=<nom>` -> `{"projects": [...]}` : les projets du profil et ceux qu'on
//!   partage avec lui (`profile` absent ou `all` : `default`) ;
//! - `GET /api/projects/{id}/documents?q=&limit=&profile=` -> `{"id", "text"}` : les passages des documents du
//!   projet qui parlent de `q`, tels que `search_files` les donne à l'agent (404 : projet invisible pour ce profil ;
//!   503 : outils arrêtés) ;
//! - `GET /api/projects/{id}/semantic?profile=` -> `{"enabled"}`, et si la recherche par le sens est allumée : son
//!   modèle, la machine où part le texte des documents du projet, combien sont indexés, combien en sont exclus ;
//! - `GET /api/projects/{id}/shares?profile=` -> `{"id", "owner_profile", "shared_with"}` ;
//! - `PUT /api/projects/{id}/shares {"profiles": [...], "profile"?}` -> idem : remplace la liste
//!   (`["*"]` : tous les profils, `[]` : fin du partage). Seul le propriétaire (`profile`) le peut :
//!   un profil qui voit le projet sans le posséder reçoit 403, un projet qu'il ne voit pas un 404.

use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use neo_store::{Project, StoreError, SHARE_ALL};
use serde_json::{json, Value};

use super::fs::{authed, detail, done};
use super::{session_profile, Params, RestError, Validator};
use crate::app::AppState;

const QUERY_MAX_CHARS: usize = 400;
const DEFAULT_PROFILE: &str = neo_store::profile::DEFAULT_PROFILE;

fn viewer(app: &AppState, name: Option<&str>) -> Result<String, RestError> {
    Ok(session_profile(app, name)?.unwrap_or_else(|| DEFAULT_PROFILE.to_owned()))
}

fn row(p: &Project, viewer: &str) -> Value {
    let shared = p.profile != viewer;
    let mut v = json!({
        "id": p.id,
        "name": p.name,
        "primary_path": p.primary_path,
        "folders": p.folders,
        "icon": p.icon,
        "color": p.color,
        "owner_profile": p.profile,
        "shared": shared,
        "read_only": shared,
    });
    if !shared {
        v["shared_with"] = json!(p.shared_with);
    }
    v
}

fn shares_json(p: &Project) -> Value {
    json!({"id": p.id, "owner_profile": p.profile, "shared_with": p.shared_with})
}

fn storage(e: StoreError) -> RestError {
    match e {
        StoreError::NotFound(_) => RestError::not_found("Project not found"),
        StoreError::InvalidContent(m) => RestError::bad_request(&m),
        _ => RestError::internal(),
    }
}

fn path_id(id: Result<Path<String>, PathRejection>) -> String {
    id.map(|Path(s)| s).unwrap_or_default()
}

async fn visible(app: &AppState, who: &str, id: &str) -> Result<Project, RestError> {
    let projects = app.store.list_projects_visible(who).await;
    let project = projects.map_err(storage)?.into_iter().find(|x| x.id == id);
    project.ok_or_else(|| RestError::not_found("Project not found"))
}

/// `GET /api/projects`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let login = match crate::routes_auth::authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return axum::response::IntoResponse::into_response(e),
    };
    done(
        async {
            let p = Params::parse(uri.query())?;
            let who = viewer(&app, p.get("profile"))?;
            let mut projects = app
                .store
                .list_projects_visible(&who)
                .await
                .map_err(storage)?;
            let closed = app.governance.closed_agents(&login).await;
            projects.retain(|x| !closed.contains(&x.profile));
            Ok(json!({"projects": projects.iter().map(|x| row(x, &who)).collect::<Vec<_>>()}))
        }
        .await,
    )
}

/// `GET /api/projects/{id}/documents`
pub(super) async fn documents(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let p = Params::parse(uri.query())?;
            let mut v = Validator::default();
            let limit = v.int(&p, "limit", 1, Some(30)).unwrap_or(8);
            v.finish()?;
            let q = p.get("q").unwrap_or("").trim();
            if q.is_empty() || q.chars().count() > QUERY_MAX_CHARS {
                return Err(RestError::bad_request("q must have 1 to 400 characters"));
            }
            let who = viewer(&app, p.get("profile"))?;
            let project = visible(&app, &who, &path_id(id)).await?;
            let text = super::fs::search_documents(&app, &project, q, limit).await?;
            Ok(json!({"id": project.id, "text": text}))
        }
        .await,
    )
}

/// `GET /api/projects/{id}/semantic`
pub(super) async fn semantic(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let p = Params::parse(uri.query())?;
            let who = viewer(&app, p.get("profile"))?;
            let project = visible(&app, &who, &path_id(id)).await?;
            super::fs::semantic_scope(&app, &project).await
        }
        .await,
    )
}

/// `GET /api/projects/{id}/shares`
pub(super) async fn get_shares(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let id = path_id(id);
    done(
        async {
            let p = Params::parse(uri.query())?;
            let who = viewer(&app, p.get("profile"))?;
            let project = app
                .store
                .get_project_visible(&who, &id)
                .await
                .map_err(storage)?;
            // A viewer never learns who else has the project.
            Ok(if project.profile == who {
                shares_json(&project)
            } else {
                json!({"id": project.id, "owner_profile": project.profile})
            })
        }
        .await,
    )
}

/// `PUT /api/projects/{id}/shares`
pub(super) async fn put_shares(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let id = path_id(id);
    done(
        async {
            let q = Params::parse(uri.query())?;
            let body: Value = serde_json::from_slice(&body)
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| RestError::bad_request("Invalid JSON body"))?;
            let name = body
                .get("profile")
                .and_then(Value::as_str)
                .or_else(|| q.get("profile"));
            let who = viewer(&app, name)?;
            let with: Vec<String> = match body.get("profiles") {
                Some(Value::Array(a)) => a
                    .iter()
                    .map(|v| v.as_str().map(str::to_owned))
                    .collect::<Option<_>>()
                    .ok_or_else(|| RestError::bad_request("profiles must be a list of names"))?,
                _ => {
                    return Err(RestError::bad_request(
                        "profiles is required (a list; [] stops sharing)",
                    ))
                }
            };
            let project = app
                .store
                .get_project_visible(&who, &id)
                .await
                .map_err(storage)?;
            if project.profile != who {
                return Err(detail(
                    StatusCode::FORBIDDEN,
                    "Only the owner profile can share this project",
                ));
            }
            for n in with.iter().filter(|n| n.trim() != SHARE_ALL) {
                let canon = neo_store::profile::canonical_profile_name(n)
                    .map_err(|_| RestError::bad_request("profiles holds an invalid name"))?;
                if !app.sessions.profiles.exists(&canon) {
                    return Err(RestError::bad_request(&format!(
                        "Profile '{canon}' does not exist."
                    )));
                }
            }
            let updated = app
                .store
                .set_project_shares(&who, &id, with)
                .await
                .map_err(storage)?;
            Ok(shares_json(&updated))
        }
        .await,
    )
}

/// Projets de départ : `(id, nom, icône, couleur, dossier = données de l'appli)`. `system` donne à l'agent la
/// maison de l'appli (config, skills, profils) pour qu'il l'entretienne ; les autres sont des espaces vides.
const STARTERS: [(&str, &str, &str, &str, bool); 4] = [
    ("system", "Système", "settings", "#6b7280", true),
    ("watch", "Veille", "search", "#2563eb", false),
    ("home", "Maison", "home", "#16a34a", false),
    ("work", "Travail", "briefcase", "#d97706", false),
];

/// `GET /api/projects/starters?profile=` -> `{"starters": [{id, name, icon, color, folder, created}]}`.
pub(super) async fn starters(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let p = Params::parse(uri.query())?;
            let who = viewer(&app, p.get("profile"))?;
            let own = app.store.list_projects(&who).await.map_err(storage)?;
            let rows: Vec<Value> = STARTERS
                .iter()
                .map(|(id, name, icon, color, folder)| {
                    json!({"id": id, "name": name, "icon": icon, "color": color, "folder": folder,
                           "created": own.iter().any(|x| x.name == *name)})
                })
                .collect();
            Ok(json!({"starters": rows}))
        }
        .await,
    )
}

/// `POST /api/projects/starters {"ids": [...], "profile"?}` : crée ceux qui n'existent pas encore (par nom).
pub(super) async fn create_starters(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let v: Value = serde_json::from_slice(&body)
                .map_err(|_| RestError::bad_request("invalid JSON"))?;
            let who = viewer(&app, v.get("profile").and_then(Value::as_str))?;
            let ids: Vec<&str> = v
                .get("ids")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .ok_or_else(|| RestError::bad_request("`ids` must be a list"))?;
            let home = app
                .db_path
                .parent()
                .map(|p| p.to_string_lossy().into_owned());
            let own = app.store.list_projects(&who).await.map_err(storage)?;
            let mut created = Vec::new();
            for id in ids {
                let Some((_, name, icon, color, folder)) = STARTERS.iter().find(|s| s.0 == id)
                else {
                    return Err(RestError::bad_request("unknown starter project"));
                };
                if own.iter().any(|x| x.name == *name) {
                    continue;
                }
                let folders = if *folder {
                    home.clone().into_iter().collect()
                } else {
                    vec![]
                };
                let new = neo_store::NewProject {
                    name: (*name).to_owned(),
                    folders,
                    primary_path: None,
                    icon: Some((*icon).to_owned()),
                    color: Some((*color).to_owned()),
                };
                let p = app.store.create_project(&who, new).await.map_err(storage)?;
                created.push(row(&p, &who));
            }
            Ok(json!({"ok": true, "created": created}))
        }
        .await,
    )
}
