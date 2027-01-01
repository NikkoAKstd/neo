//! `GET /api/profiles/sessions` (also served as `GET /api/sessions`, the list hermex reads),
//! `GET /api/sessions/{id}`, `GET /api/sessions/{id}/mutation-snapshot` and
//! `GET /api/sessions/{id}/messages`.
//!
//! Wire shapes: `rest_sessions_list.jsonl` (envelope
//! `{sessions,total,profile_totals,limit,offset,errors,storage}`, ~65 keys per
//! row) and `rest_session_messages.jsonl` (`{session_id,profile,messages,
//! pagination}`, rows keyed by the GLOBAL message `id`). Fields the store has
//! no equivalent for carry the recorded-shape neutral value (see "Écarts
//! assumés" in `docs/fr/contributing/contract/tier1.md`).

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::{
    ArchivedFilter, MessageOrder, MessageRecord, Role, SearchQuery, SessionId, SessionOrder,
    SessionQuery, SessionSummary, SourceFilter, StoreError, MAX_PAGE_LIMIT, PAGE_BYTE_BUDGET,
};
use serde_json::{json, Map, Value};

use super::{secs, session_profile, Params, RestError, Validator};
use crate::app::AppState;
use crate::routes_auth::authenticate;

/// `limit` default of the list (recorded: 20).
const DEFAULT_LIST_LIMIT: i64 = 20;
/// Longest session id looked up; longer ones cannot exist.
pub(super) const MAX_ID_BYTES: usize = 128;

fn csv(p: &Params, name: &str) -> Vec<String> {
    p.get(name)
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The `source`, `sources` and `exclude_sources` filters, as the store
/// applies them to each session's own source (`desktop`, or `cron` for a
/// scheduled run). `None`: `source` and `sources` exclude each other, so
/// nothing can match.
fn source_filter(p: &Params) -> Option<SourceFilter> {
    let one = p.get("source").map(str::trim).filter(|s| !s.is_empty());
    let mut include = csv(p, "sources");
    if let Some(one) = one {
        if !include.is_empty() && !include.iter().any(|s| s == one) {
            return None;
        }
        include = vec![one.to_owned()];
    }
    Some(SourceFilter {
        include,
        exclude: csv(p, "exclude_sources"),
        owner: None,
    })
}

fn store_failure(_: StoreError) -> RestError {
    RestError::internal()
}

/// Fills a session row's token and cost fields from what the session spent (`session_usage`).
/// `actual_cost_usd` is the cost the provider reported as billed (OpenRouter's `usage.cost`);
/// without one it stays `null` and the status `unknown`.
pub(super) async fn apply_usage(store: &neo_store::Store, id: &SessionId, row: &mut Value) {
    let Ok(u) = store.session_usage(id).await else {
        return;
    };
    row["input_tokens"] = json!(u.input);
    row["output_tokens"] = json!(u.output);
    row["api_call_count"] = json!(u.calls);
    if u.cost_nusd > 0 {
        row["actual_cost_usd"] = json!(u.cost_nusd as f64 / 1e9);
        row["cost_status"] = json!("actual");
        row["cost_source"] = json!("provider_response");
    }
}

fn session_row(s: &SessionSummary, user: &str) -> Value {
    let titled = s.title.is_some();
    // Built in parts: one `json!` this large exceeds the macro recursion limit.
    let mut row = json!({
        "id": s.id.0,
        "runtime_revision": 0,
        "runtime_generation": 0,
        "source": s.source,
        "created_source": s.source,
        "user_id": user,
        "session_key": null,
        "chat_id": null,
        "chat_type": null,
        "thread_id": null,
        "display_name": null,
        "origin_json": null,
        "expiry_finalized": 0,
        "model": s.model,
        "parent_session_id": null,
        "started_at": secs(s.created_at),
        "ended_at": null,
        "end_reason": null,
        "message_count": s.message_count,
        "tool_call_count": 0,
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_read_tokens": 0,
        "cache_write_tokens": 0,
        "reasoning_tokens": 0,
        "cwd": s.cwd,
        "git_branch": null,
        "git_repo_root": null,
        "billing_provider": "custom",
        "billing_base_url": "",
        "billing_mode": null,
        "estimated_cost_usd": 0.0,
        "actual_cost_usd": null,
        "cost_status": "unknown",
        "cost_source": "none",
        "pricing_version": null,
        "title": s.title,
        "title_source": if titled { json!("llm") } else { Value::Null },
    });
    let mid = json!({
        "last_activity_at": secs(s.updated_at),
        "last_activity_description": "",
        "last_activity_provenance": "unknown",
        "api_call_count": 0,
        "handoff_state": null,
        "handoff_platform": null,
        "handoff_error": null,
        "compression_failure_cooldown_until": null,
        "compression_failure_error": null,
        "compression_fallback_streak": 0,
        "compression_ineffective_count": 0,
        "compression_recovery_deadline": null,
        "compression_overload_streak": 0,
    });
    let tail = json!({
        "profile_name": s.profile,
        "transport_profile": null,
        "rewind_count": 0,
        "archived": s.archived,
        "auto_archived": 0,
        "pinned": s.pinned,
        "hidden": i32::from(s.hidden),
        "last_read_at": null,
        "tool_names": "",
        "transcript_revision": 0,
        "last_active": secs(s.updated_at),
        "preview": s.preview,
        "unread": s.unread,
        "profile": s.profile,
        "is_default_profile": s.profile == neo_store::profile::DEFAULT_PROFILE,
        "is_active": true,
    });
    for part in [mid, tail] {
        if let (Some(row), Value::Object(part)) = (row.as_object_mut(), part) {
            row.extend(part);
        }
    }
    row
}

/// `GET /api/profiles/sessions` and `GET /api/sessions` (the same list).
pub(super) async fn list(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let id = authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    list_inner(&app, &id.login, uri.query())
        .await
        .map_err(IntoResponse::into_response)
}

async fn list_inner(
    app: &AppState,
    user: &str,
    query: Option<&str>,
) -> Result<Json<Value>, RestError> {
    let p = Params::parse(query)?;
    let mut v = Validator::default();
    let limit = v
        .int(&p, "limit", 0, Some(i64::from(MAX_PAGE_LIMIT)))
        .unwrap_or(DEFAULT_LIST_LIMIT);
    let offset = v.int(&p, "offset", 0, None).unwrap_or(0);
    let min_messages = v.int(&p, "min_messages", 0, None).unwrap_or(0);
    let _full = v.boolean(&p, "full");
    v.finish()?;
    let archived = match p.get("archived").unwrap_or("exclude") {
        "exclude" => ArchivedFilter::Exclude,
        "only" => ArchivedFilter::Only,
        "include" => ArchivedFilter::Include,
        _ => {
            return Err(RestError::bad_request(
                "archived must be one of: exclude, only, include",
            ))
        }
    };
    let order = match p.get("order").unwrap_or("recent") {
        "recent" => SessionOrder::Recent,
        "created" => SessionOrder::Created,
        _ => {
            return Err(RestError::bad_request(
                "order must be one of: created, recent",
            ))
        }
    };
    let profile = session_profile(app, p.get("profile"))?;

    let (rows, total) = if let Some(mut sources) = source_filter(&p) {
        let role = app.governance.role(user).await;
        sources.owner = app.governance.hidden_owner_filter(user, role).await;
        let page = app
            .store
            .session_page_for_profile(
                SessionQuery {
                    limit: limit as u32,
                    offset: u32::try_from(offset).unwrap_or(u32::MAX),
                    // A session without any message is never listed (as
                    // recorded, even with `min_messages=0`).
                    min_messages: u32::try_from(min_messages).unwrap_or(u32::MAX).max(1),
                    archived,
                    order,
                },
                &sources,
                profile.as_deref(),
            )
            .await
            .map_err(store_failure)?;
        (page.rows, page.total)
    } else {
        (Vec::new(), 0)
    };
    let code = app.store.code_repositories().await.unwrap_or_default();
    let mut sessions: Vec<Value> = Vec::with_capacity(rows.len());
    for s in &rows {
        let mut row = session_row(s, user);
        apply_usage(&app.store, &s.id, &mut row).await;
        // Only on the code sessions: the others keep the recorded shape.
        if let Some(repo) = code.get(&s.id.0) {
            row["code_repo"] = json!(repo);
        }
        sessions.push(row);
    }
    Ok(Json(json!({
        "sessions": sessions,
        "total": total,
        "profile_totals": profile_totals(app, &p, profile.as_deref(), total).await?,
        "limit": limit,
        "offset": offset,
        "errors": [],
        "storage": {},
    })))
}

/// `profile_totals`: the total of each profile under the same filters as the list. `default` is
/// always present (recorded). One profile asked: just that one.
async fn profile_totals(
    app: &AppState,
    p: &Params,
    only: Option<&str>,
    total: i64,
) -> Result<Value, RestError> {
    let mut out = Map::new();
    if let Some(name) = only {
        out.insert(name.to_owned(), json!(total));
        return Ok(Value::Object(out));
    }
    let mut names: Vec<String> = app
        .store
        .profile_session_counts()
        .await
        .map_err(store_failure)?
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    if !names.iter().any(|n| n == "default") {
        names.push("default".into());
    }
    let Some(sources) = source_filter(p) else {
        for n in names {
            out.insert(n, json!(0));
        }
        return Ok(Value::Object(out));
    };
    let (archived, min_messages) = (
        match p.get("archived").unwrap_or("exclude") {
            "only" => ArchivedFilter::Only,
            "include" => ArchivedFilter::Include,
            _ => ArchivedFilter::Exclude,
        },
        p.get("min_messages")
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0)
            .max(1),
    );
    for n in names {
        let page = app
            .store
            .session_page_for_profile(
                SessionQuery {
                    limit: 0,
                    offset: 0,
                    min_messages,
                    archived,
                    order: SessionOrder::Recent,
                },
                &sources,
                Some(&n),
            )
            .await
            .map_err(store_failure)?;
        out.insert(n, json!(page.total));
    }
    Ok(Value::Object(out))
}

/// The session `id` of the request, if it names an existing session of the requested profile
/// (any profile when none is asked): its summary.
async fn existing(
    app: &AppState,
    id: &str,
    query: Option<&str>,
) -> Result<Option<SessionSummary>, RestError> {
    let p = Params::parse(query)?;
    let profile = session_profile(app, p.get("profile"))?;
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Ok(None);
    }
    let sid = SessionId(id.to_owned());
    let rec = match app.store.get_session(&sid).await {
        Ok(rec) => rec,
        Err(StoreError::NotFound(_)) => return Ok(None),
        Err(e) => return Err(store_failure(e)),
    };
    // Another profile's session does not exist in the profile that is asked.
    if profile.as_deref().is_some_and(|p| p != rec.profile) {
        return Ok(None);
    }
    let message_count = app.store.message_count(&sid).await.map_err(store_failure)?;
    let source = app
        .store
        .session_source(&sid)
        .await
        .unwrap_or_else(|_| "desktop".to_owned());
    Ok(Some(SessionSummary {
        id: rec.id,
        title: rec.title,
        model: rec.model,
        preview: String::new(),
        created_at: rec.created_at,
        updated_at: rec.updated_at,
        message_count,
        archived: rec.archived,
        pinned: rec.pinned,
        unread: rec.unread,
        hidden: rec.hidden,
        source,
        profile: rec.profile,
        cwd: rec.cwd,
    }))
}

/// `GET /api/sessions/{id}?profile=` : one session as a row of the list; 404 when it does not exist
/// (in that profile).
pub(super) async fn one(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let ident = authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let id = id.map(|Path(s)| s).unwrap_or_default();
    let found = existing(&app, &id, uri.query())
        .await
        .map_err(IntoResponse::into_response)?;
    match found {
        Some(s) => {
            let mut row = session_row(&s, &ident.login);
            apply_usage(&app.store, &s.id, &mut row).await;
            Ok(Json(row))
        }
        None => Err(RestError::not_found("Session not found").into_response()),
    }
}

/// `GET /api/sessions/{id}/export?profile=` : the session as a list row, plus its `messages` (every
/// message, in order). What hermex re-imports to duplicate a session.
pub(super) async fn export(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let ident = authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let id = id.map(|Path(s)| s).unwrap_or_default();
    let found = existing(&app, &id, uri.query())
        .await
        .map_err(IntoResponse::into_response)?;
    let Some(s) = found else {
        return Err(RestError::not_found("Session not found").into_response());
    };
    let rows = app
        .store
        .load_messages(&SessionId(s.id.0.clone()))
        .await
        .map_err(|e| store_failure(e).into_response())?;
    let mut out = session_row(&s, &ident.login);
    apply_usage(&app.store, &s.id, &mut out).await;
    out["messages"] = Value::Array(rows.into_iter().map(|m| message_row(&s.id.0, m)).collect());
    Ok(Json(out))
}

/// `GET /api/sessions/{id}/mutation-snapshot`: this server has no revision to name, so the route
/// answers « missing route » and the apps write without an identity. Two apps read that 404 by its
/// text: hermes-conduit wants « not found » without « session » (`isMissingRoute`), hermex wants a
/// detail that starts with « No such API endpoint ». This one says both. No token is needed: it
/// reveals nothing, not even whether the session exists.
pub(super) async fn mutation_snapshot() -> Response {
    RestError::not_found("No such API endpoint (Not Found)").into_response()
}

/// `finish_reason` of a stored message: recorded `"stop"` on a completed
/// assistant reply, `"length"` on one the output limit cut, null otherwise (an interrupted reply has no
/// stop reason).
fn finish_reason(m: &MessageRecord) -> Value {
    if m.display_kind.as_deref() == Some(neo_core::DISPLAY_CUT) {
        json!("length")
    } else if m.role == Role::Assistant && !m.interrupted {
        json!("stop")
    } else {
        Value::Null
    }
}

fn message_row(session: &str, m: MessageRecord) -> Value {
    let tool_calls = m
        .tool_calls_json
        .as_deref()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .unwrap_or(Value::Null);
    json!({
        "id": m.id,
        "session_id": session,
        "role": m.role.as_str(),
        "content": m.content,
        "tool_call_id": m.tool_call_id,
        "tool_calls": tool_calls,
        "tool_name": null,
        "effect_disposition": null,
        "timestamp": secs(m.created_at),
        "token_count": null,
        "finish_reason": finish_reason(&m),
        "reasoning": null,
        "reasoning_content": null,
        "reasoning_details": null,
        "codex_reasoning_items": null,
        "codex_message_items": null,
        "platform_message_id": null,
        "observed": 0,
        "active": 1,
        "compacted": 0,
        "api_content": null,
        "display_kind": m.display_kind,
        "display_metadata": null,
        // Stable per message: the recorded value is an opaque 32-hex uid.
        "message_uid": format!("{:032x}", m.id.max(0) as u128),
        "absorbed_message_uids": null,
        "tool_call_uids": null,
        "tool_call_uid": null,
    })
}

/// `GET /api/sessions/{id}/messages`
pub(super) async fn messages(
    State(app): State<AppState>,
    headers: HeaderMap,
    id: Result<Path<String>, PathRejection>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    // Authentication first: nothing about a session id is revealed without it.
    authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    let id = id.map(|Path(s)| s).unwrap_or_default();
    messages_inner(&app, &id, uri.query())
        .await
        .map_err(IntoResponse::into_response)
}

async fn messages_inner(
    app: &AppState,
    id: &str,
    query: Option<&str>,
) -> Result<Json<Value>, RestError> {
    let p = Params::parse(query)?;
    let mut v = Validator::default();
    let limit = v.int(&p, "limit", 0, None);
    let offset = v.int(&p, "offset", 0, None).unwrap_or(0);
    let _compacted = v.boolean(&p, "include_compacted");
    let _images = v.boolean(&p, "inline_images");
    v.finish()?;
    // No limit means "the latest page"; with a limit, `oldest` by default.
    let order = match p
        .get("order")
        .unwrap_or(if limit.is_none() { "latest" } else { "oldest" })
    {
        "latest" => MessageOrder::Latest,
        "oldest" => MessageOrder::Oldest,
        _ => {
            return Err(RestError::bad_request(
                "order must be one of: oldest, latest",
            ))
        }
    };
    let wanted = session_profile(app, p.get("profile"))?;

    let not_found = || RestError::not_found("Session not found");
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(not_found());
    }
    // A session of another profile does not exist for this one.
    let owner = match app.store.get_session(&SessionId(id.to_owned())).await {
        Ok(rec) => rec.profile,
        Err(StoreError::NotFound(_)) => return Err(not_found()),
        Err(_) => return Err(RestError::internal()),
    };
    // The one exception: the session of a cron run. The cron routes list every job under `default`
    // whatever the profile of the job, so the app asks for a run's messages under that profile; the
    // session is the run's own, and the run was listed to this very caller.
    if wanted.as_deref().is_some_and(|w| w != owner)
        && !app.store.is_cron_run_session(id).await.unwrap_or(false)
    {
        return Err(not_found());
    }
    // Silent cap, reported back in `pagination.limit`.
    let limit = limit
        .unwrap_or(i64::from(MAX_PAGE_LIMIT))
        .min(i64::from(MAX_PAGE_LIMIT));
    let page = app
        .store
        .messages_page_budgeted(
            &SessionId(id.to_owned()),
            limit as u32,
            u32::try_from(offset).unwrap_or(u32::MAX),
            order,
            PAGE_BYTE_BUDGET,
        )
        .await
        .map_err(|e| match e {
            StoreError::NotFound(_) => not_found(),
            _ => RestError::internal(),
        })?;
    // A session without any message does not exist for this route (recorded
    // 404); the app then falls back to `session.resume`.
    if page.total == 0 {
        return Err(not_found());
    }
    // Rows dropped by the byte budget: report the KEPT count as the limit, so
    // that the app (`fetched >= limit` means "older rows may exist") keeps
    // paging instead of concluding the beginning was reached.
    let window = limit.min((page.total - offset).max(0));
    let limit = if (page.rows.len() as i64) < window {
        page.rows.len() as i64
    } else {
        limit
    };
    let rows: Vec<Value> = page.rows.into_iter().map(|m| message_row(id, m)).collect();
    let mut pagination = Map::new();
    pagination.insert("limit".into(), json!(limit));
    pagination.insert("offset".into(), json!(offset));
    pagination.insert(
        "order".into(),
        json!(match order {
            MessageOrder::Latest => "latest",
            MessageOrder::Oldest => "oldest",
        }),
    );
    pagination.insert("returned".into(), json!(rows.len()));
    Ok(Json(json!({
        "session_id": id,
        "profile": owner,
        "messages": rows,
        "pagination": pagination,
    })))
}

/// Longest query accepted, in characters.
const MAX_QUERY_CHARS: usize = 200;

/// `GET /api/sessions/search?q=<words>&limit=<n>[&profile=][&exclude_sources=][&sort=relevance|date]` :
/// `{"results": [row]}`, one row per conversation whose messages hold every word, those that answer best
/// first with the recent ones favoured (`sort=date`: most recently active first). When none holds them all, the words are tried with one left out: `closest` is `{"missing": word, "results": [row]}`, else null. A row: `session_id`, `lineage_root` (null: no compression chains), `snippet` (the
/// match marked `>>>like this<<<`), `role`, `source`, `model`, `session_started`, `title`,
/// `last_active`, `archived`, `profile`. A blank query answers an empty list.
pub(super) async fn search(
    State(app): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let id = authenticate(&app, &headers)
        .await
        .map_err(IntoResponse::into_response)?;
    search_inner(&app, &id.login, uri.query())
        .await
        .map_err(IntoResponse::into_response)
}

async fn search_inner(
    app: &AppState,
    login: &str,
    query: Option<&str>,
) -> Result<Json<Value>, RestError> {
    let p = Params::parse(query)?;
    let mut v = Validator::default();
    let limit = v.int(&p, "limit", 1, Some(100)).unwrap_or(20);
    v.finish()?;
    let q = p.get("q").unwrap_or("").trim();
    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(RestError::bad_request("q is too long"));
    }
    let profile = session_profile(app, p.get("profile"))?;
    let exclude = csv(&p, "exclude_sources");
    let by_relevance = p.get("sort") != Some("date");
    let role = app.governance.role(login).await;
    let find = |words: String| {
        let (profile, exclude) = (profile.clone(), exclude.clone());
        async move {
            let hits = app
                .store
                .search_messages(SearchQuery {
                    query: &words,
                    profile: profile.as_deref(),
                    exclude_sources: &exclude,
                    limit: limit as u32,
                    by_relevance,
                    ..SearchQuery::default()
                })
                .await
                .map_err(store_failure)?
                .hits;
            // `enterprise` mode: the sessions of other logins are left out.
            let mut kept = Vec::with_capacity(hits.len());
            for h in hits {
                if app
                    .governance
                    .can_access_session(login, role, &h.session_id)
                    .await
                {
                    kept.push(h);
                }
            }
            Ok::<_, RestError>(kept)
        }
    };
    let kept = find(q.to_owned()).await?;
    let mut closest: Option<(String, Vec<_>)> = None;
    if kept.is_empty() {
        for (left, rest) in one_word_less(q) {
            let found = find(rest).await?;
            // As many either way: the later word goes, most often added to narrow the search.
            if !found.is_empty() && found.len() >= closest.as_ref().map_or(0, |c| c.1.len()) {
                closest = Some((left, found));
            }
        }
    }
    let rows = |hits: Vec<neo_store::SearchHit>| -> Vec<Value> {
        hits.into_iter()
            .map(|h| {
                json!({
                    "session_id": h.session_id,
                    "lineage_root": null,
                    "snippet": h.snippet,
                    "role": h.role,
                    "source": h.source,
                    "model": h.model,
                    "title": h.title.unwrap_or_default(),
                    "session_started": secs(h.started_at),
                    "last_active": secs(h.last_active),
                    "archived": h.archived,
                    "profile": h.profile,
                })
            })
            .collect()
    };
    let closest = closest.map(|(missing, hits)| json!({"missing": missing, "results": rows(hits)}));
    Ok(Json(json!({ "results": rows(kept), "closest": closest })))
}

/// The plain words of `q` with one left out, each with the word left out. Nothing for a single word, a long
/// question, or a query that uses `"…"`, `OR`, `NOT`, `-word` or `prefix*`: those keep their exact meaning.
fn one_word_less(q: &str) -> Vec<(String, String)> {
    let words: Vec<&str> = q.split_whitespace().collect();
    let operator = |w: &&str| {
        w.contains(['"', '*']) || w.starts_with('-') || *w == "OR" || *w == "NOT" || *w == "AND"
    };
    if !(2..=6).contains(&words.len()) || words.iter().any(operator) {
        return Vec::new();
    }
    (0..words.len())
        .map(|i| {
            let mut rest = words.clone();
            let left = rest.remove(i);
            (left.to_owned(), rest.join(" "))
        })
        .collect()
}

#[cfg(test)]
mod closest_tests {
    use super::one_word_less;

    #[test]
    fn only_plain_words_are_left_out_one_at_a_time() {
        let all = one_word_less("budget annual report");
        assert_eq!(all[0], ("budget".into(), "annual report".into()));
        assert_eq!(all.len(), 3);
        for exact in [
            "report",
            "\"annual report\" budget",
            "a OR b",
            "a NOT b",
            "a -b",
            "pre* fix",
        ] {
            assert!(one_word_less(exact).is_empty(), "{exact}");
        }
    }
}
