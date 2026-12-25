//! `GET /api/offline?have=<id>:<at>,…` : the last conversations, to read without a network on a device whose person
//! asked for it (`web/src/lib/offline.ts` keeps them there).
//!
//! → `{"conversations": [{id, title, at}], "copies": [{id, messages: [{role, text, at}]}]}`. `conversations` names all
//! that the device may keep: it erases the others. `copies` only has those it does not have, or not as they are now.
//! A copy is what a shared link shows ([`super::shares::said`]): the messages and the answers, secrets masked, neither
//! the tools nor the files.

use std::collections::HashMap;

use axum::extract::State;
use axum::http::{header, HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::{ArchivedFilter, SessionOrder, SessionQuery, SourceFilter};
use serde_json::{json, Value};

use super::{Params, RestError};
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// Conversations kept on a device.
const KEPT: u32 = 20;
/// Longest copy: the end of a longer conversation is kept.
const COPY_BYTES: usize = 512 * 1024;
/// Not conversations of a person (as in the list of the interface).
const LEFT_OUT: [&str; 4] = ["cron", "kanban", "tool", "oneshot"];

pub(super) async fn recent(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let login = match authenticate(&app, &headers).await {
        Ok(id) => id.login,
        Err(e) => return e.into_response(),
    };
    match copies(&app, &login, &uri).await {
        Ok(v) => ([(header::CACHE_CONTROL, "no-store")], Json(v)).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn copies(app: &AppState, login: &str, uri: &Uri) -> Result<Value, RestError> {
    let p = Params::parse(uri.query())?;
    let have: HashMap<&str, i64> = p
        .get("have")
        .unwrap_or("")
        .split(',')
        .filter_map(|one| one.rsplit_once(':'))
        .filter_map(|(id, at)| Some((id, at.parse().ok()?)))
        .collect();
    let role = app.governance.role(login).await;
    let sources = SourceFilter {
        exclude: LEFT_OUT.map(str::to_owned).to_vec(),
        owner: app.governance.hidden_owner_filter(login, role).await,
        ..SourceFilter::default()
    };
    let asked = SessionQuery {
        limit: KEPT,
        offset: 0,
        min_messages: 1,
        archived: ArchivedFilter::Exclude,
        order: SessionOrder::Recent,
    };
    let page = app
        .store
        .session_page_for_profile(asked, &sources, None)
        .await
        .map_err(|_| RestError::internal())?;
    let mut conversations = Vec::new();
    let mut copies = Vec::new();
    for s in page.rows {
        let title = s.title.as_deref().unwrap_or(&s.preview);
        conversations.push(json!({
            "id": s.id.0,
            "title": app.secrets.redact(title),
            "at": s.updated_at,
        }));
        if have.get(s.id.0.as_str()) == Some(&s.updated_at) {
            continue;
        }
        let rows = app.store.load_messages(&s.id).await;
        let rows = rows.map_err(|_| RestError::internal())?;
        let clean = |text: &str| app.secrets.redact(text);
        let mut messages = super::shares::said(&rows, clean);
        let size = |m: &Value| m["text"].as_str().map_or(0, str::len) + 64;
        let mut total: usize = messages.iter().map(size).sum();
        let mut first = 0;
        while total > COPY_BYTES && first + 1 < messages.len() {
            total -= size(&messages[first]);
            first += 1;
        }
        messages.drain(..first);
        copies.push(json!({"id": s.id.0, "messages": messages, "cut": first > 0}));
    }
    Ok(json!({"conversations": conversations, "copies": copies}))
}
