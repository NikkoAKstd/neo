//! `/api/oracle` : la page d'Oracle (voir `crate::oracle` et `docs/oracle.md`).
//!
//! - `GET /api/oracle[?closed=1]` : réglages, conversation courante (créée si Oracle est actif), tableau, notes ;
//! - `PUT /api/oracle/settings` : fusionne des réglages (administrateur : le profil et les droits d'Oracle) ;
//! - `POST /api/oracle/conversation` : nouvelle conversation ;
//! - `POST /api/oracle/brief`, `POST /api/oracle/night` : brief / passe de nuit tout de suite ;
//! - `POST /api/oracle/work/{id}/close` : clôt un travail du tableau ;
//! - `POST /api/oracle/settings/calendars {"name","url"}`, `DELETE …/calendars/{id}`,
//!   `PUT|DELETE /api/oracle/settings/mail {"host","port","user","password"}` : les agendas et la boîte mail
//!   qu'Oracle lit (administrateur) ; chacun est essayé avant d'être gardé, le secret va au coffre ;
//! - `PUT /api/oracle/notes {"text"}` : remplace les notes d'Oracle.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::settings::{authed, done};
use super::{Params, RestError};
use crate::app::AppState;
use crate::oracle::day::imap::{Account, PORT};
use crate::routes_auth::authenticate;

/// The work of an agent closed to `login` (`enterprise.agent_access`) does not show its title nor its report.
async fn leave_closed_out(app: &AppState, login: &str, status: &mut Value) {
    let closed = app.governance.closed_agents(login).await;
    if closed.is_empty() {
        return;
    }
    let Some(work) = status["work"].as_array_mut() else {
        return;
    };
    let mut kept = Vec::with_capacity(work.len());
    for w in work.drain(..) {
        let id = neo_store::SessionId(w["session_id"].as_str().unwrap_or_default().into());
        // A conversation that is gone has no agent left to name.
        let open = match app.store.get_session(&id).await {
            Ok(s) => !closed.contains(&s.profile),
            Err(_) => true,
        };
        if open {
            kept.push(w);
        }
    }
    *work = kept;
}

fn refused(m: String) -> RestError {
    RestError::Detail(StatusCode::BAD_REQUEST, m)
}

fn body_object(body: &Bytes) -> Result<serde_json::Map<String, Value>, RestError> {
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(RestError::bad_request("expected a JSON object")),
    }
}

pub(super) async fn status(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(who) => who,
        Err(e) => return e.into_response(),
    };
    done(
        async {
            let p = Params::parse(uri.query())?;
            let closed = p.get("closed").is_some_and(|v| v == "1" || v == "true");
            // Une conversation impossible à ouvrir ne ferme pas la page : les réglages permettent de réparer.
            let mut error = None;
            if app.oracle.settings().await.enabled {
                error = app.oracle.conversation().await.err();
            }
            let mut status = app.oracle.status(closed).await;
            if let Some(e) = error {
                status["error"] = json!(e);
            }
            leave_closed_out(&app, &who.login, &mut status).await;
            Ok(status)
        }
        .await,
    )
}

pub(super) async fn settings(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let patch = body_object(&body)?;
            let s = app.oracle.update_settings(&patch).await.map_err(refused)?;
            Ok(json!({"ok": true, "settings": s}))
        }
        .await,
    )
}

fn word<'a>(b: &'a serde_json::Map<String, Value>, key: &str) -> Result<&'a str, RestError> {
    b.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| RestError::bad_request(&format!("`{key}` is required")))
}

pub(super) async fn add_calendar(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(&body)?;
            let (name, url) = (word(&b, "name")?, word(&b, "url")?);
            let (cal, events) = app.oracle.add_calendar(name, url).await.map_err(refused)?;
            app.secrets.invalidate();
            Ok(json!({"ok": true, "calendar": cal, "events": events}))
        }
        .await,
    )
}

pub(super) async fn remove_calendar(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let removed = app.oracle.remove_calendar(&id).await;
    app.secrets.invalidate();
    done(match removed {
        Ok(true) => Ok(json!({"ok": true})),
        Ok(false) => Err(RestError::not_found("no such calendar")),
        Err(e) => Err(refused(e)),
    })
}

pub(super) async fn set_mail(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(&body)?;
            let port = match b.get("port") {
                None | Some(Value::Null) => PORT,
                Some(p) => p
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok())
                    .filter(|p| *p > 0)
                    .ok_or_else(|| RestError::bad_request("`port` must be in 1..=65535"))?,
            };
            let account = Account {
                host: word(&b, "host")?.to_ascii_lowercase(),
                port,
                user: word(&b, "user")?.to_owned(),
                password: word(&b, "password")?.to_owned(),
            };
            let unread = app.oracle.set_mail(&account).await.map_err(refused)?;
            app.secrets.invalidate();
            Ok(json!({"ok": true, "unread": unread}))
        }
        .await,
    )
}

pub(super) async fn remove_mail(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    let removed = app.oracle.remove_mail().await;
    app.secrets.invalidate();
    done(match removed {
        Ok(true) => Ok(json!({"ok": true})),
        Ok(false) => Err(RestError::not_found("no mailbox")),
        Err(e) => Err(refused(e)),
    })
}

pub(super) async fn new_conversation(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            if !app.oracle.settings().await.enabled {
                return Err(RestError::bad_request("Oracle is turned off"));
            }
            let id = app.oracle.new_conversation().await.map_err(refused)?;
            Ok(json!({"ok": true, "session_id": id}))
        }
        .await,
    )
}

pub(super) async fn brief(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        app.oracle
            .brief_now()
            .await
            .map(|id| json!({"ok": true, "session_id": id}))
            .map_err(refused),
    )
}

pub(super) async fn night(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        app.oracle
            .night_now()
            .await
            .map(|id| json!({"ok": true, "session_id": id}))
            .map_err(refused),
    )
}

pub(super) async fn close(
    State(app): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        app.oracle
            .close(id)
            .await
            .map(|(w, archived)| {
                json!({"ok": true, "work": crate::oracle::work_json(&w, false), "session_archived": archived})
            })
            .map_err(|m| {
                if m.contains("not found") {
                    RestError::not_found(&m)
                } else {
                    refused(m)
                }
            }),
    )
}

pub(super) async fn notes(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(
        async {
            let b = body_object(&body)?;
            let text = b
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| RestError::bad_request("`text` is required"))?;
            app.oracle.set_notes(text).await.map_err(refused)?;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}
