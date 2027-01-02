//! `/api/artifacts` : les artefacts (livrables versionnés de l'agent, outil `artifact`).
//!
//! * `GET /api/artifacts?profile=&session=&kind=&q=&limit=` : la liste, du plus récent au plus ancien ;
//! * `GET /api/artifacts/{id}?version=` : l'en-tête et le contenu d'une version (la dernière par défaut) ;
//! * `GET /api/artifacts/{id}/versions` : l'historique (sans contenu) ;
//! * `PATCH /api/artifacts/{id} {"title"?, "folder_id"?, "project_id"?}` : renommer, ranger dans un dossier, rattacher
//!   à un projet (`null` détache) ;
//! * `GET /api/artifacts?folder=<id>|none&project=<id>|none` : filtres de rangement ;
//! * `GET|POST /api/artifact-folders`, `PATCH|DELETE /api/artifact-folders/{id}` : les dossiers (un niveau) ;
//! * `POST /api/artifacts/bulk {"ids", "action": "delete"|"move", "folder_id"?, "project_id"?}` : plusieurs à la fois ;
//! * `PUT /api/artifacts/{id}/content {"content","note"?,"base_version"?,"studio"?,"preview"?}` : une version
//!   écrite par la personne (409 si `base_version` n'est plus la version courante ; `studio` : fusion avec la
//!   dernière écriture du Studio ; `preview` : aperçu PNG en base64) ;
//! * `PUT|GET /api/artifacts/{id}/preview` : l'aperçu PNG de la version courante (Studio) ;
//! * `PATCH` accepte aussi `editable_by` (`owner` | `anyone`) : propriétaire et administrateurs ; en mode entreprise
//!   seuls le propriétaire, les administrateurs et, si `anyone`, tous ceux qui le voient écrivent ;
//! * `DELETE /api/artifacts/{id}`.
//!
//! En mode `enterprise` avec isolation, un login ne voit que ses artefacts et ceux sans propriétaire (créés par
//! le serveur) ; un artefact hors de portée répond 404, comme un identifiant inconnu. L'écriture est refusée au
//! lecteur par le middleware des rôles.

use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use neo_store::{
    is_media_kind, valid_artifact_id, valid_folder_id, Artifact, ArtifactPlacement, ArtifactQuery,
    StoreError, ARTIFACT_KINDS, NONE_FILTER,
};
use serde_json::{json, Value};

use super::settings::done;
use super::{session_profile, Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// Corps le plus gros accepté (un contenu d'1 Mio échappé en JSON, et la marge).
pub(super) const MAX_BODY: usize = 3 * 1024 * 1024;

fn failure(e: StoreError) -> RestError {
    match e {
        StoreError::NotFound(_) => not_found(),
        StoreError::TooLarge { max, .. } => RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("content is too large (max {max} bytes)"),
        ),
        StoreError::InvalidContent(m) => RestError::bad_request(&m),
        // Le Studio a travaillé sur une version que l'agent (ou une autre personne) a remplacée.
        StoreError::Conflict(m) => RestError::Detail(StatusCode::CONFLICT, m),
        _ => RestError::internal(),
    }
}

fn not_found() -> RestError {
    RestError::not_found("Artifact not found")
}

/// Qui demande, et le login auquel la liste est restreinte (`None` : tout).
async fn caller(app: &AppState, headers: &HeaderMap) -> Result<Option<String>, Response> {
    let id = authenticate(app, headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let role = app.governance.role(&id.login).await;
    Ok(app.governance.hidden_owner_filter(&id.login, role).await)
}

/// Qui demande : son login, son rôle et la restriction de visibilité.
pub(super) struct Who {
    pub(super) login: String,
    pub(super) admin: bool,
    pub(super) reader: bool,
    pub(super) only: Option<String>,
}

pub(super) async fn who(app: &AppState, headers: &HeaderMap) -> Result<Who, Response> {
    let id = authenticate(app, headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let role = app.governance.role(&id.login).await;
    Ok(Who {
        only: app.governance.hidden_owner_filter(&id.login, role).await,
        admin: role == neo_store::config::Role::Admin,
        reader: role == neo_store::config::Role::Reader,
        login: id.login,
    })
}

impl Who {
    fn owns(&self, a: &Artifact) -> bool {
        a.owner
            .as_deref()
            .is_none_or(|o| o.eq_ignore_ascii_case(&self.login))
    }

    /// Peut-il écrire dans cet artefact ? En mode entreprise : son propriétaire, un administrateur, ou tout le
    /// monde si le propriétaire l'a ouvert (`editable_by = anyone`) ; sans gouvernance, tout login qui le voit
    /// (le lecteur est déjà refusé par le middleware des rôles).
    pub(super) fn can_write(&self, app: &AppState, a: &Artifact) -> bool {
        !self.reader
            && (!app.governance.enterprise()
                || self.admin
                || self.owns(a)
                || a.editable_by == "anyone")
    }

    /// Peut-il régler qui modifie ? Le propriétaire et les administrateurs.
    fn can_share(&self, app: &AppState, a: &Artifact) -> bool {
        !self.reader && (!app.governance.enterprise() || self.admin || self.owns(a))
    }
}

pub(super) fn read_only() -> RestError {
    RestError::Detail(
        StatusCode::FORBIDDEN,
        "this artifact is read-only for you: its owner has not opened it for editing".into(),
    )
}

/// L'artefact `id`, s'il est à portée de ce login.
pub(super) async fn reachable(
    app: &AppState,
    only: &Option<String>,
    id: &str,
) -> Result<Artifact, RestError> {
    if !valid_artifact_id(id) {
        return Err(not_found());
    }
    let a = app.store.artifact_get(id).await.map_err(failure)?;
    if let (Some(login), Some(owner)) = (only, &a.owner) {
        if !owner.eq_ignore_ascii_case(login) {
            return Err(not_found());
        }
    }
    Ok(a)
}

fn path_id(id: Result<Path<String>, PathRejection>) -> String {
    id.map(|Path(s)| s).unwrap_or_default()
}

fn body_json(body: &[u8]) -> Result<Value, RestError> {
    if body.len() > MAX_BODY {
        return Err(RestError::Detail(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body is too large".into(),
        ));
    }
    let v: Value =
        serde_json::from_slice(body).map_err(|_| RestError::bad_request("invalid JSON"))?;
    if !v.is_object() {
        return Err(RestError::bad_request("a JSON object is expected"));
    }
    Ok(v)
}

/// `folder=` / `project=` : vide, aucun filtre ; `none`, « sans » ; sinon l'identifiant.
fn place_filter(v: Option<&str>) -> Option<String> {
    match v {
        None | Some("") => None,
        Some("none") => Some(NONE_FILTER.to_owned()),
        Some(id) => Some(id.chars().take(64).collect()),
    }
}

/// `GET /api/artifacts`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    done(list_inner(&app, only, &uri).await)
}

async fn list_inner(app: &AppState, only: Option<String>, uri: &Uri) -> Result<Value, RestError> {
    let p = Params::parse(uri.query())?;
    let profile = session_profile(app, p.get("profile"))?;
    let kind = p.get("kind").filter(|k| !k.is_empty()).map(str::to_owned);
    if let Some(k) = &kind {
        if !ARTIFACT_KINDS.contains(&k.as_str()) && !is_media_kind(k) {
            return Err(RestError::bad_request(&format!(
                "kind must be one of: {}",
                ARTIFACT_KINDS
                    .iter()
                    .chain(neo_store::ARTIFACT_MEDIA_KINDS.iter())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    }
    let limit = p
        .get("limit")
        .and_then(|l| l.parse::<u32>().ok())
        .unwrap_or(200)
        .clamp(1, 500);
    let artifacts = app
        .store
        .artifact_list(ArtifactQuery {
            profile,
            owner: only,
            session_id: p
                .get("session")
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            kind,
            text: p.get("q").map(|q| q.chars().take(200).collect()),
            folder_id: place_filter(p.get("folder")),
            project_id: place_filter(p.get("project")),
            limit,
        })
        .await
        .map_err(failure)?;
    Ok(json!({"artifacts": artifacts}))
}

/// `GET /api/artifacts/{id}`
pub(super) async fn one(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let only = w.only.clone();
    let id = path_id(id);
    done(
        async {
            let p = Params::parse(uri.query())?;
            let version = match p.get("version") {
                None | Some("") | Some("latest") => None,
                Some(v) => Some(
                    v.parse::<i64>()
                        .map_err(|_| RestError::bad_request("version must be an integer"))?,
                ),
            };
            let a = reachable(&app, &only, &id).await?;
            let v = app
                .store
                .artifact_version(&id, version)
                .await
                .map_err(failure)?;
            // Ce que la personne peut faire de cet artefact : le Studio s'ouvre en édition ou non.
            let from = app.store.artifact_handed_from(&id).await.map_err(failure)?;
            Ok(json!({
                "handed_from": from,
                "artifact": a,
                "version": v,
                "can_edit": w.can_write(&app, &a),
                "can_share": w.can_share(&app, &a),
            }))
        }
        .await,
    )
}

/// `GET /api/artifacts/{id}/versions`
pub(super) async fn versions(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            reachable(&app, &only, &id).await?;
            let v = app.store.artifact_versions(&id).await.map_err(failure)?;
            Ok(json!({"versions": v}))
        }
        .await,
    )
}

/// Un champ `folder_id` / `project_id` du corps : absent, on n'y touche pas ; `null`, on détache.
fn patch_field(v: &Value, key: &str) -> Result<Option<Option<String>>, RestError> {
    match v.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 64 => Ok(Some(Some(s.clone()))),
        Some(_) => Err(RestError::bad_request(&format!(
            "{key} must be a string or null"
        ))),
    }
}

/// Range un artefact (dossier et projet) après avoir vérifié que l'appelant voit le dossier et le projet.
async fn place(
    app: &AppState,
    only: &Option<String>,
    a: &Artifact,
    place: ArtifactPlacement,
) -> Result<Artifact, RestError> {
    if let Some(Some(f)) = &place.folder_id {
        folder_reachable(app, only, &a.profile, f).await?;
    }
    if let Some(Some(p)) = &place.project_id {
        // Un projet d'un autre profil et non partagé répond comme un projet inconnu.
        app.store
            .get_project_visible(&a.profile, p)
            .await
            .map_err(|_| RestError::not_found("Project not found"))?;
    }
    app.store
        .artifact_place(&a.id, place)
        .await
        .map_err(failure)
}

/// `PATCH /api/artifacts/{id}`
pub(super) async fn patch(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let only = w.only.clone();
    let id = path_id(id);
    done(
        async {
            let v = body_json(&body)?;
            let mut a = reachable(&app, &only, &id).await?;
            let editable = match v.get("editable_by") {
                None => None,
                Some(Value::String(e)) => Some(e.clone()),
                Some(_) => return Err(RestError::bad_request("editable_by must be a string")),
            };
            if let Some(e) = editable.as_deref() {
                if !w.can_share(&app, &a) {
                    return Err(RestError::Detail(
                        StatusCode::FORBIDDEN,
                        "only the owner can change who may edit this artifact".into(),
                    ));
                }
                a = app
                    .store
                    .artifact_set_editable(&id, e)
                    .await
                    .map_err(failure)?;
            }
            let title = match v.get("title") {
                None => None,
                Some(Value::String(t)) => Some(t.clone()),
                Some(_) => return Err(RestError::bad_request("title must be a string")),
            };
            let placement = ArtifactPlacement {
                folder_id: patch_field(&v, "folder_id")?,
                project_id: patch_field(&v, "project_id")?,
            };
            let moves = placement.folder_id.is_some() || placement.project_id.is_some();
            if title.is_none() && !moves && editable.is_none() {
                return Err(RestError::bad_request(
                    "title, folder_id, project_id or editable_by is required",
                ));
            }
            if moves {
                a = place(&app, &only, &a, placement).await?;
            }
            if let Some(t) = title {
                a = app.store.artifact_rename(&id, &t).await.map_err(failure)?;
            }
            Ok(json!({"ok": true, "artifact": a}))
        }
        .await,
    )
}

/// `POST /api/artifacts/bulk {ids, action, folder_id?, project_id?}` : supprime ou range plusieurs artefacts.
/// Un identifiant hors de portée ou inconnu est compté dans `skipped`, sans rien révéler.
pub(super) async fn bulk(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    done(
        async {
            let v = body_json(&body)?;
            let ids: Vec<String> = v
                .get("ids")
                .and_then(Value::as_array)
                .ok_or_else(|| RestError::bad_request("ids is required"))?
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect();
            if ids.is_empty() || ids.len() > MAX_BULK {
                return Err(RestError::bad_request(&format!(
                    "ids must hold 1 to {MAX_BULK} artifacts"
                )));
            }
            let action = v.get("action").and_then(Value::as_str).unwrap_or("");
            let placement = ArtifactPlacement {
                folder_id: patch_field(&v, "folder_id")?,
                project_id: patch_field(&v, "project_id")?,
            };
            match action {
                "delete" => {}
                "move" if placement.folder_id.is_some() || placement.project_id.is_some() => {}
                "move" => {
                    return Err(RestError::bad_request(
                        "folder_id or project_id is required",
                    ))
                }
                _ => return Err(RestError::bad_request("action must be delete or move")),
            }
            let (mut done_n, mut skipped) = (0usize, 0usize);
            for id in &ids {
                let Ok(a) = reachable(&app, &only, id).await else {
                    skipped += 1;
                    continue;
                };
                let r = if action == "delete" {
                    app.store.artifact_delete(id).await.map(|_| ())
                } else {
                    // Le dossier et le projet sont jugés à chaque artefact (profil de l'artefact).
                    match place(&app, &only, &a, placement.clone()).await {
                        Ok(_) => Ok(()),
                        Err(_) => {
                            skipped += 1;
                            continue;
                        }
                    }
                };
                match r {
                    Ok(()) => done_n += 1,
                    Err(e) => return Err(failure(e)),
                }
            }
            Ok(json!({"ok": true, "done": done_n, "skipped": skipped}))
        }
        .await,
    )
}

/// Artefacts traités au plus par appel groupé.
const MAX_BULK: usize = 200;

// ---------------------------------------------------------------- dossiers

/// Le dossier `id`, s'il est du profil et à portée de ce login (sans propriétaire : à tous).
async fn folder_reachable(
    app: &AppState,
    only: &Option<String>,
    profile: &str,
    id: &str,
) -> Result<neo_store::ArtifactFolder, RestError> {
    let nf = || RestError::not_found("Folder not found");
    if !valid_folder_id(id) {
        return Err(nf());
    }
    let f = app.store.artifact_folder(id).await.map_err(|_| nf())?;
    if f.profile != profile {
        return Err(nf());
    }
    if let (Some(login), Some(owner)) = (only, &f.owner) {
        if !owner.eq_ignore_ascii_case(login) {
            return Err(nf());
        }
    }
    Ok(f)
}

/// Le login qui possède un nouveau dossier : l'appelant lui-même ; `None` (mode sans isolation) : personne.
async fn folder_owner(app: &AppState, headers: &HeaderMap) -> Result<Option<String>, Response> {
    let id = authenticate(app, headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let role = app.governance.role(&id.login).await;
    Ok(app
        .governance
        .hidden_owner_filter(&id.login, role)
        .await
        .map(|_| id.login))
}

/// `GET /api/artifact-folders?profile=`
pub(super) async fn folders(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    done(
        async {
            let p = Params::parse(uri.query())?;
            let profile =
                session_profile(&app, p.get("profile"))?.unwrap_or_else(|| "default".into());
            let f = app
                .store
                .artifact_folders(&profile, only.as_deref())
                .await
                .map_err(failure)?;
            Ok(json!({"folders": f}))
        }
        .await,
    )
}

/// `POST /api/artifact-folders {"name", "profile"?}`
pub(super) async fn folder_create(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let owner = match folder_owner(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    done(
        async {
            let v = body_json(&body)?;
            let p = Params::parse(uri.query())?;
            let profile =
                session_profile(&app, p.get("profile"))?.unwrap_or_else(|| "default".into());
            let name = v
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| RestError::bad_request("name is required"))?;
            let f = app
                .store
                .artifact_folder_create(&profile, owner.as_deref(), name)
                .await
                .map_err(failure)?;
            Ok(json!({"ok": true, "folder": f}))
        }
        .await,
    )
}

/// `PATCH /api/artifact-folders/{id} {"name"}`
pub(super) async fn folder_rename(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            let v = body_json(&body)?;
            let name = v
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| RestError::bad_request("name is required"))?;
            let cur = app
                .store
                .artifact_folder(&id)
                .await
                .map_err(|_| RestError::not_found("Folder not found"))?;
            folder_reachable(&app, &only, &cur.profile, &id).await?;
            let f = app
                .store
                .artifact_folder_rename(&id, name)
                .await
                .map_err(failure)?;
            Ok(json!({"ok": true, "folder": f}))
        }
        .await,
    )
}

/// `DELETE /api/artifact-folders/{id}` : ses artefacts reviennent à la racine.
pub(super) async fn folder_delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            let cur = app
                .store
                .artifact_folder(&id)
                .await
                .map_err(|_| RestError::not_found("Folder not found"))?;
            folder_reachable(&app, &only, &cur.profile, &id).await?;
            app.store
                .artifact_folder_delete(&id)
                .await
                .map_err(failure)?;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}

/// `PUT /api/artifacts/{id}/content {"content", "note"?, "base_version"?, "studio"?, "preview"?}`
///
/// `base_version` : la version sur laquelle la personne a travaillé (409 si l'agent en a écrit une autre
/// entre-temps) ; `studio` : écriture automatique du Studio, fusionnée avec la précédente ; `preview` : aperçu
/// PNG en base64.
pub(super) async fn put_content(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            let v = body_json(&body)?;
            let a = reachable(&app, &w.only, &id).await?;
            if !w.can_write(&app, &a) {
                return Err(read_only());
            }
            let content = v
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| RestError::bad_request("content is required"))?;
            let note = v.get("note").and_then(Value::as_str).unwrap_or("");
            let base_version = match v.get("base_version") {
                None | Some(Value::Null) => None,
                Some(b) => Some(
                    b.as_i64()
                        .ok_or_else(|| RestError::bad_request("base_version must be an integer"))?,
                ),
            };
            let preview = match v.get("preview") {
                None | Some(Value::Null) => None,
                Some(Value::String(p)) => {
                    check_png(p)?;
                    Some(p.as_str())
                }
                Some(_) => return Err(RestError::bad_request("preview must be a string")),
            };
            let studio = v.get("studio").and_then(Value::as_bool).unwrap_or(false);
            let a = app
                .store
                .artifact_write_with(
                    &id,
                    content,
                    note,
                    "user",
                    neo_store::WriteOpts {
                        base_version,
                        studio,
                        preview,
                    },
                )
                .await
                .map_err(failure)?;
            Ok(json!({"ok": true, "artifact": a}))
        }
        .await,
    )
}

/// Un aperçu : du base64 qui décode en PNG.
fn check_png(b64: &str) -> Result<(), RestError> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .map_err(|_| RestError::bad_request("preview must be base64"))?;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(())
    } else {
        Err(RestError::bad_request("preview must be a PNG image"))
    }
}

/// `PUT /api/artifacts/{id}/preview {"version", "png"}` : l'aperçu de la version courante (envoyé par le
/// Studio après un export), et `GET` : l'image.
pub(super) async fn put_preview(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            let v = body_json(&body)?;
            let a = reachable(&app, &w.only, &id).await?;
            if !w.can_write(&app, &a) {
                return Err(read_only());
            }
            let version = v
                .get("version")
                .and_then(Value::as_i64)
                .ok_or_else(|| RestError::bad_request("version is required"))?;
            let png = v
                .get("png")
                .and_then(Value::as_str)
                .ok_or_else(|| RestError::bad_request("png is required"))?;
            check_png(png)?;
            app.store
                .artifact_set_preview(&id, version, png)
                .await
                .map_err(failure)?;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}

pub(super) async fn get_preview(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    use base64::Engine;
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let id = path_id(id);
    let r = async {
        reachable(&app, &only, &id).await?;
        let p = app.store.artifact_preview(&id).await.map_err(failure)?;
        let b64 = p.ok_or_else(|| RestError::not_found("No preview"))?;
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| RestError::internal())
    }
    .await;
    match r {
        Ok(bytes) => (
            [
                (axum::http::header::CONTENT_TYPE, "image/png"),
                (axum::http::header::CACHE_CONTROL, "private, no-cache"),
                (axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => e.into_response(),
    }
}

/// `DELETE /api/artifacts/{id}`
pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let only = match caller(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    let id = path_id(id);
    done(
        async {
            reachable(&app, &only, &id).await?;
            app.store.artifact_delete(&id).await.map_err(failure)?;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}
