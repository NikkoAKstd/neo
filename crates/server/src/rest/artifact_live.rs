//! `/api/artifacts/{id}/live`: the figures of a living artifact (see `crate::live`).
//!
//! - `GET`: `{"live": null}`, or the answers of its sources with their age. Asks the sources first when the answers
//!   are older than the interval; `?fresh=1` when a person presses "refresh";
//! - `DELETE`: the page stays, and is no longer refreshed (whoever may write in the artifact).

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use serde_json::json;

use super::artifacts::{reachable, read_only, who};
use super::settings::done;
use super::{Params, RestError};
use crate::app::AppState;
use crate::live;

pub(super) async fn get(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let id = id.map(|Path(s)| s).unwrap_or_default();
    done(
        async {
            let force = Params::parse(uri.query())?.get("fresh") == Some("1");
            let a = reachable(&app, &w.only, &id).await?;
            let gone = |_| RestError::internal();
            let Some(l) = app.store.artifact_live(&id).await.map_err(gone)? else {
                return Ok(json!({"live": null}));
            };
            let l = live::refresh(&app.sessions, &a, l, force)
                .await
                .map_err(gone)?;
            Ok(json!({"live": live::view(&l), "can_edit": w.can_write(&app, &a)}))
        }
        .await,
    )
}

pub(super) async fn delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
) -> Response {
    let w = match who(&app, &headers).await {
        Ok(w) => w,
        Err(r) => return r,
    };
    let id = id.map(|Path(s)| s).unwrap_or_default();
    done(
        async {
            let a = reachable(&app, &w.only, &id).await?;
            if !w.can_write(&app, &a) {
                return Err(read_only());
            }
            let stopped = app.store.artifact_live_stop(&id).await;
            stopped.map_err(|_| RestError::internal())?;
            Ok(json!({"ok": true}))
        }
        .await,
    )
}
