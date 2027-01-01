//! SCIM 2.0 (RFC 7643, 7644) : l'IdP (Okta, Entra ID, Keycloak, OneLogin…) provisionne les logins et leurs
//! groupes.
//!
//! * `GET|POST /scim/v2/Users`, `GET|PUT|PATCH|DELETE /scim/v2/Users/{id}` ;
//! * `GET|POST /scim/v2/Groups`, `GET|PUT|PATCH|DELETE /scim/v2/Groups/{id}` ;
//! * `GET /scim/v2/ServiceProviderConfig`, `/ResourceTypes`, `/Schemas`.
//!
//! Actif seulement en mode `enterprise` avec `enterprise.scim.enabled` (sinon 404). L'IdP s'authentifie par
//! `Authorization: Bearer <jeton>` (la variable nommée par `enterprise.scim.token_env`), PAS par l'identité du
//! proxy SSO : ces routes sont hors du contrôle d'identité, et le proxy doit les laisser passer
//! (`--skip-auth-route=^/scim/` pour oauth2-proxy).
//!
//! `userName` est le login (l'adresse que le proxy SSO transmet). Un `userName` ne change pas : un IdP qui le
//! renomme reçoit 400 (`mutability`) ; déprovisionnez puis reprovisionnez. `DELETE` d'un utilisateur le
//! désactive et le retire de ses groupes, sans effacer ses conversations (l'effacement RGPD reste
//! `DELETE /api/users/{login}`). Filtres pris en charge : `attribut eq "valeur"` sur `userName`, `externalId`,
//! `id` (utilisateurs) et `displayName`, `externalId`, `id` (groupes).

// Les erreurs sont des `Response` SCIM prêtes à rendre, une par requête : leur taille ne coûte rien.
#![allow(clippy::result_large_err)]

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use neo_store::{GroupMembersChange, ScimGroup, ScimUser, ScimUserFields, StoreError};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::app::AppState;

const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const PATCH_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";
/// Corps d'une requête SCIM au plus (un groupe de 20 000 membres tient dans ~1 Mo).
const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_COUNT: usize = 200;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/scim/v2/Users", get(list_users).post(create_user))
        .route(
            "/scim/v2/Users/{id}",
            get(get_user)
                .put(put_user)
                .patch(patch_user)
                .delete(delete_user),
        )
        .route("/scim/v2/Groups", get(list_groups).post(create_group))
        .route(
            "/scim/v2/Groups/{id}",
            get(get_group)
                .put(put_group)
                .patch(patch_group)
                .delete(delete_group),
        )
        .route(
            "/scim/v2/ServiceProviderConfig",
            get(service_provider_config),
        )
        .route("/scim/v2/ResourceTypes", get(resource_types))
        .route("/scim/v2/Schemas", get(schemas))
}

// ------------------------------------------------------------------ réponses

fn scim(status: StatusCode, v: Value) -> Response {
    (
        status,
        [(http::header::CONTENT_TYPE, "application/scim+json")],
        v.to_string(),
    )
        .into_response()
}

fn error(status: StatusCode, scim_type: Option<&str>, detail: &str) -> Response {
    let mut v = json!({
        "schemas": [ERROR_SCHEMA],
        "status": status.as_u16().to_string(),
        "detail": detail,
    });
    if let Some(t) = scim_type {
        v["scimType"] = json!(t);
    }
    scim(status, v)
}

fn bad(scim_type: &str, detail: &str) -> Response {
    error(StatusCode::BAD_REQUEST, Some(scim_type), detail)
}

fn store_error(e: StoreError) -> Response {
    match e {
        StoreError::NotFound(m) => error(StatusCode::NOT_FOUND, None, &format!("{m} not found")),
        StoreError::Conflict(m) => error(StatusCode::CONFLICT, Some("uniqueness"), &m),
        StoreError::InvalidContent(m) => bad("invalidValue", &format!("invalid {m}")),
        StoreError::TooLarge { max, .. } => bad("tooMany", &format!("at most {max}")),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, None, "internal error"),
    }
}

fn iso(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Jours depuis 1970 -> date civile (algorithme de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn user_json(u: &ScimUser) -> Value {
    let mut v = json!({
        "schemas": [USER_SCHEMA],
        "id": u.id,
        "userName": u.login,
        "active": u.active,
        "groups": u.groups.iter().map(|(id, name)| json!({
            "value": id, "display": name, "$ref": format!("Groups/{id}"),
        })).collect::<Vec<_>>(),
        "meta": {
            "resourceType": "User",
            "created": iso(u.created),
            "lastModified": iso(u.updated),
            "location": format!("/scim/v2/Users/{}", u.id),
        },
    });
    if let Some(e) = &u.external_id {
        v["externalId"] = json!(e);
    }
    if let Some(d) = &u.display_name {
        v["displayName"] = json!(d);
    }
    if u.login.contains('@') {
        v["emails"] = json!([{ "value": u.login, "primary": true, "type": "work" }]);
    }
    v
}

fn group_json(g: &ScimGroup) -> Value {
    let mut v = json!({
        "schemas": [GROUP_SCHEMA],
        "id": g.id,
        "displayName": g.display_name,
        "members": g.members.iter().filter(|(id, _)| !id.is_empty()).map(|(id, login)| json!({
            "value": id, "display": login, "$ref": format!("Users/{id}"),
        })).collect::<Vec<_>>(),
        "meta": {
            "resourceType": "Group",
            "created": iso(g.created),
            "lastModified": iso(g.updated),
            "location": format!("/scim/v2/Groups/{}", g.id),
        },
    });
    if let Some(e) = &g.external_id {
        v["externalId"] = json!(e);
    }
    v
}

fn list(total: usize, start: usize, items: Vec<Value>) -> Response {
    scim(
        StatusCode::OK,
        json!({
            "schemas": [LIST_SCHEMA],
            "totalResults": total,
            "startIndex": start + 1,
            "itemsPerPage": items.len(),
            "Resources": items,
        }),
    )
}

// ------------------------------------------------------------------ authentification

/// L'IdP : SCIM actif et jeton exact. `Err` : la réponse à rendre (404 si SCIM est éteint, 401 sinon).
fn check(app: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    if !app.governance.scim_enabled() {
        return Err(error(StatusCode::NOT_FOUND, None, "SCIM is disabled"));
    }
    let want = app
        .config
        .enterprise
        .scim
        .token_env
        .as_deref()
        .and_then(|n| app.secrets.resolve(n))
        .filter(|t| t.len() >= 16);
    let got = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    match (want, got) {
        (Some(w), Some(g)) => {
            use subtle::ConstantTimeEq;
            if bool::from(g.as_bytes().ct_eq(w.as_bytes())) {
                Ok(())
            } else {
                app.governance
                    .audit("scim", "scim.auth", "", "denied", json!({}));
                Err(error(StatusCode::UNAUTHORIZED, None, "invalid token"))
            }
        }
        (None, _) => Err(error(
            StatusCode::SERVICE_UNAVAILABLE,
            None,
            "the SCIM token is not set (enterprise.scim.token_env, at least 16 characters)",
        )),
        (_, None) => Err(error(
            StatusCode::UNAUTHORIZED,
            None,
            "bearer token required",
        )),
    }
}

fn body_json(body: &Bytes) -> Result<Map<String, Value>, Response> {
    if body.len() > MAX_BODY {
        return Err(error(
            StatusCode::PAYLOAD_TOO_LARGE,
            None,
            "request too large",
        ));
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(bad("invalidSyntax", "a JSON object is expected")),
    }
}

// ------------------------------------------------------------------ filtres et pages

#[derive(Deserialize, Default)]
pub(super) struct ListParams {
    filter: Option<String>,
    #[serde(rename = "startIndex")]
    start_index: Option<usize>,
    count: Option<usize>,
}

impl ListParams {
    fn page(&self) -> (usize, usize) {
        (
            self.start_index.unwrap_or(1).max(1) - 1,
            self.count.unwrap_or(100).min(MAX_COUNT),
        )
    }
}

/// `attr eq "valeur"` : `(attr en minuscules, valeur)`.
fn parse_filter(f: &str) -> Option<(String, String)> {
    let f = f.trim();
    let (attr, rest) = f.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (op, value) = rest.split_once(char::is_whitespace)?;
    if !op.eq_ignore_ascii_case("eq") {
        return None;
    }
    let value: String = serde_json::from_str(value.trim()).ok()?;
    Some((attr.to_ascii_lowercase(), value))
}

/// Booléen SCIM : `true` ou, comme l'envoie Entra ID, `"True"`.
fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Some(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

fn as_opt_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

// ------------------------------------------------------------------ utilisateurs

async fn list_users(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<ListParams>,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let (start, count) = p.page();
    let (mut login, mut external) = (None, None);
    if let Some(f) = &p.filter {
        match parse_filter(f) {
            Some((a, v)) if a == "username" => login = Some(v),
            Some((a, v)) if a == "externalid" => external = Some(v),
            Some((a, v)) if a == "id" => {
                return match app.store.scim_user(&v).await {
                    Ok(Some(u)) => list(1, 0, vec![user_json(&u)]),
                    Ok(None) => list(0, 0, vec![]),
                    Err(e) => store_error(e),
                };
            }
            _ => {
                return bad(
                    "invalidFilter",
                    "supported: userName, externalId or id eq \"value\"",
                )
            }
        }
    }
    match app.store.scim_users(login, external, start, count).await {
        Ok((total, rows)) => list(total, start, rows.iter().map(user_json).collect()),
        Err(e) => store_error(e),
    }
}

async fn get_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    match app.store.scim_user(&id).await {
        Ok(Some(u)) => scim(StatusCode::OK, user_json(&u)),
        Ok(None) => error(StatusCode::NOT_FOUND, None, "user not found"),
        Err(e) => store_error(e),
    }
}

/// Les attributs pris d'une ressource User complète (POST, PUT). Le login est en minuscules : c'est la forme
/// que le proxy SSO transmet le plus souvent, et la comparaison des logins ignore la casse.
fn user_fields(m: &Map<String, Value>) -> Result<(String, ScimUserFields), Response> {
    let login = m
        .get("userName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("invalidValue", "userName is required"))?;
    let active = match m.get("active") {
        None | Some(Value::Null) => true,
        Some(v) => as_bool(v).ok_or_else(|| bad("invalidValue", "active must be a boolean"))?,
    };
    let display_name = m.get("displayName").and_then(as_opt_string).or_else(|| {
        let n = m.get("name")?;
        n.get("formatted").and_then(as_opt_string).or_else(|| {
            let parts: Vec<&str> = ["givenName", "familyName"]
                .iter()
                .filter_map(|k| n.get(*k).and_then(Value::as_str))
                .collect();
            (!parts.is_empty()).then(|| parts.join(" "))
        })
    });
    Ok((
        login.to_owned(),
        ScimUserFields {
            external_id: m.get("externalId").and_then(as_opt_string),
            display_name,
            active,
        },
    ))
}

async fn create_user(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let m = match body_json(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let (login, f) = match user_fields(&m) {
        Ok(x) => x,
        Err(r) => return r,
    };
    if !crate::auth::identity::login_allowed(&app.config.auth.allowed_logins, &login) {
        return bad(
            "invalidValue",
            "userName is not admitted by auth.allowed_logins",
        );
    }
    match app.store.scim_create_user(&login, f).await {
        Ok(u) => {
            app.governance.forget(&u.login);
            app.governance.audit(
                "scim",
                "scim.user.create",
                &u.login,
                "ok",
                json!({"active": u.active}),
            );
            if !u.active && app.close_access("scim", &u.login).await.is_err() {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    None,
                    "not all access was closed: send it again",
                );
            }
            scim(StatusCode::CREATED, user_json(&u))
        }
        Err(e) => store_error(e),
    }
}

async fn put_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let m = match body_json(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let (login, f) = match user_fields(&m) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let current = match app.store.scim_user(&id).await {
        Ok(Some(u)) => u,
        Ok(None) => return error(StatusCode::NOT_FOUND, None, "user not found"),
        Err(e) => return store_error(e),
    };
    if !current.login.eq_ignore_ascii_case(&login) {
        return bad(
            "mutability",
            "userName cannot change: deprovision, then provision the new login",
        );
    }
    save_user(&app, &id, f, "scim.user.replace").await
}

/// The directory disabled `login`: when work of theirs is running or waiting, the administrators are told
/// (audit log, activity feed, webhooks and the devices of those named in `enterprise.admins`). Nothing is stopped
/// or moved here.
async fn tell_of_work_left(app: &AppState, login: &str) {
    let Ok(held) = app.store.holdings(login).await else {
        app.sessions
            .log
            .warn("scim: the work left by a disabled account could not be read");
        return;
    };
    let mut running = 0;
    for (s, _) in app.sessions.registry.running_turns() {
        let id = neo_store::SessionId(s.stored_id.clone());
        let owner = app.store.session_owner(&id).await;
        if owner.is_ok_and(|o| o.is_some_and(|o| o.eq_ignore_ascii_case(login))) {
            running += 1;
        }
    }
    if running + held.scheduled_tasks + held.kanban_tasks == 0 {
        return;
    }
    let what = json!({
        "name": login,
        "running": running,
        "scheduled_tasks": held.scheduled_tasks,
        "kanban_tasks": held.kanban_tasks,
    });
    app.governance
        .audit("scim", "account.work_left", login, "ok", what.clone());
    app.sessions.notify_webhook("account.work_left", what, None);
    if let Some(push) = app.sessions.push.get() {
        let note = format!(
            "{login} was disabled by the directory with work left: {running} running, {} scheduled, {} on the board.",
            held.scheduled_tasks, held.kanban_tasks
        );
        for admin in &app.config.enterprise.admins {
            if !admin.contains('*') {
                push.announce(
                    "",
                    neo_store::profile::DEFAULT_PROFILE,
                    crate::push::web::Audience::Person(admin.clone()),
                    &note,
                );
            }
        }
    }
}

async fn save_user(app: &AppState, id: &str, f: ScimUserFields, action: &str) -> Response {
    // Only when this change is the one that disables: a directory repeats itself.
    let was_active = matches!(app.store.scim_user(id).await, Ok(Some(u)) if u.active);
    match app.store.scim_update_user(id, f).await {
        Ok(u) => {
            app.governance.forget(&u.login);
            app.governance
                .audit("scim", action, &u.login, "ok", json!({"active": u.active}));
            if !u.active && was_active {
                // Before access is closed, which stops what runs.
                tell_of_work_left(app, &u.login).await;
            }
            if !u.active && app.close_access("scim", &u.login).await.is_err() {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    None,
                    "not all access was closed: send it again",
                );
            }
            scim(StatusCode::OK, user_json(&u))
        }
        Err(e) => store_error(e),
    }
}

/// Les opérations d'un PATCH : `(op en minuscules, chemin, valeur)`.
fn patch_ops(m: &Map<String, Value>) -> Result<Vec<(String, Option<String>, Value)>, Response> {
    let schemas_ok = m
        .get("schemas")
        .and_then(Value::as_array)
        .is_none_or(|a| a.iter().any(|s| s.as_str() == Some(PATCH_SCHEMA)));
    if !schemas_ok {
        return Err(bad("invalidSyntax", "PatchOp schema expected"));
    }
    let ops = m
        .get("Operations")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("invalidSyntax", "Operations is required"))?;
    if ops.len() > 1000 {
        return Err(bad("tooMany", "at most 1000 operations"));
    }
    ops.iter()
        .map(|o| {
            let op = o
                .get("op")
                .and_then(Value::as_str)
                .map(str::to_ascii_lowercase)
                .filter(|op| op == "add" || op == "replace" || op == "remove")
                .ok_or_else(|| bad("invalidSyntax", "op must be add, replace or remove"))?;
            let path = o.get("path").and_then(Value::as_str).map(str::to_owned);
            Ok((op, path, o.get("value").cloned().unwrap_or(Value::Null)))
        })
        .collect()
}

async fn patch_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let m = match body_json(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let ops = match patch_ops(&m) {
        Ok(o) => o,
        Err(r) => return r,
    };
    let u = match app.store.scim_user(&id).await {
        Ok(Some(u)) => u,
        Ok(None) => return error(StatusCode::NOT_FOUND, None, "user not found"),
        Err(e) => return store_error(e),
    };
    let mut f = ScimUserFields {
        external_id: u.external_id.clone(),
        display_name: u.display_name.clone(),
        active: u.active,
    };
    for (op, path, value) in ops {
        // Sans chemin, la valeur est un objet d'attributs (Okta, Entra ID).
        let pairs: Vec<(String, Value)> = match path {
            Some(p) => vec![(p, value)],
            None => match value {
                Value::Object(o) => o.into_iter().collect(),
                _ => return bad("invalidSyntax", "a value object is expected without a path"),
            },
        };
        for (attr, v) in pairs {
            let v = if op == "remove" { Value::Null } else { v };
            match attr.to_ascii_lowercase().as_str() {
                "active" => match as_bool(&v) {
                    Some(b) => f.active = b,
                    None => return bad("invalidValue", "active must be a boolean"),
                },
                "displayname" => f.display_name = as_opt_string(&v),
                "externalid" => f.external_id = as_opt_string(&v),
                "username" => {
                    if as_opt_string(&v).is_none_or(|n| !n.eq_ignore_ascii_case(&u.login)) {
                        return bad("mutability", "userName cannot change");
                    }
                }
                // Attributs que Neo ne garde pas (nom, e-mails, titre…) : ignorés, comme le permet la RFC
                // pour un service qui ne les gère pas.
                _ => {}
            }
        }
    }
    save_user(&app, &id, f, "scim.user.patch").await
}

async fn delete_user(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let was_active = matches!(app.store.scim_user(&id).await, Ok(Some(u)) if u.active);
    match app.store.scim_delete_user(&id).await {
        Ok(login) => {
            app.governance.forget(&login);
            app.governance
                .audit("scim", "scim.user.delete", &login, "ok", json!({}));
            if was_active {
                tell_of_work_left(&app, &login).await;
            }
            if app.close_access("scim", &login).await.is_err() {
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    None,
                    "not all access was closed: send it again",
                );
            }
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => store_error(e),
    }
}

// ------------------------------------------------------------------ groupes

async fn list_groups(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(p): Query<ListParams>,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let (start, count) = p.page();
    let (mut name, mut external) = (None, None);
    if let Some(f) = &p.filter {
        match parse_filter(f) {
            Some((a, v)) if a == "displayname" => name = Some(v),
            Some((a, v)) if a == "externalid" => external = Some(v),
            Some((a, v)) if a == "id" => {
                return match app.store.scim_group(&v).await {
                    Ok(Some(g)) => list(1, 0, vec![group_json(&g)]),
                    Ok(None) => list(0, 0, vec![]),
                    Err(e) => store_error(e),
                };
            }
            _ => {
                return bad(
                    "invalidFilter",
                    "supported: displayName, externalId or id eq \"value\"",
                )
            }
        }
    }
    match app.store.scim_groups(name, external, start, count).await {
        Ok((total, rows)) => list(total, start, rows.iter().map(group_json).collect()),
        Err(e) => store_error(e),
    }
}

async fn get_group(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    match app.store.scim_group(&id).await {
        Ok(Some(g)) => scim(StatusCode::OK, group_json(&g)),
        Ok(None) => error(StatusCode::NOT_FOUND, None, "group not found"),
        Err(e) => store_error(e),
    }
}

/// Les identifiants d'une liste `members` (`[{"value": id}, …]`).
fn member_ids(v: &Value) -> Result<Vec<String>, Response> {
    let items = match v {
        Value::Null => return Ok(vec![]),
        Value::Array(a) => a.as_slice(),
        Value::Object(_) => std::slice::from_ref(v),
        _ => return Err(bad("invalidValue", "members must be a list")),
    };
    items
        .iter()
        .map(|m| {
            m.get("value")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| bad("invalidValue", "each member needs a value"))
        })
        .collect()
}

/// Groupes et logins changés : les rôles sont relus à la prochaine requête des membres touchés.
fn refresh(app: &AppState, before: &[(String, String)], after: &ScimGroup) {
    for (_, l) in before.iter().chain(after.members.iter()) {
        app.governance.forget(l);
    }
}

async fn create_group(State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let m = match body_json(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let Some(name) = m.get("displayName").and_then(Value::as_str) else {
        return bad("invalidValue", "displayName is required");
    };
    let members = match member_ids(m.get("members").unwrap_or(&Value::Null)) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let external = m.get("externalId").and_then(as_opt_string);
    match app.store.scim_create_group(name, external, members).await {
        Ok(g) => {
            refresh(&app, &[], &g);
            app.governance.audit(
                "scim",
                "scim.group.create",
                &g.display_name,
                "ok",
                json!({"members": g.members.len()}),
            );
            scim(StatusCode::CREATED, group_json(&g))
        }
        Err(e) => store_error(e),
    }
}

async fn put_group(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let m = match body_json(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let Some(name) = m.get("displayName").and_then(Value::as_str) else {
        return bad("invalidValue", "displayName is required");
    };
    let members = match member_ids(m.get("members").unwrap_or(&Value::Null)) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let external = Some(m.get("externalId").and_then(as_opt_string));
    save_group(
        &app,
        &id,
        Some(name.to_owned()),
        external,
        GroupMembersChange::Replace(members),
        "scim.group.replace",
    )
    .await
}

async fn save_group(
    app: &AppState,
    id: &str,
    name: Option<String>,
    external: Option<Option<String>>,
    change: GroupMembersChange,
    action: &str,
) -> Response {
    let before = match app.store.scim_group(id).await {
        Ok(Some(g)) => g.members,
        Ok(None) => return error(StatusCode::NOT_FOUND, None, "group not found"),
        Err(e) => return store_error(e),
    };
    match app
        .store
        .scim_update_group(id, name, external, change)
        .await
    {
        Ok(g) => {
            refresh(app, &before, &g);
            app.governance.audit(
                "scim",
                action,
                &g.display_name,
                "ok",
                json!({"members": g.members.len()}),
            );
            scim(StatusCode::OK, group_json(&g))
        }
        Err(e) => store_error(e),
    }
}

/// `members[value eq "id"]` : l'identifiant visé.
fn member_selector(path: &str) -> Option<String> {
    let inner = path
        .strip_prefix("members[")
        .or_else(|| path.strip_prefix("Members["))?
        .strip_suffix(']')?;
    let (attr, v) = parse_filter(inner)?;
    (attr == "value").then_some(v)
}

async fn patch_group(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let m = match body_json(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let ops = match patch_ops(&m) {
        Ok(o) => o,
        Err(r) => return r,
    };
    // Chaque opération est appliquée à son tour : un PATCH ajoute et retire souvent dans le même envoi.
    for (op, path, value) in ops {
        let mut name = None;
        let mut external = None;
        let mut change = GroupMembersChange::Keep;
        match path.as_deref() {
            Some(p) if p.eq_ignore_ascii_case("members") => {
                let ids = match member_ids(&value) {
                    Ok(x) => x,
                    Err(r) => return r,
                };
                change = match op.as_str() {
                    "add" => GroupMembersChange::Add(ids),
                    "replace" => GroupMembersChange::Replace(ids),
                    _ if ids.is_empty() => GroupMembersChange::RemoveAll,
                    _ => GroupMembersChange::Remove(ids),
                };
            }
            Some(p) if member_selector(p).is_some() => {
                if op != "remove" {
                    return bad(
                        "invalidPath",
                        "only remove is supported on members[value eq …]",
                    );
                }
                change = GroupMembersChange::Remove(vec![member_selector(p).unwrap_or_default()]);
            }
            Some(p) if p.eq_ignore_ascii_case("displayName") => match as_opt_string(&value) {
                Some(n) if op != "remove" => name = Some(n),
                _ => return bad("invalidValue", "displayName must be a string"),
            },
            Some(p) if p.eq_ignore_ascii_case("externalId") => {
                external = Some(if op == "remove" {
                    None
                } else {
                    as_opt_string(&value)
                });
            }
            Some(_) => {}
            None => {
                let Value::Object(o) = value else {
                    return bad("invalidSyntax", "a value object is expected without a path");
                };
                for (k, v) in o {
                    match k.to_ascii_lowercase().as_str() {
                        "displayname" => name = as_opt_string(&v),
                        "externalid" => external = Some(as_opt_string(&v)),
                        "members" => {
                            let ids = match member_ids(&v) {
                                Ok(x) => x,
                                Err(r) => return r,
                            };
                            change = if op == "add" {
                                GroupMembersChange::Add(ids)
                            } else {
                                GroupMembersChange::Replace(ids)
                            };
                        }
                        _ => {}
                    }
                }
            }
        }
        let r = save_group(&app, &id, name, external, change, "scim.group.patch").await;
        if r.status() != StatusCode::OK {
            return r;
        }
    }
    // Entra ID et Okta acceptent 204 ; rendre la ressource sert les autres.
    match app.store.scim_group(&id).await {
        Ok(Some(g)) => scim(StatusCode::OK, group_json(&g)),
        Ok(None) => error(StatusCode::NOT_FOUND, None, "group not found"),
        Err(e) => store_error(e),
    }
}

async fn delete_group(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    match app.store.scim_delete_group(&id).await {
        Ok(members) => {
            for l in &members {
                app.governance.forget(l);
            }
            app.governance.audit(
                "scim",
                "scim.group.delete",
                &id,
                "ok",
                json!({"members": members.len()}),
            );
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => store_error(e),
    }
}

// ------------------------------------------------------------------ découverte

async fn service_provider_config(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    scim(
        StatusCode::OK,
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig"],
            "documentationUri": "https://github.com/NikkoAKstd/neo/blob/main/docs/enterprise.md",
            "patch": { "supported": true },
            "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
            "filter": { "supported": true, "maxResults": MAX_COUNT },
            "changePassword": { "supported": false },
            "sort": { "supported": false },
            "etag": { "supported": false },
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "Bearer token",
                "description": "The token named by enterprise.scim.token_env",
                "primary": true,
            }],
        }),
    )
}

async fn resource_types(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let items = vec![
        json!({"schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"], "id": "User", "name": "User",
               "endpoint": "/Users", "schema": USER_SCHEMA}),
        json!({"schemas": ["urn:ietf:params:scim:schemas:core:2.0:ResourceType"], "id": "Group", "name": "Group",
               "endpoint": "/Groups", "schema": GROUP_SCHEMA}),
    ];
    list(2, 0, items)
}

async fn schemas(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = check(&app, &headers) {
        return r;
    }
    let attr = |name: &str, ty: &str, required: bool, mutability: &str| {
        json!({"name": name, "type": ty, "multiValued": false, "required": required,
               "mutability": mutability, "returned": "default", "uniqueness": "none", "caseExact": false})
    };
    let items = vec![
        json!({"id": USER_SCHEMA, "name": "User", "attributes": [
            attr("userName", "string", true, "immutable"),
            attr("displayName", "string", false, "readWrite"),
            attr("externalId", "string", false, "readWrite"),
            attr("active", "boolean", false, "readWrite"),
        ]}),
        json!({"id": GROUP_SCHEMA, "name": "Group", "attributes": [
            attr("displayName", "string", true, "readWrite"),
            attr("externalId", "string", false, "readWrite"),
            json!({"name": "members", "type": "complex", "multiValued": true, "required": false,
                   "mutability": "readWrite", "returned": "default"}),
        ]}),
    ];
    list(2, 0, items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_and_dates() {
        assert_eq!(
            parse_filter(r#"userName eq "Alice@Example.com""#),
            Some(("username".into(), "Alice@Example.com".into()))
        );
        assert_eq!(parse_filter(r#"userName co "a""#), None);
        assert_eq!(
            member_selector(r#"members[value eq "abc"]"#),
            Some("abc".into())
        );
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_700_000_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(as_bool(&json!("False")), Some(false));
    }
}
