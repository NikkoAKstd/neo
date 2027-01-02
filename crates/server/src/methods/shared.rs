//! RPC `workspaces.shared.*` and `session.workspace.use`: shared workspaces (docs/fr/contributing/notes/workspaces.md).
//!
//! A shared workspace has one owner profile, who invites and excludes other profiles, read-only or
//! read-write. Its files live in the owner's tool daemon; the calls of a session that works in it
//! are routed there (`ProfileWorkspaces` in `mod.rs`), read-only for a `ro` member. The owner checks
//! are in the store; here the profiles must exist.

use std::sync::Arc;

use neo_protocol::RpcError;
use neo_store::shared_workspaces::{Mode, Shared};
use neo_store::{SessionId, StoreError};
use serde_json::{json, Map, Value};

use super::{invalid_params, params_object, SessionLayer};
use crate::ws::Ctx;

const NOT_FOUND: i64 = 4071;
const FORBIDDEN: i64 = 4072;
const CONFLICT: i64 = 4073;
const INTERNAL: i64 = 5071;

fn text(p: &Map<String, Value>, key: &str) -> String {
    p.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned()
}

fn map(e: StoreError) -> RpcError {
    match e {
        StoreError::InvalidContent(_) => invalid_params("invalid shared workspace name"),
        StoreError::NotFound(_) => RpcError::new(NOT_FOUND, "no such shared workspace or member"),
        StoreError::Conflict(m) if m.contains("only the owner") => RpcError::new(FORBIDDEN, m),
        StoreError::Conflict(m) => RpcError::new(CONFLICT, m),
        _ => RpcError::new(INTERNAL, "storage error"),
    }
}

fn row(s: &Shared, profile: &str) -> Value {
    json!({
        "name": s.name,
        "owner": s.owner,
        "role": s.role_of(profile).map_or("", |r| r.as_str()),
        "members": s.members.iter()
            .map(|(p, m)| json!({"profile": p, "mode": m.as_str()}))
            .collect::<Vec<_>>(),
        "created_at": s.created_at,
    })
}

/// The acting profile (`profile`, default `default`); it must exist.
pub(super) fn actor(layer: &SessionLayer, p: &Map<String, Value>) -> Result<String, RpcError> {
    let a = match text(p, "profile") {
        t if t.is_empty() => neo_store::profile::DEFAULT_PROFILE.to_owned(),
        t => t,
    };
    if !layer.profiles.exists(&a) {
        return Err(RpcError::new(NOT_FOUND, "no such profile"));
    }
    Ok(a)
}

fn mode_of(p: &Map<String, Value>) -> Result<Mode, RpcError> {
    Mode::parse(&text(p, "mode")).ok_or_else(|| invalid_params("mode is `ro` or `rw`"))
}

/// `workspaces.shared.list` `{profile}`: the shared workspaces the profile owns or belongs to.
pub(super) async fn list(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let who = actor(&layer, &p)?;
    let mut rows = layer.store.list_shared_for(&who).await.map_err(map)?;
    // An agent closed to the person is not named (#165): neither its workspaces nor it among the members.
    if let Some(g) = layer.governance.get() {
        let login = &ctx.identity.login;
        let mut closed = std::collections::HashSet::new();
        for name in rows.iter().flat_map(profiles_in) {
            if !g.may_use_agent(login, &name).await {
                closed.insert(name);
            }
        }
        rows.retain(|s| !closed.contains(&s.owner));
        for s in &mut rows {
            s.members.retain(|(m, _)| !closed.contains(m));
        }
    }
    Ok(json!({"workspaces": rows.iter().map(|s| row(s, &who)).collect::<Vec<_>>()}))
}

/// `workspaces.shared.create` `{profile, name}`: `profile` becomes the owner.
pub(super) async fn create(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let who = actor(&layer, &p)?;
    let s = layer
        .store
        .create_shared(&who, &text(&p, "name"))
        .await
        .map_err(map)?;
    Ok(row(&s, &who))
}

/// `workspaces.shared.invite` `{profile, name, member, mode}`: only the owner.
pub(super) async fn invite(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let who = actor(&layer, &p)?;
    let member = text(&p, "member");
    if !layer.profiles.exists(&member) {
        return Err(RpcError::new(NOT_FOUND, "no such profile"));
    }
    let name = text(&p, "name");
    let before = profiles_of(&layer, &name).await;
    let s = layer
        .store
        .invite_shared(&who, &name, &member, mode_of(&p)?)
        .await
        .map_err(map)?;
    follow(&layer, &s, &before).await;
    Ok(row(&s, &who))
}

/// `workspaces.shared.kick` `{profile, name, member}`: only the owner.
pub(super) async fn kick(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let who = actor(&layer, &p)?;
    let name = text(&p, "name");
    let before = profiles_of(&layer, &name).await;
    let s = layer
        .store
        .kick_shared(&who, &name, &text(&p, "member"))
        .await
        .map_err(map)?;
    follow(&layer, &s, &before).await;
    Ok(row(&s, &who))
}

/// `workspaces.shared.leave` `{profile, name}`: a member leaves.
pub(super) async fn leave(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let who = actor(&layer, &p)?;
    let name = text(&p, "name");
    let before = profiles_of(&layer, &name).await;
    layer.store.leave_shared(&name, &who).await.map_err(map)?;
    if let Ok(Some(s)) = layer.store.get_shared(&name).await {
        follow(&layer, &s, &before).await;
    }
    Ok(json!({"ok": true}))
}

/// `workspaces.shared.delete` `{profile, name}`: only the owner; the files go with it.
pub(super) async fn delete(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let who = actor(&layer, &p)?;
    let name = text(&p, "name");
    layer.store.delete_shared(&who, &name).await.map_err(map)?;
    layer.drop_shared_workspace(&who, &name).await;
    Ok(json!({"ok": true}))
}

/// `session.workspace.use` `{session_id, name}`: the session works in the shared workspace `name`
/// (its profile must be the owner or a member); `name` empty or null: back to its own workspace.
pub(super) async fn use_workspace(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let s = layer.resolve(&p).await?;
    let id = SessionId(s.stored_id);
    let rec = layer
        .store
        .get_session(&id)
        .await
        .map_err(super::store_error)?;
    let name = text(&p, "name");
    if name.is_empty() {
        layer
            .store
            .set_session_workspace(&id.0, None)
            .await
            .map_err(map)?;
        return Ok(json!({"workspace": Value::Null}));
    }
    let shared = layer
        .store
        .get_shared(&name)
        .await
        .map_err(map)?
        .ok_or_else(|| RpcError::new(NOT_FOUND, "no such shared workspace or member"))?;
    let Some(role) = layer
        .store
        .shared_role(&shared, &rec.profile)
        .await
        .map_err(map)?
    else {
        return Err(RpcError::new(
            FORBIDDEN,
            "this profile is not in that shared workspace",
        ));
    };
    layer
        .store
        .set_session_workspace(&id.0, Some(&name))
        .await
        .map_err(map)?;
    Ok(json!({"workspace": name, "owner": shared.owner, "role": role.as_str()}))
}

/// The profiles that work in a shared workspace: its owner, then its invited members.
fn profiles_in(s: &neo_store::shared_workspaces::Shared) -> Vec<String> {
    std::iter::once(s.owner.clone())
        .chain(s.members.iter().map(|(m, _)| m.clone()))
        .collect()
}

async fn profiles_of(layer: &SessionLayer, name: &str) -> Vec<String> {
    match layer.store.get_shared(name).await {
        Ok(Some(s)) => profiles_in(&s),
        _ => Vec::new(),
    }
}

/// A room linked to a shared workspace **follows** it: while its members are exactly the workspace's
/// (`before`: who sat in the workspace just before this change), an invited agent joins the room and an
/// excluded one leaves it. A room whose members were chosen by hand (another set) is left alone.
/// Existing members keep their `member_id`, handle and display name; the room never loses its owner
/// and never exceeds `rooms.max_members`. Their past events and hidden sessions are untouched.
async fn follow(
    layer: &SessionLayer,
    shared: &neo_store::shared_workspaces::Shared,
    before: &[String],
) {
    let after = profiles_in(shared);
    if after.len() == before.len() && after.iter().all(|p| before.contains(p)) {
        return;
    }
    let Ok(rooms) = layer.store.rooms_of_workspace(&shared.name).await else {
        return;
    };
    let max = layer.rooms.limits().max_members;
    for room_id in rooms {
        let Ok(room) = layer.store.get_room(&room_id, false).await else {
            continue;
        };
        let current: Vec<&str> = room
            .members
            .iter()
            .filter_map(|m| m.get("profile").and_then(serde_json::Value::as_str))
            .collect();
        if current.len() != before.len() || !before.iter().all(|p| current.contains(&p.as_str())) {
            continue;
        }
        let mut next: Vec<serde_json::Value> = room
            .members
            .iter()
            .filter(|m| {
                m.get("profile")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|p| after.iter().any(|a| a == p))
            })
            .cloned()
            .collect();
        for prof in &after {
            if next.len() >= max {
                break;
            }
            let taken = |k: &str, v: &str| {
                next.iter().any(|m| {
                    m.get(k)
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|x| x.eq_ignore_ascii_case(v))
                })
            };
            if taken("profile", prof) {
                continue;
            }
            // Le profil racine se cite `@neo`.
            let base = if prof == neo_store::profile::DEFAULT_PROFILE {
                neo_store::profile::DEFAULT_PROFILE_NAME
            } else {
                prof
            };
            let mut id = base.to_owned();
            let mut n = 2;
            while taken("member_id", &id) || taken("handle", &id) {
                id = format!("{base}-{n}");
                n += 1;
            }
            next.push(json!({"member_id": id, "profile": prof, "handle": id}));
        }
        if !next.is_empty() {
            let _ = layer.store.set_room_members(&room_id, next).await;
        }
    }
}
