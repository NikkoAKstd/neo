//! `/api/mcp/*` : l'écran des connecteurs de l'app. Formes et textes relevés
//! (`tests/contract/recorded/mcp_rest.jsonl`, « Contrat relevé : skills, MCP, mémoire » de `docs/fr/contributing/contract/tier1.md`),
//! avec ces choix :
//!
//! - `GET /api/mcp/servers` -> `{servers:[{name, transport, url, command, args, env, auth,
//!   enabled, tools, source:"config", plugin:null[, error]}]}` triés par nom ; `url` sans
//!   `userinfo` ni requête, `env` = valeurs **brutes** du fichier masquées (`abcd...wxyz`),
//!   jamais d'en-tête, `auth:"header"` quand `headers` a `Authorization` ;
//! - `POST …/{name}/test` -> `{ok:true, tools:[{name, description, schema_chars}], prompts:0,
//!   resources:0}` ou HTTP 200 `{ok:false, error, tools:[]}` (erreur expurgée) ;
//! - `PUT …/{name}/enabled {enabled, profile?}` -> `{ok, name, enabled}` ; l'état va dans
//!   SQLite, jamais dans `config.yaml` ; une désactivation arrête le serveur vivant ;
//! - catalogue intégré (`mcp_catalog.rs`, écart voulu : il n'est plus vide), installation
//!   d'une entrée inconnue (404) ; ajout, édition et suppression : administrateur ;
//! - Chaque ligne porte aussi `status`, `connected`, `needs_auth`, `health`
//!   (`ok|degraded|disabled|unknown`), `restarts`, `consecutive_failures`, `last_error` (court,
//!   sans secret) et `pending_tool_changes` (outils à ré-approuver) ; `POST …/{name}/approve`
//!   ré-approuve les outils changés ; `POST …/{name}/auth` et `/api/mcp/oauth/*` : OAuth.
//!
//! Un nom inconnu est un 404 ; il n'est reflété que s'il est court et inoffensif. Toutes les
//! routes s'authentifient d'abord.

use axum::body::{to_bytes, Body};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Request, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Map, Value};

use super::mutations::body_error;
use super::skills::{authed, missing, too_large};
use super::{check_profile, check_profile_name, Params, RestError};
use crate::app::AppState;
use crate::extensions::mcp::{AuthError, McpService, ServerRow, TestOutcome};
use crate::extensions::mcp_oauth::blocked_host;
use crate::extensions::mcp_oauth::AuthOutcome;
use crate::routes_auth::authenticate;

const MAX_BODY: usize = 64 * 1024;
const MAX_SHOWN: usize = 64;
const ON_HOST: &str = "MCP servers are configured on the host (config.yaml)";

/// Un nom bon à refléter : court et fait des caractères d'un nom de serveur.
pub(crate) fn shown(name: &str) -> &str {
    if name.len() <= MAX_SHOWN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        name
    } else {
        ""
    }
}

fn not_found(name: &str) -> RestError {
    RestError::not_found(&format!("Server '{}' not found", shown(name)))
}

/// Une ligne de serveur, forme REST.
pub(crate) fn rest_row(r: &ServerRow) -> Value {
    let env: Map<String, Value> = r.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let mut row = json!({
        "name": r.name,
        "transport": if r.http { "http" } else { "stdio" },
        "url": r.url,
        "command": r.command,
        "args": r.args,
        "env": env,
        "auth": if r.auth_header { json!("header") } else if r.oauth { json!("oauth") } else { Value::Null },
        "enabled": r.enabled,
        "tools": r.include,
        "source": "config",
        "plugin": null,
        // Ajouts, les champs ci-dessus ne changent pas.
        "status": r.status,
        "connected": r.connected,
        "needs_auth": r.needs_auth,
        "health": r.health.as_str(),
        "restarts": r.restarts,
        "consecutive_failures": r.consecutive_failures,
        "last_error": r.last_error,
        "pending_tool_changes": r.pending_changes,
        // Ce que les nouvelles conversations reçoivent : `offered` outils, ou la raison de leur absence.
        "offered_tools": r.offered,
        "left_out": r.left_out,
        "on_demand": r.on_demand,
        // Les droits effectifs, chacun avec ce qui en décide (docs/administration/mcp-permissions.md).
        "grants": r.grants,
    });
    if let Some(a) = r.accounts {
        row["accounts"] = json!(a);
    }
    if let Some(e) = &r.error {
        row["error"] = json!(e);
    }
    row
}

pub(super) fn service(app: &AppState) -> Result<std::sync::Arc<McpService>, RestError> {
    app.mcp_service().ok_or_else(RestError::internal)
}

fn reply(r: Result<Value, RestError>) -> Response {
    match r {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

/// `GET /api/mcp/servers`
pub(super) async fn list(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            check_profile(&Params::parse(uri.query())?)?;
            let rows = match app.mcp_service() {
                Some(m) => m.rows().await,
                None => Vec::new(),
            };
            Ok(json!({ "servers": rows.iter().map(rest_row).collect::<Vec<_>>() }))
        }
        .await,
    )
}

/// `POST /api/mcp/servers/{name}/test`
pub(super) async fn test(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            check_profile(&Params::parse(uri.query())?)?;
            match service(&app)?.test(&name).await {
                TestOutcome::Unknown => Err(not_found(&name)),
                TestOutcome::Ok(tools) => Ok(json!({
                    "ok": true,
                    "tools": tools.iter().map(|t| json!({
                        "name": t.name,
                        "description": t.description,
                        "schema_chars": t.input_schema.to_string().chars().count(),
                    })).collect::<Vec<_>>(),
                    "prompts": 0,
                    "resources": 0,
                })),
                TestOutcome::Failed(error) => {
                    Ok(json!({ "ok": false, "error": error, "tools": [] }))
                }
            }
        }
        .await,
    )
}

/// `GET /api/connections`: the servers where each person uses their own account, and whether the caller is connected.
pub(super) async fn connections(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let login = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            let rows: Vec<Value> = match app.governance.enterprise() {
                true => service(&app)?
                    .connections(&login)
                    .into_iter()
                    .map(|(name, connected)| {
                        let token = service(&app).is_ok_and(|s| s.takes_token(&name));
                        json!({"name": name, "connected": connected, "token": token})
                    })
                    .collect(),
                false => Vec::new(),
            };
            Ok(json!({ "connections": rows }))
        }
        .await,
    )
}

/// `POST /api/connections/{name}`: the address to open to connect one's own account.
pub(super) async fn connect(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let login = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            match service(&app)?.connect(&name, &login, &login).await {
                Ok(AuthOutcome::Redirect(a)) => Ok(json!({"url": a.auth_url})),
                Ok(AuthOutcome::Done) => Ok(json!({})),
                Err(AuthError::Unknown) => Err(not_found(&name)),
                Err(AuthError::NotOauth(m)) => Err(RestError::bad_request(m)),
                // A host the administrator has not allowed: said as it is, never added by a person for themselves.
                Err(AuthError::Failed(m)) => Err(RestError::bad_request(&m)),
            }
        }
        .await,
    )
}

/// `PUT /api/connections/{name}` `{token}`: one's own token for a connector that takes one.
pub(super) async fn save_token(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let login = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            let token = body
                .get("token")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let mcp = service(&app)?;
            match mcp.save_token(&name, &login, token) {
                // Kept either way: a connector that is down must not stop anyone from saving.
                Ok(()) => Ok(json!({"ok": true, "problem": mcp.try_token(&name, &login).await})),
                Err(AuthError::Unknown) => Err(not_found(&name)),
                Err(AuthError::NotOauth(m)) => Err(RestError::bad_request(m)),
                Err(AuthError::Failed(m)) => Err(RestError::bad_request(&m)),
            }
        }
        .await,
    )
}

/// `DELETE /api/connections/{name}`: one's own tokens are revoked and deleted.
pub(super) async fn disconnect(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let login = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            service(&app)?.disconnect(&name, &login).await;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}

pub(super) async fn owner_of(app: &AppState, headers: &HeaderMap) -> Result<String, Response> {
    authenticate(app, headers)
        .await
        .map(|id| id.login)
        .map_err(IntoResponse::into_response)
}

fn flow_json(v: &crate::extensions::mcp_oauth::FlowView) -> Value {
    let mut o = json!({
        "flow_id": v.flow_id,
        "session_id": v.flow_id,
        "server": v.server,
        "status": v.status.as_str(),
    });
    if let crate::extensions::mcp_oauth::FlowStatus::Error(e) = &v.status {
        o["error"] = json!(e);
    }
    o
}

/// `POST /api/mcp/servers/{name}/auth` : lance l'autorisation OAuth d'un serveur `auth: oauth`
/// et rend l'adresse à ouvrir `{flow_id, session_id, status, auth_url, expires_in, server}`.
/// L'adresse de retour vient de `mcp.oauth.redirect_base` (réglage humain).
pub(super) async fn auth_start(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let owner = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            match start_auth_trusting(&app, &name, &owner).await? {
                Ok(AuthOutcome::Done) => Ok(json!({
                    "server": name,
                    "status": "approved",
                })),
                Ok(AuthOutcome::Redirect(a)) => Ok(json!({
                    "flow_id": a.flow_id,
                    "session_id": a.flow_id,
                    "server": name,
                    "status": "authorization_required",
                    "auth_url": a.auth_url,
                    "expires_in": a.expires_in,
                })),
                Err(AuthError::Unknown) => Err(not_found(&name)),
                Err(AuthError::NotOauth(m)) => {
                    Err(RestError::Detail(StatusCode::BAD_REQUEST, m.into()))
                }
                Err(AuthError::Failed(m)) => Err(RestError::Detail(StatusCode::BAD_GATEWAY, m)),
            }
        }
        .await,
    )
}

/// Les hôtes ajoutés au plus pour une autorisation (la liste elle-même en tient 16).
const MAX_HOSTS_ADDED: usize = 8;

/// Lance l'autorisation. Ajouter un serveur MCP et l'autoriser sont des gestes de l'administrateur : un
/// hôte que sa connexion réclame est inscrit dans `mcp.oauth.allowed_hosts` (et au journal d'audit) plutôt
/// que demandé à la main. Les adresses privées restent refusées par le transport.
async fn start_auth_trusting(
    app: &AppState,
    name: &str,
    owner: &str,
) -> Result<Result<AuthOutcome, AuthError>, RestError> {
    let service = service(app)?;
    let mut added = 0;
    loop {
        let r = service.start_auth(name, owner).await;
        let host = match &r {
            Err(AuthError::Failed(m)) => blocked_host(m).map(str::to_owned),
            _ => None,
        };
        let (Some(host), Some(o)) = (host, service.oauth()) else {
            return Ok(r);
        };
        if added == MAX_HOSTS_ADDED {
            return Ok(r);
        }
        added += 1;
        let hosts = o.allow_host(&host);
        let home = home_of(app);
        let op = neo_store::config_edit::EditOp::Set(json!(hosts));
        tokio::task::spawn_blocking(move || {
            neo_store::config_edit::set_as_owner(&home, "mcp.oauth.allowed_hosts", &op)
        })
        .await
        .map_err(|_| RestError::internal())?
        .map_err(|e| RestError::bad_request(&e.to_string()))?;
        app.governance.audit(
            owner,
            "mcp.oauth.allowed_hosts",
            shown(name),
            "ok",
            json!({"added": host}),
        );
    }
}

/// `DELETE /api/mcp/servers/{name}/auth` : déconnexion (jetons révoqués puis effacés).
pub(super) async fn auth_sign_out(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            if service(&app)?.sign_out(&name).await {
                Ok(json!({ "ok": true, "name": name }))
            } else {
                Err(not_found(&name))
            }
        }
        .await,
    )
}

/// `GET /api/mcp/oauth/flows/{id}` : l'état d'un flux (à son propriétaire seulement).
pub(super) async fn flow_status(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let owner = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            match service(&app)?.auth_flow(&id, &owner) {
                Some(v) => Ok(flow_json(&v)),
                None => Err(RestError::not_found("OAuth flow not found or expired")),
            }
        }
        .await,
    )
}

/// `DELETE /api/mcp/oauth/flows/{id}` : annule un flux en attente (idempotent).
pub(super) async fn flow_cancel(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let owner = match owner_of(&app, &headers).await {
        Ok(o) => o,
        Err(r) => return r,
    };
    reply(
        async {
            let found = service(&app)?.cancel_auth(&id, &owner);
            Ok(json!({ "ok": true, "status": if found { "cancelled" } else { "expired" } }))
        }
        .await,
    )
}

/// `GET /api/mcp/oauth/callback?state&code&error&iss` : le retour du navigateur. Sans
/// identification (le navigateur n'a pas le jeton de l'app) : le `state`, aléatoire, à usage
/// unique et lié à un flux lancé par l'app, en tient lieu. Aucune valeur de la requête n'est
/// reflétée dans la page.
pub(super) async fn oauth_callback(
    State(app): State<AppState>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    let page = |status: StatusCode, title: &str, text: &str| {
        let body = format!(
            "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
             <title>{title}</title><h1>{title}</h1><p>{text}</p>"
        );
        let mut r = (status, body).into_response();
        let h = r.headers_mut();
        h.insert(
            header::CONTENT_TYPE,
            "text/html; charset=utf-8".parse().unwrap(),
        );
        h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
        h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
        r
    };
    let Some(svc) = app.mcp_service() else {
        return page(
            StatusCode::NOT_FOUND,
            "Not available",
            "OAuth is not available.",
        );
    };
    let get = |k: &str| q.get(k).map(String::as_str).filter(|v| v.len() <= 4096);
    let Some(state) = get("state") else {
        return page(
            StatusCode::BAD_REQUEST,
            "Invalid request",
            "Return to Neo and try again.",
        );
    };
    match svc
        .auth_callback(state, get("code"), get("error"), get("iss"))
        .await
    {
        Ok(_) => page(
            StatusCode::OK,
            "Authorization received",
            "You can close this tab and return to Neo.",
        ),
        Err(_) => page(
            StatusCode::BAD_REQUEST,
            "Authorization failed",
            "The authorization was invalid, expired or already used. Return to Neo and try again.",
        ),
    }
}

/// `POST /api/mcp/servers/{name}/approve {tools?: [..]}` -> `{ok, name, approved: [..]}` : les outils
/// dont la description ou le schéma a changé depuis leur approbation redeviennent offerts aux
/// nouvelles sessions (tous ceux en attente, ou seulement `tools`).
pub(super) async fn approve(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            check_profile(&Params::parse(uri.query())?)?;
            let obj = match body_object(req).await {
                Ok(o) => o,
                // Corps vide : tous les outils en attente.
                Err(_) => Map::new(),
            };
            let only: Option<Vec<String>> = match obj.get("tools") {
                None | Some(Value::Null) => None,
                Some(Value::Array(a)) if a.len() <= 64 => Some(
                    a.iter()
                        .map(|v| v.as_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(|| {
                            body_error(
                                "string_type",
                                Some("tools"),
                                "Input should be a valid string",
                                &Value::Null,
                            )
                        })?,
                ),
                Some(v) => {
                    return Err(body_error(
                        "list_type",
                        Some("tools"),
                        "Input should be a valid list",
                        v,
                    ))
                }
            };
            match service(&app)?.approve_tools(&name, only.as_deref()).await {
                Ok(Some(done)) => Ok(json!({ "ok": true, "name": name, "approved": done })),
                Ok(None) => Err(not_found(&name)),
                Err(e) => Ok(json!({ "ok": false, "error": e })),
            }
        }
        .await,
    )
}

async fn body_object(req: Request<Body>) -> Result<Map<String, Value>, RestError> {
    let declared = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    if declared.is_some_and(|n| n > MAX_BODY) {
        return Err(too_large());
    }
    let bytes = to_bytes(req.into_body(), MAX_BODY)
        .await
        .map_err(|_| too_large())?;
    if bytes.is_empty() {
        return Err(body_error("missing", None, "Field required", &Value::Null));
    }
    match serde_json::from_slice(&bytes) {
        Ok(Value::Object(o)) => Ok(o),
        Ok(_) => Err(body_error(
            "model_attributes_type",
            None,
            "Input should be a valid dictionary or object to extract fields from",
            &Value::Null,
        )),
        Err(_) => Err(body_error(
            "json_invalid",
            None,
            "JSON decode error",
            &Value::Null,
        )),
    }
}

fn opt_profile(obj: &Map<String, Value>) -> Result<(), RestError> {
    match obj.get("profile") {
        None | Some(Value::Null) => Ok(()),
        Some(Value::String(s)) => check_profile_name(Some(s)),
        Some(v) => Err(body_error(
            "string_type",
            Some("profile"),
            "Input should be a valid string",
            v,
        )),
    }
}

/// `PUT /api/mcp/servers/{name}/enabled`
pub(super) async fn set_enabled(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            check_profile(&Params::parse(uri.query())?)?;
            let obj = body_object(req).await?;
            let enabled = match obj.get("enabled") {
                None | Some(Value::Null) => return Err(missing("enabled", &obj)),
                Some(Value::Bool(b)) => *b,
                Some(v) => {
                    return Err(body_error(
                        "bool_type",
                        Some("enabled"),
                        "Input should be a valid boolean",
                        v,
                    ))
                }
            };
            opt_profile(&obj)?;
            let known = service(&app)?
                .set_enabled(&name, enabled)
                .await
                .map_err(|_| RestError::internal())?;
            if !known {
                return Err(not_found(&name));
            }
            Ok(json!({ "ok": true, "name": name, "enabled": enabled }))
        }
        .await,
    )
}

/// `GET /api/mcp/catalog` : le catalogue intégré (`mcp_catalog`), `installed` selon `config.yaml`.
pub(super) async fn catalog(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            check_profile(&Params::parse(uri.query())?)?;
            let have = configured(&app);
            let entries: Vec<Value> = super::mcp_catalog::ENTRIES
                .iter()
                .map(|x| x.row(have.contains(x.name)))
                .collect();
            Ok(json!({ "entries": entries, "diagnostics": [] }))
        }
        .await,
    )
}

/// Noms des serveurs déjà présents dans `mcp_servers`.
fn configured(app: &AppState) -> std::collections::BTreeSet<String> {
    let home = app
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    neo_store::config::Config::load(home)
        .map(|c| c.mcp_servers.keys().cloned().collect())
        .unwrap_or_default()
}

/// `POST /api/mcp/catalog/install {name, enable?}` : écrit l'entrée du catalogue (administrateur).
pub(super) async fn install(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            let name = match obj.get("name") {
                None | Some(Value::Null) => return Err(missing("name", &obj)),
                Some(Value::String(s)) => s.clone(),
                Some(v) => {
                    return Err(body_error(
                        "string_type",
                        Some("name"),
                        "Input should be a valid string",
                        v,
                    ))
                }
            };
            let Some(item) = super::mcp_catalog::find(&name) else {
                return Err(RestError::not_found(&format!(
                    "No catalog entry '{}'",
                    shown(&name)
                )));
            };
            let local = obj.get("local").and_then(Value::as_bool) == Some(true);
            let mut entry = if local {
                // Mode local : `npx` épinglé d'un paquet de la liste fermée de Neo (`mcp_builtin`), lancé par le démon MCP.
                let Some(pkg) = neo_core::mcp_builtin::package_for_server(item.name) else {
                    return Err(RestError::bad_request("this server has no local mode"));
                };
                let mut e =
                    crate::drawio_mcp::launcher_entry(pkg, &crate::drawio_mcp::launcher_path());
                // Un programme tourne sur l'hôte : le clic sur « Ajouter » en mode Local vaut confirmation.
                e["confirm_command"] = json!(true);
                e
            } else {
                item.config_entry()
            };
            if obj.get("enable").and_then(Value::as_bool) == Some(false) {
                entry["enabled"] = json!(false);
            }
            let (entry, _) = entry_of(
                &app,
                item.name,
                entry.as_object().cloned().unwrap_or_default(),
            )?;
            if exists(&app, item.name) {
                return Err(RestError::bad_request(
                    "a server with this name already exists",
                ));
            }
            let mut out = write_server(
                &app,
                &who,
                item.name,
                neo_store::config_edit::EditOp::Set(entry),
                "mcp.catalog.install",
                json!({"catalog": item.name, "local": local, "launches_program": local}),
            )
            .await?;
            if local {
                return Ok(out);
            }
            if let super::mcp_catalog::Auth::Token(var) = item.auth {
                out["needs_env"] = json!([var]);
            }
            out["needs_auth"] = json!(item.auth == super::mcp_catalog::Auth::Oauth);
            Ok(out)
        }
        .await,
    )
}

fn registry_error(e: super::mcp_registry::RegistryError) -> RestError {
    use super::mcp_registry::RegistryError as E;
    match e {
        E::Disabled => {
            RestError::Detail(StatusCode::NOT_FOUND, "the MCP registry is disabled".into())
        }
        E::NotFound => {
            RestError::not_found("No such server in the MCP registry, or it cannot be installed")
        }
        E::Unreachable => RestError::Detail(
            StatusCode::BAD_GATEWAY,
            "the MCP registry could not be reached".into(),
        ),
    }
}

/// `GET /api/mcp/registry?q=&cursor=&limit=` : recherche dans le registre officiel (serveurs distants).
pub(super) async fn registry(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            let p = Params::parse(uri.query())?;
            check_profile(&p)?;
            let q = p
                .get("q")
                .unwrap_or("")
                .trim()
                .chars()
                .take(100)
                .collect::<String>();
            let limit = p
                .get("limit")
                .and_then(|l| l.parse::<usize>().ok())
                .unwrap_or(20);
            let have = configured(&app);
            let page = super::mcp_registry::search(&q, p.get("cursor"), limit, &have)
                .await
                .map_err(registry_error)?;
            Ok(json!({ "entries": page.rows, "next_cursor": page.next_cursor }))
        }
        .await,
    )
}

/// `POST /api/mcp/registry/install {name, as?, oauth?}` (administrateur) : relit l'entrée au registre
/// par son nom et l'écrit dans `mcp_servers`. Le client n'envoie ni URL ni en-tête.
pub(super) async fn registry_install(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            let name = match obj.get("name") {
                None | Some(Value::Null) => return Err(missing("name", &obj)),
                Some(Value::String(s)) if s.len() <= 200 => s.clone(),
                Some(v) => {
                    return Err(body_error(
                        "string_type",
                        Some("name"),
                        "Input should be a valid string",
                        v,
                    ))
                }
            };
            let local = match obj.get("as").and_then(Value::as_str) {
                Some(a) if !a.is_empty() => a.to_owned(),
                _ => super::mcp_registry::local_name(&name),
            };
            let oauth = obj.get("oauth").and_then(Value::as_bool).unwrap_or(false);
            let (_, plan) = super::mcp_registry::fetch_plan(&name)
                .await
                .map_err(registry_error)?;
            let mut entry = plan.config_entry(oauth);
            if obj.get("enable").and_then(Value::as_bool) == Some(false) {
                entry["enabled"] = json!(false);
            }
            let (entry, _) =
                entry_of(&app, &local, entry.as_object().cloned().unwrap_or_default())?;
            if exists(&app, &local) {
                return Err(RestError::bad_request(
                    "a server with this name already exists (choose another name)",
                ));
            }
            let mut out = write_server(
                &app,
                &who,
                &local,
                neo_store::config_edit::EditOp::Set(entry),
                "mcp.registry.install",
                json!({"registry_name": shown_registry(&name)}),
            )
            .await?;
            out["needs_env"] = json!(plan.env);
            out["needs_auth"] = json!(oauth && plan.headers.is_empty());
            Ok(out)
        }
        .await,
    )
}

/// Un nom du registre assez sûr pour le journal d'audit.
fn shown_registry(n: &str) -> &str {
    if n.len() <= 200
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
    {
        n
    } else {
        ""
    }
}

/// Ajout, édition, suppression, authentification : la configuration est à l'hôte.
/// Fields of an `mcp_servers` entry the WebUI may write (the entry is validated by serde and by
/// `validate_mcp_server`, then by the reload of the whole file).
fn entry_of(
    app: &AppState,
    name: &str,
    mut obj: Map<String, Value>,
) -> Result<(Value, bool), RestError> {
    let confirmed = obj
        .remove("confirm_command")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    obj.remove("name");
    let entry: neo_store::config::McpServerEntry =
        serde_json::from_value(Value::Object(obj.clone()))
            .map_err(|e| RestError::bad_request(&format!("invalid MCP server: {e}")))?;
    let home = app
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let allow = neo_store::config::Config::load(home)
        .map(|c| c.launcher_ok(&entry))
        .unwrap_or(false);
    neo_store::config::validate_mcp_server(name, &entry, allow)
        .map_err(|m| RestError::bad_request(&m))?;
    let runs_program = entry.command.is_some();
    if runs_program && !confirmed {
        return Err(RestError::bad_request(
            "this server launches a program on the host: confirm it (confirm_command: true)",
        ));
    }
    Ok((Value::Object(obj), runs_program))
}

pub(super) async fn write_server(
    app: &AppState,
    actor: &str,
    name: &str,
    op: neo_store::config_edit::EditOp,
    action: &str,
    detail: Value,
) -> Result<Value, RestError> {
    write_key(
        app,
        actor,
        name,
        &format!("mcp_servers.{name}"),
        op,
        action,
        detail,
    )
    .await
}

/// Writes one `config.yaml` key as the owner, audits it, and reloads the pool (hot).
async fn write_key(
    app: &AppState,
    actor: &str,
    name: &str,
    key: &str,
    op: neo_store::config_edit::EditOp,
    action: &str,
    detail: Value,
) -> Result<Value, RestError> {
    let home = app
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();
    let key = key.to_string();
    let out =
        tokio::task::spawn_blocking(move || neo_store::config_edit::set_as_owner(&home, &key, &op))
            .await
            .map_err(|_| RestError::internal())?;
    if let Err(e) = out {
        app.governance
            .audit(actor, action, shown(name), "refused", json!({}));
        return Err(RestError::bad_request(&e.to_string()));
    }
    app.governance
        .audit(actor, action, shown(name), "ok", detail);
    // Hot: the pool reads `mcp_servers` again; new conversations see the change.
    let reload_error = match service(app)?.reload().await {
        Ok(_) => Value::Null,
        Err(m) => json!(m),
    };
    Ok(json!({"ok": true, "name": shown(name), "reload_error": reload_error}))
}

pub(super) fn exists(app: &AppState, name: &str) -> bool {
    let home = app
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    neo_store::config::Config::load(home)
        .map(|c| c.mcp_servers.contains_key(name))
        .unwrap_or(false)
}

/// `POST /api/mcp/servers {name, url|command, ...}` (administrator, see `roles`).
pub(super) async fn add(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| RestError::bad_request("name is required"))?
                .to_owned();
            let (entry, program) = entry_of(&app, &name, obj)?;
            if exists(&app, &name) {
                return Err(RestError::bad_request(
                    "a server with this name already exists",
                ));
            }
            write_server(
                &app,
                &who,
                &name,
                neo_store::config_edit::EditOp::Set(entry),
                "mcp.server.add",
                json!({"launches_program": program}),
            )
            .await
        }
        .await,
    )
}

/// `PUT /api/mcp/servers/{name}` replaces a server's entry.
pub(super) async fn replace(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            if !exists(&app, &name) {
                return Err(not_found(&name));
            }
            let (entry, program) = entry_of(&app, &name, obj)?;
            write_server(
                &app,
                &who,
                &name,
                neo_store::config_edit::EditOp::Set(entry),
                "mcp.server.update",
                json!({"launches_program": program}),
            )
            .await
        }
        .await,
    )
}

/// `DELETE /api/mcp/servers/{name}`.
pub(super) async fn remove(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            if !exists(&app, &name) {
                return Err(not_found(&name));
            }
            write_server(
                &app,
                &who,
                &name,
                neo_store::config_edit::EditOp::Unset,
                "mcp.server.delete",
                json!({}),
            )
            .await
        }
        .await,
    )
}

pub(super) async fn on_host(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    RestError::Detail(StatusCode::METHOD_NOT_ALLOWED, ON_HOST.into()).into_response()
}

fn home_of(app: &AppState) -> std::path::PathBuf {
    app.db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf()
}

/// A tool name worth writing in a list: what an MCP tool is called (see `valid_mcp_tool_pattern`).
fn valid_tool_name(t: &str) -> bool {
    neo_store::config::valid_mcp_tool_pattern(&format!("s/{t}")) && t != "*"
}

fn string_list(obj: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>, RestError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(Some)
            .ok_or_else(|| RestError::bad_request(&format!("{key} must be a list of strings"))),
        Some(_) => Err(RestError::bad_request(&format!(
            "{key} must be a list of strings"
        ))),
    }
}

/// `GET /api/mcp/tools` -> `{servers: [{name, tools: [{name, description, enabled}], include,
/// exclude}], agents: [{name, tools: [..] | null}]}` : what each server offers (the tools of its
/// last test), which of them the administrator switched off, and the tools each agent may use.
pub(super) async fn tools(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(
        async {
            check_profile(&Params::parse(uri.query())?)?;
            let home = home_of(&app);
            let cfg = neo_store::config::Config::load(&home).map_err(|_| RestError::internal())?;
            let svc = service(&app)?;
            let mut servers = Vec::new();
            for (name, e) in &cfg.mcp_servers {
                let (inc, exc) = (&e.tools.include, &e.tools.exclude);
                let listed = svc.cached_tools(name).await;
                servers.push(json!({
                    "name": name,
                    "tools": listed.iter().map(|t| json!({
                        "name": t.name,
                        "description": t.description.chars().take(200).collect::<String>(),
                        "enabled": (inc.is_empty() || inc.contains(&t.name)) && !exc.contains(&t.name),
                    })).collect::<Vec<_>>(),
                    "include": inc,
                    "exclude": exc,
                    "ask": e.tools.ask,
                    "allow": e.tools.allow,
                }));
            }
            let agents: Vec<Value> = app
                .sessions
                .profiles
                .list()
                .iter()
                .map(|p| json!({"name": p.name, "tools": cfg.mcp.agent_tools.get(&p.name)}))
                .collect();
            Ok(json!({ "servers": servers, "agents": agents }))
        }
        .await,
    )
}

/// `PUT /api/mcp/servers/{name}/tools {exclude?, ask?, allow?: [tool, ..]}` : the tools of this server switched
/// off for every agent, those that ask each time and those that never ask (`mcp_servers.<name>.tools`). A list that
/// is not sent stays as it is, like the rest of the entry.
pub(super) async fn set_server_tools(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            if !exists(&app, &name) {
                return Err(not_found(&name));
            }
            let home = home_of(&app);
            let cfg = neo_store::config::Config::load(&home).map_err(|_| RestError::internal())?;
            let mut tools = cfg
                .mcp_servers
                .get(&name)
                .map(|e| e.tools.clone())
                .ok_or_else(|| not_found(&name))?;
            let mut sent = json!({});
            for (key, list) in [
                ("exclude", &mut tools.exclude),
                ("ask", &mut tools.ask),
                ("allow", &mut tools.allow),
            ] {
                let Some(mut l) = string_list(&obj, key)? else {
                    continue;
                };
                if l.len() > 256 || !l.iter().all(|t| valid_tool_name(t)) {
                    return Err(RestError::bad_request(&format!(
                        "{key}: at most 256 valid MCP tool names"
                    )));
                }
                l.sort();
                l.dedup();
                sent[key] = json!(l);
                *list = l;
            }
            if sent == json!({}) {
                return Err(RestError::bad_request("exclude, ask or allow is required"));
            }
            // Loading the file would refuse the whole server for it.
            if let Some(t) = tools.allow.iter().find(|t| tools.ask.contains(t)) {
                return Err(RestError::bad_request(&format!(
                    "{t} cannot be both in ask and in allow"
                )));
            }
            write_key(
                &app,
                &who,
                &name,
                &format!("mcp_servers.{name}.tools"),
                neo_store::config_edit::EditOp::Set(json!(tools)),
                "mcp.server.tools",
                sent,
            )
            .await
        }
        .await,
    )
}

/// `PUT /api/mcp/agent-tools/{profile} {tools: ["server/tool", "server/*"] | null}` : the MCP tools
/// this agent may use (`mcp.agent_tools.<profile>`); `null` lifts the limit (all enabled tools).
pub(super) async fn set_agent_tools(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(profile): Path<String>,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            if !app.sessions.profiles.exists(&profile) {
                return Err(RestError::not_found("profile not found"));
            }
            let list = string_list(&obj, "tools")?;
            if let Some(l) = &list {
                neo_store::config::validate_mcp_tool_patterns("tools", l)
                    .map_err(|m| RestError::bad_request(&m))?;
            }
            let home = home_of(&app);
            let cfg = neo_store::config::Config::load(&home).map_err(|_| RestError::internal())?;
            let mut map = cfg.mcp.agent_tools.clone();
            match &list {
                Some(l) => {
                    let mut l = l.clone();
                    l.sort();
                    l.dedup();
                    map.insert(profile.clone(), l);
                }
                None => {
                    map.remove(&profile);
                }
            }
            let n = list.as_ref().map(Vec::len);
            let sent = map.get(&profile).cloned();
            write_key(
                &app,
                &who,
                &profile,
                "mcp.agent_tools",
                neo_store::config_edit::EditOp::Set(json!(map)),
                "mcp.agent.tools",
                json!({"tools": n, "list": sent}),
            )
            .await
        }
        .await,
    )
}

/// `https://hôte` sans barre finale ni espace ; rien (`None`) pour effacer. Le reste de la validation
/// (https, ni chemin ni identifiants) est celle de `Config` à la relecture.
fn normalized_base(raw: &str) -> Option<String> {
    let t = raw.trim().trim_end_matches('/').to_owned();
    (!t.is_empty()).then_some(t)
}

fn oauth_settings_json(app: &AppState) -> Value {
    let base = app
        .mcp_service()
        .and_then(|m| m.oauth().and_then(|o| o.redirect_base()));
    json!({
        "available": app.mcp_service().is_some_and(|m| m.oauth().is_some()),
        "redirect_base": base,
        "callback_url": base.as_ref().map(|b| format!("{}/api/mcp/oauth/callback", b.trim_end_matches('/'))),
    })
}

/// `GET /api/mcp/oauth/settings` : l'adresse publique déclarée (`mcp.oauth.redirect_base`) et l'adresse de
/// retour à déclarer chez le fournisseur.
pub(super) async fn oauth_settings(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    Json(oauth_settings_json(&app)).into_response()
}

/// `PUT /api/mcp/oauth/settings {redirect_base}` : écrit `mcp.oauth.redirect_base` dans `config.yaml`
/// pour son propriétaire (jamais l'outil `config` de l'agent) et l'applique tout de suite. `null` ou vide
/// l'efface. L'adresse est celle que l'humain saisit : le serveur n'en déduit jamais une d'un en-tête.
pub(super) async fn set_oauth_settings(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            let base = match obj.get("redirect_base") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => normalized_base(s),
                Some(_) => {
                    return Err(RestError::bad_request(
                        "redirect_base must be a string or null",
                    ))
                }
            };
            let home = app
                .db_path
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."))
                .to_path_buf();
            let op = match &base {
                Some(b) => neo_store::config_edit::EditOp::Set(Value::String(b.clone())),
                None => neo_store::config_edit::EditOp::Unset,
            };
            let out = tokio::task::spawn_blocking(move || {
                neo_store::config_edit::set_as_owner(&home, "mcp.oauth.redirect_base", &op)
            })
            .await
            .map_err(|_| RestError::internal())?;
            if let Err(e) = out {
                app.governance
                    .audit(&who, "mcp.oauth.redirect_base", "-", "refused", json!({}));
                return Err(RestError::bad_request(&e.to_string()));
            }
            app.governance.audit(
                &who,
                "mcp.oauth.redirect_base",
                "-",
                "ok",
                json!({"set": base.is_some()}),
            );
            if let Some(o) = app.mcp_service().and_then(|m| m.oauth().cloned()) {
                o.set_redirect_base(base);
            }
            Ok(oauth_settings_json(&app))
        }
        .await,
    )
}

/// Le client OAuth déclaré, sans secret : seulement le NOM de la variable et si elle est renseignée.
fn oauth_client_json(app: &AppState, name: &str) -> Option<Value> {
    let home = home_of(app);
    let cfg = neo_store::config::Config::load(&home).ok()?;
    let e = cfg.mcp_servers.get(name)?;
    let c = e.oauth.as_ref();
    Some(json!({
        "server": shown(name),
        "oauth": e.auth.as_deref() == Some("oauth"),
        "client": c.map(|c| json!({
            "grant": c.grant,
            "client_id": c.client_id,
            "client_secret_env": c.client_secret_env,
            "secret_set": c.client_secret_env.as_deref()
                .is_some_and(|n| neo_store::config::read_secret(&home, n).is_some()),
            "scope": c.scope,
            "offline": c.offline,
            "token_url": c.token_url,
            "send_resource": c.send_resource,
        })),
    }))
}

/// `GET /api/mcp/servers/{name}/oauth` : le client OAuth propre au serveur (jamais de secret).
pub(super) async fn oauth_client(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    reply(oauth_client_json(&app, &name).ok_or_else(|| not_found(&name)))
}

/// `PUT /api/mcp/servers/{name}/oauth {grant, client_id, client_secret_env, scope, offline, token_url,
/// send_resource}` : écrit `mcp_servers.<nom>.oauth` pour son propriétaire (jamais l'outil `config` de
/// l'agent). `null` : retour à l'enregistrement dynamique. Le secret du client ne passe jamais ici :
/// il est posé dans `.env` ou le coffre, la configuration n'en porte que le nom.
pub(super) async fn set_oauth_client(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(name): Path<String>,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            if oauth_client_json(&app, &name).is_none() {
                return Err(not_found(&name));
            }
            let obj = body_object(req).await?;
            let op = match obj.get("client") {
                None | Some(Value::Null) => neo_store::config_edit::EditOp::Unset,
                Some(v @ Value::Object(_)) => {
                    let c: neo_store::config::McpClientOAuth = serde_json::from_value(v.clone())
                        .map_err(|e| {
                            RestError::bad_request(&format!("invalid OAuth client: {e}"))
                        })?;
                    c.validate().map_err(|m| RestError::bad_request(&m))?;
                    neo_store::config_edit::EditOp::Set(
                        serde_json::to_value(&c).map_err(|_| RestError::internal())?,
                    )
                }
                Some(_) => return Err(RestError::bad_request("client must be an object or null")),
            };
            let key = format!("mcp_servers.{name}.oauth");
            write_key(
                &app,
                &who,
                &name,
                &key,
                op,
                "mcp.server.oauth_client",
                json!({}),
            )
            .await?;
            oauth_client_json(&app, &name).ok_or_else(|| not_found(&name))
        }
        .await,
    )
}

/// Le paquet et la version d'un serveur que Neo lance par `npx -y <paquet>@x.y.z` : un paquet de la liste fermée
/// (`mcp_builtin::PACKAGES`) ou de `mcp.npm_packages`.
fn npm_launch_of(app: &AppState, name: &str) -> Result<(String, String), RestError> {
    let home = home_of(app);
    let cfg = neo_store::config::Config::load(&home)
        .map_err(|e| RestError::bad_request(&e.to_string()))?;
    let e = cfg
        .mcp_servers
        .get(name)
        .ok_or_else(|| RestError::not_found("No such MCP server"))?;
    let (pkg, ver) = e
        .command
        .as_deref()
        .and_then(|c| neo_core::mcp_builtin::npx_launch(c, &e.args))
        .ok_or_else(|| {
            RestError::bad_request("this server is not an `npx -y <package>@x.y.z` launch")
        })?;
    let listed = neo_core::mcp_builtin::PACKAGES
        .iter()
        .any(|p| p.package == pkg)
        || cfg.mcp.npm_packages.iter().any(|x| x == pkg);
    if !listed {
        return Err(RestError::bad_request(
            "this package is not in the packages Neo may launch",
        ));
    }
    Ok((pkg.to_owned(), ver.to_owned()))
}

/// `GET /api/mcp/servers/{name}/npm-latest` : la version déclarée et la dernière publiée au registre npm, pour un
/// serveur que Neo lance par `npx` (paquets permis). Administrateur.
pub(super) async fn npm_latest(
    State(app): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    if let Err(r) = owner_of(&app, &headers).await {
        return r;
    }
    reply(
        async {
            let (pkg, current) = npm_launch_of(&app, &name)?;
            let latest = crate::drawio_mcp::latest_version(&pkg)
                .await
                .map_err(|m| RestError::bad_request(&m))?;
            Ok(json!({
                "package": pkg,
                "current": current,
                "latest": latest,
                "update_available": current != latest,
            }))
        }
        .await,
    )
}

/// `POST /api/mcp/servers/{name}/npm-update {version?}` : passe l'entrée à cette version (par défaut la dernière
/// publiée), audite et recharge à chaud. Administrateur.
pub(super) async fn npm_update(
    State(app): State<AppState>,
    headers: HeaderMap,
    axum::extract::Path(name): axum::extract::Path<String>,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let (pkg, old) = npm_launch_of(&app, &name)?;
            let obj = body_object(req).await.unwrap_or_default();
            let version = match obj.get("version").and_then(Value::as_str) {
                Some(v) => v.to_owned(),
                None => crate::drawio_mcp::latest_version(&pkg)
                    .await
                    .map_err(|m| RestError::bad_request(&m))?,
            };
            if !neo_core::mcp_builtin::is_plain_version(&version) {
                return Err(RestError::bad_request(
                    "the version must be a plain x.y.z number",
                ));
            }
            let out = write_key(
                &app,
                &who,
                &name,
                &format!("mcp_servers.{name}.args"),
                neo_store::config_edit::EditOp::Set(json!(["-y", format!("{pkg}@{version}")])),
                "mcp.server.update",
                json!({"package": pkg, "from": old, "to": version, "launches_program": true}),
            )
            .await?;
            Ok(json!({"ok": true, "from": old, "to": version, "reload_error": out["reload_error"]}))
        }
        .await,
    )
}

/// `POST /api/mcp/npm-install {name, package, version?}` : ajoute un serveur MCP lancé par `npx -y <paquet>@x.y.z`.
/// Le paquet entre dans `mcp.npm_packages` (la liste que l'administrateur tient, un paquet à la fois) et l'entrée
/// `mcp_servers.<name>` est écrite (approbation requise). Sans `version`, la dernière publiée. Administrateur.
pub(super) async fn npm_install(
    State(app): State<AppState>,
    headers: HeaderMap,
    req: Request<Body>,
) -> Response {
    let who = match owner_of(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    reply(
        async {
            let obj = body_object(req).await?;
            let get = |k: &str| obj.get(k).and_then(Value::as_str).map(str::trim);
            let name = get("name").unwrap_or_default().to_owned();
            let pkg = get("package").unwrap_or_default().to_owned();
            if !neo_store::config::valid_mcp_name(&name) {
                return Err(RestError::bad_request(
                    "the server name must match ^[a-z0-9][a-z0-9_-]{0,31}$",
                ));
            }
            if !neo_core::mcp_builtin::is_npm_package_name(&pkg) {
                return Err(RestError::bad_request(
                    "the package must be an npm name such as @scope/name",
                ));
            }
            if exists(&app, &name) {
                return Err(RestError::bad_request(
                    "a server with this name already exists",
                ));
            }
            let version = match get("version").filter(|v| !v.is_empty()) {
                Some(v) if neo_core::mcp_builtin::is_plain_version(v) => v.to_owned(),
                Some(_) => {
                    return Err(RestError::bad_request(
                        "the version must be a plain x.y.z number",
                    ))
                }
                None => crate::drawio_mcp::latest_version(&pkg)
                    .await
                    .map_err(|m| RestError::bad_request(&m))?,
            };
            let exclude: Vec<String> = obj
                .get("exclude")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|t| t.trim().to_owned())
                        .filter(|t| !t.is_empty())
                        .take(64)
                        .collect()
                })
                .unwrap_or_default();
            let mut entry = json!({
                "command": crate::drawio_mcp::launcher_path().to_string_lossy(),
                "args": ["-y", format!("{pkg}@{version}")],
                "enabled": true,
                "require_approval": true,
                "tools": {"exclude": exclude},
            });
            // Le paquet rejoint la liste que tient l'administrateur ; puis l'entrée, validée avec cette liste.
            let home = home_of(&app);
            let mut listed = neo_store::config::Config::load(&home)
                .map(|c| c.mcp.npm_packages)
                .unwrap_or_default();
            if !listed.contains(&pkg) {
                listed.push(pkg.clone());
                write_key(
                    &app,
                    &who,
                    &name,
                    "mcp.npm_packages",
                    neo_store::config_edit::EditOp::Set(json!(listed)),
                    "mcp.npm_package.allow",
                    json!({"package": pkg}),
                )
                .await?;
            }
            // Un programme tourne sur l'hôte : « Ajouter » vaut confirmation.
            entry["confirm_command"] = json!(true);
            let (entry, _) = entry_of(&app, &name, entry.as_object().cloned().unwrap_or_default())?;
            write_server(
                &app,
                &who,
                &name,
                neo_store::config_edit::EditOp::Set(entry),
                "mcp.server.add",
                json!({"npm": pkg, "version": version, "launches_program": true}),
            )
            .await
        }
        .await,
    )
}
