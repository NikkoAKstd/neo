//! `groups.capabilities|list|create|state|log|rename|disband|send|stop|approve|retry|continue` : le « Group
//! Chat » de hermex : stockage, cycle de vie et tours (un message fait répondre les membres
//! qu'il vise, qui peuvent en citer d'autres) et 4 (approbations, arrêt, reprise) ; voir `rooms.rs`. Formes de `tui_gateway/methods_groups.py` et de `gateway/hosted_rooms.py` de
//! hermes-agent ; rien n'a été essayé avec l'app réelle.
//!
//! `groups.discard` n'est pas annoncé (upstream ne l'offre que sur une passerelle « canonique ») :
//! hermex ne propose alors que Retry pour un tour indéterminé.
//!
//! Écarts assumés :
//! - Un seul hôte, une seule autorité : `authority_gateway_id` vaut l'`install_id` de `/api/status`
//!   (`neo`) et `authority_epoch` reste à 1 ; ni pairs, ni réplicas, ni promotion.
//! - `room_link` est toujours désactivé (`reason` : `not_supported`).
//! - Les membres sont figés à la création : `member_id`, `profile` (qui doit exister), `handle`,
//!   `display_name` ; 1 à `rooms.max_members` membres (12 au plus ; upstream : 128), sans doublon de
//!   `member_id` ni de `handle`. Tout autre champ est ignoré.
//! - `groups.state` rend un contexte vide (`routing: everyone`) ; `driver_status` compte les messages en
//!   attente (`queued`), en cours (`running`), en arrêt (`stopping`) et indéterminés, et liste les
//!   actions en attente : une carte d'approbation par outil en attente, un `retry` par tour
//!   indéterminé après un redémarrage.
//! - Un profil ne siège qu'une fois dans un salon (sa session cachée `Group: <room_id>` est unique).
//! - Les limites sont celles de `rooms:` dans `config.yaml` (voir `rooms_config.rs`) : interrupteur
//!   `enabled`, membres, messages en attente par salon, tours de discussion, tours par jour. Texte d'un
//!   message : 64 Kio au plus.
//! - `groups.disband` supprime aussi les sessions cachées des membres ; `groups.list` lance, une fois par
//!   démarrage, le balayage de celles de salons disparus.
//! - Une erreur de validation ou de conflit répond le code propre à la méthode (upstream : 4110
//!   création, 4112 journal, 4113 suppression, 4114 état, 4117 renommage), le message fixe du serveur.

use std::sync::Arc;

use neo_protocol::RpcError;
use neo_store::rooms::{
    EventPage, Room, RoomEvent, Tombstone, MAX_LOG_LIMIT, MAX_ROOM_LIST_LIMIT, MAX_ROOM_NAME_CHARS,
};
use neo_store::shared_workspaces::RoomSettings;
use neo_store::StoreError;
use serde_json::{json, Map, Value};

use sha2::{Digest, Sha256};

use super::rooms;
use super::{handler, params_object, SessionLayer};
use crate::ws::Ctx;

/// L'`install_id` de `/api/status`.
const GATEWAY_ID: &str = "neo";
const PROTOCOL_VERSION: i64 = 2;
const MAX_ID_CHARS: usize = 128;
/// Longueur du `display_name` d'un membre.
const MAX_DISPLAY_NAME_CHARS: usize = 200;
/// Texte d'un message de l'utilisateur.
const MAX_TEXT_BYTES: usize = 64 * 1024;

/// Les méthodes de ce lot, dans l'ordre annoncé par `groups.capabilities`.
const METHODS: [&str; 12] = [
    "groups.capabilities",
    "groups.list",
    "groups.create",
    "groups.state",
    "groups.send",
    "groups.rename",
    "groups.log",
    "groups.disband",
    "groups.stop",
    "groups.approve",
    "groups.retry",
    "groups.continue",
];

// Codes d'upstream : `<méthode>` générique, et celui d'une erreur de salon (validation, conflit).
const LIST_FAILED: i64 = 5110;
const CREATE_FAILED: i64 = 5111;
const CREATE_ROOM: i64 = 4110;
const LOG_FAILED: i64 = 5113;
const LOG_ROOM: i64 = 4112;
const DISBAND_FAILED: i64 = 5114;
const DISBAND_ROOM: i64 = 4113;
const STATE_FAILED: i64 = 5115;
const STATE_ROOM: i64 = 4114;
const STOP_FAILED: i64 = 5116;
const APPROVE_FAILED: i64 = 5119;
const RETRY_FAILED: i64 = 5118;
const CONTINUE_FAILED: i64 = 5126;
const CONTINUE_ROOM: i64 = 4128;
/// Continues one discussion may take (each is another full budget).
const MAX_DISCUSSION_CONTINUES: u32 = 5;
const SEND_FAILED: i64 = 5112;
const SEND_ROOM: i64 = 4111;
const RENAME_FAILED: i64 = 5117;
const RENAME_ROOM: i64 = 4117;

/// Enregistre les méthodes de ce module.
pub(super) fn register(d: &mut crate::ws::Dispatcher, layer: &Arc<SessionLayer>) {
    d.register("groups.capabilities", handler(layer, capabilities));
    d.register("groups.list", gated(layer, list));
    d.register("groups.create", gated(layer, create));
    d.register("groups.state", gated(layer, state));
    d.register("groups.send", gated(layer, send));
    d.register("groups.stop", gated(layer, stop));
    d.register("groups.approve", gated(layer, approve));
    d.register("groups.retry", gated(layer, retry));
    d.register("groups.continue", gated(layer, continue_discussion));
    d.register("groups.discard", gated(layer, discard));
    d.register("groups.rename", gated(layer, rename));
    d.register("groups.log", gated(layer, log));
    d.register("groups.disband", gated(layer, disband));
    // Not announced by `groups.capabilities` (hermex does not know it): the WebUI calls it directly.
    d.register("groups.settings", gated(layer, settings));
}

/// [`handler`], for those who may use rooms only (`enterprise.room_access`).
fn gated<F, Fut>(layer: &Arc<SessionLayer>, f: F) -> crate::ws::Handler
where
    F: Fn(Arc<SessionLayer>, Ctx, Value) -> Fut + Copy + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<Value, RpcError>> + Send + 'static,
{
    handler(
        layer,
        move |layer: Arc<SessionLayer>, ctx: Ctx, params| async move {
            if let Some(g) = layer.governance.get() {
                if !g.may_use_rooms(&ctx.identity.login).await {
                    return Err(RpcError::new(SERVICE_OFF, crate::governance::ROOMS_CLOSED));
                }
            }
            f(layer, ctx, params).await
        },
    )
}

// ----------------------------------------------------------------------------- validation

/// Les salons sont éteints (`rooms.enabled: false`) : le service n'est pas disponible (upstream : 4123).
const SERVICE_OFF: i64 = 4123;

fn require_enabled(layer: &SessionLayer) -> Result<(), RpcError> {
    if layer.rooms.limits().enabled {
        Ok(())
    } else {
        Err(RpcError::new(
            SERVICE_OFF,
            "Group Chats are turned off on this server (rooms.enabled).",
        ))
    }
}

/// Une refusal de salon : le code de la méthode et un message fixe.
fn room_error(code: i64, message: &str) -> RpcError {
    RpcError::new(code, message)
}

fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && id.chars().count() <= MAX_ID_CHARS
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'))
}

fn id_param(p: &Map<String, Value>, key: &str, code: i64) -> Result<String, RpcError> {
    match p.get(key) {
        Some(Value::String(s)) if valid_id(s) => Ok(s.clone()),
        _ => Err(room_error(
            code,
            &format!("{key} is not a valid identifier"),
        )),
    }
}

fn name_param(p: &Map<String, Value>, code: i64) -> Result<String, RpcError> {
    match p.get("name") {
        Some(Value::String(s))
            if !s.trim().is_empty()
                && s.trim().chars().count() <= MAX_ROOM_NAME_CHARS
                && !s.contains('\0') =>
        {
            Ok(s.trim().to_owned())
        }
        _ => Err(room_error(
            code,
            "name must be 1 to 200 characters of visible text",
        )),
    }
}

/// An integer parameter within `min..=max`, `default` when absent.
fn int_param(
    p: &Map<String, Value>,
    key: &str,
    default: i64,
    min: i64,
    max: i64,
    code: i64,
) -> Result<i64, RpcError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(v) if (min..=max).contains(&v) => Ok(v),
            _ => Err(room_error(code, &format!("{key} is out of range"))),
        },
        Some(_) => Err(room_error(code, &format!("{key} must be an integer"))),
    }
}

fn flag(p: &Map<String, Value>, key: &str) -> bool {
    p.get(key) == Some(&Value::Bool(true))
}

/// The frozen members: only the four known fields are kept, the profile must exist.
fn members_param(layer: &SessionLayer, p: &Map<String, Value>) -> Result<Vec<Value>, RpcError> {
    let bad = |m: &str| room_error(CREATE_ROOM, m);
    let Some(Value::Array(list)) = p.get("members") else {
        return Err(bad("members must be a list"));
    };
    let max = layer.rooms.limits().max_members;
    if list.is_empty() || list.len() > max {
        return Err(bad(&format!("a Group Chat needs 1 to {max} members")));
    }
    let (mut ids, mut handles, mut profiles) = (Vec::new(), Vec::new(), Vec::new());
    let mut out = Vec::with_capacity(list.len());
    for m in list {
        let Some(o) = m.as_object() else {
            return Err(bad("each room member must be an object"));
        };
        let text = |k: &str| o.get(k).and_then(Value::as_str);
        let (Some(member_id), Some(profile), Some(handle)) =
            (text("member_id"), text("profile"), text("handle"))
        else {
            return Err(bad("a member needs member_id, profile and handle"));
        };
        if !valid_id(member_id) || !valid_id(handle) {
            return Err(bad("member_id and handle must be valid identifiers"));
        }
        let profile = layer
            .profiles
            .get(profile)
            .map_err(|_| bad("a member's profile does not exist"))?
            .name;
        if ids.contains(&member_id.to_lowercase()) || handles.contains(&handle.to_lowercase()) {
            return Err(bad("member_id and handle must be unique in a room"));
        }
        if profiles.contains(&profile) {
            return Err(bad("a profile can only sit once in a room"));
        }
        profiles.push(profile.clone());
        ids.push(member_id.to_lowercase());
        handles.push(handle.to_lowercase());
        let mut member = json!({"member_id": member_id, "profile": profile, "handle": handle});
        match o.get("display_name") {
            None | Some(Value::Null) => {}
            Some(Value::String(d))
                if !d.trim().is_empty()
                    && d.trim().chars().count() <= MAX_DISPLAY_NAME_CHARS
                    && !d.contains('\0') =>
            {
                member["display_name"] = json!(d.trim());
            }
            Some(_) => return Err(bad("display_name must be a short text")),
        }
        out.push(member);
    }
    Ok(out)
}

// ----------------------------------------------------------------------------- formes

fn room_json(r: &Room, idempotent: bool) -> Value {
    let mut v = json!({
        "room_id": r.room_id,
        "name": r.name,
        "members": r.members,
        "authority_gateway_id": r.authority_gateway_id,
        "authority_epoch": r.authority_epoch,
        "revision": r.revision,
        "created_at": r.created_at,
        "updated_at": r.updated_at,
        "idempotent": idempotent,
        "latest_seq": r.latest_seq,
    });
    if let Some(at) = r.disbanded_at {
        v["disbanded_at"] = json!(at);
    }
    v
}

fn event_json(e: &RoomEvent, idempotent: bool) -> Value {
    json!({
        "room_id": e.room_id,
        "seq": e.seq,
        "event_id": e.event_id,
        "kind": e.kind,
        "actor": e.actor,
        "authority_epoch": e.authority_epoch,
        "payload": e.payload,
        "created_at": e.created_at,
        "idempotent": idempotent,
    })
}

fn page_json(p: &EventPage) -> Value {
    json!({
        "events": p.events.iter().map(|e| event_json(e, false)).collect::<Vec<_>>(),
        "cursor": p.cursor,
        "latest_seq": p.latest_seq,
        "has_more": p.has_more,
        "authority": {"gateway_id": p.authority_gateway_id, "epoch": p.authority_epoch},
    })
}

fn tombstone_json(t: &Tombstone) -> Value {
    json!({
        "room_id": t.room_id,
        "disbanded_at": t.disbanded_at,
        "idempotent": t.idempotent,
        "event": event_json(&t.event, t.idempotent),
    })
}

/// Un échec du store : un salon absent, en conflit ou refusé répond le code de la méthode pour un
/// salon ; le reste, le code générique.
fn failure(e: StoreError, room_code: i64, code: i64) -> RpcError {
    match e {
        StoreError::NotFound(_) => room_error(room_code, "hosted room not found"),
        StoreError::Conflict(msg) | StoreError::InvalidContent(msg) => room_error(room_code, &msg),
        StoreError::TooLarge { .. } => room_error(room_code, "the request is too large"),
        _ => RpcError::new(code, "storage error"),
    }
}

// ----------------------------------------------------------------------------- méthodes

/// `groups.capabilities` : le protocole de salons que ce serveur tient.
async fn capabilities(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    _params: Value,
) -> Result<Value, RpcError> {
    let registry = layer.profiles.clone();
    let names = tokio::task::spawn_blocking(move || {
        registry
            .list()
            .into_iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Ok(json!({
        "protocol_version": PROTOCOL_VERSION,
        // Off: hermex hides the rooms.
        "driver": layer.rooms.limits().enabled,
        "persistent_process": false,
        "authority_gateway_id": GATEWAY_ID,
        "room_link": {"enabled": false, "reason": "not_supported"},
        "features": ["room_identity", "monotonic_log", "replayable_disband", "typed_events"],
        "methods": METHODS,
        "max_log_limit": MAX_LOG_LIMIT,
        "seatable_profiles": names,
    }))
}

/// `groups.list {limit?, offset?, include_disbanded?}` → `{rooms, next_offset}`.
impl SessionLayer {
    /// Whether `login` may use every agent of the room. A room that cannot be read is left to its method.
    pub(crate) async fn may_use_room(&self, login: &str, room_id: &str) -> bool {
        match self.store.get_room(room_id, true).await {
            Ok(room) => {
                self.may_use_all(
                    login,
                    room.members.iter().map(|m| {
                        m.get("profile")
                            .and_then(Value::as_str)
                            .unwrap_or("default")
                    }),
                )
                .await
            }
            Err(_) => true,
        }
    }

    async fn may_use_all<'a>(&self, login: &str, agents: impl Iterator<Item = &'a str>) -> bool {
        let Some(g) = self.governance.get() else {
            return true;
        };
        for a in agents {
            if !g.may_use_agent(login, a).await {
                return false;
            }
        }
        true
    }
}

async fn list(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    // Once per start, off the request's path: the hidden sessions of rooms that no longer exist.
    tokio::spawn(rooms::sweep_orphans(layer.clone()));
    let p = params_object(&params)?;
    let limit = int_param(
        &p,
        "limit",
        MAX_ROOM_LIST_LIMIT as i64,
        1,
        MAX_ROOM_LIST_LIMIT as i64,
        LIST_FAILED,
    )?;
    let offset = int_param(&p, "offset", 0, 0, i64::from(u32::MAX), LIST_FAILED)?;
    let rooms = layer
        .store
        .list_rooms(flag(&p, "include_disbanded"), limit as u32, offset as u32)
        .await
        .map_err(|e| failure(e, LIST_FAILED, LIST_FAILED))?;
    let next = (rooms.len() as i64 == limit).then_some(offset + limit);
    let links = layer.store.room_workspaces().await.unwrap_or_default();
    let mut open = Vec::with_capacity(rooms.len());
    for r in &rooms {
        if layer.may_use_room(&ctx.identity.login, &r.room_id).await {
            open.push(r);
        }
    }
    Ok(json!({
        "rooms": open.iter().map(|r| {
            let mut v = room_json(r, false);
            if let Some(w) = links.get(&r.room_id) {
                v["workspace"] = json!(w);
            }
            v
        }).collect::<Vec<_>>(),
        "next_offset": next,
    }))
}

/// `groups.create {room_id, name, members?, workspace?, profile?}` → `{room}` ; idempotent par `room_id`.
///
/// `workspace` : un workspace partagé dont `profile` (défaut `default`) est owner ou membre. Le salon y
/// est rattaché : la session cachée de chaque membre y travaille (mêmes fichiers pour tous). Sans
/// `members`, les membres sont l'owner et les membres du workspace (handle = nom du profil, `neo` pour le profil racine).
async fn create(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    require_enabled(&layer)?;
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", CREATE_ROOM)?;
    let name = name_param(&p, CREATE_ROOM)?;
    let workspace = match p.get("workspace") {
        None | Some(Value::Null) => None,
        Some(Value::String(w)) if !w.trim().is_empty() => Some(w.trim().to_owned()),
        Some(_) => {
            return Err(room_error(
                CREATE_ROOM,
                "workspace must be a shared workspace name",
            ))
        }
    };
    let mut p = p;
    if let Some(w) = &workspace {
        let who = super::shared::actor(&layer, &p)?;
        let shared = layer
            .store
            .get_shared(w)
            .await
            .map_err(|e| failure(e, CREATE_ROOM, CREATE_FAILED))?
            .ok_or_else(|| room_error(CREATE_ROOM, "no such shared workspace"))?;
        if layer
            .store
            .shared_role(&shared, &who)
            .await
            .map_err(|e| failure(e, CREATE_ROOM, CREATE_FAILED))?
            .is_none()
        {
            return Err(room_error(
                CREATE_ROOM,
                "this profile is not in that shared workspace",
            ));
        }
        let given = matches!(p.get("members"), Some(Value::Array(a)) if !a.is_empty());
        if !given {
            let list: Vec<Value> = std::iter::once(shared.owner.clone())
                .chain(shared.members.iter().map(|(m, _)| m.clone()))
                .map(|prof| {
                    // Le profil racine se cite `@neo`.
                    let handle = if prof == neo_store::profile::DEFAULT_PROFILE {
                        neo_store::profile::DEFAULT_PROFILE_NAME
                    } else {
                        &prof
                    };
                    json!({"member_id": handle, "profile": prof, "handle": handle})
                })
                .collect();
            p.insert("members".into(), Value::Array(list));
        }
    }
    let members = members_param(&layer, &p)?;
    if !layer
        .may_use_all(
            &ctx.identity.login,
            members.iter().map(|m| {
                m.get("profile")
                    .and_then(Value::as_str)
                    .unwrap_or("default")
            }),
        )
        .await
    {
        return Err(room_error(CREATE_ROOM, "no such agent"));
    }
    let (room, idempotent) = layer
        .store
        .create_room(&room_id, &name, members, GATEWAY_ID)
        .await
        .map_err(|e| failure(e, CREATE_ROOM, CREATE_FAILED))?;
    if let Some(w) = &workspace {
        layer
            .store
            .set_room_workspace(&room.room_id, Some(w))
            .await
            .map_err(|e| failure(e, CREATE_ROOM, CREATE_FAILED))?;
    }
    let mut v = room_json(&room, idempotent);
    if let Some(w) = workspace {
        v["workspace"] = json!(w);
    }
    Ok(json!({"room": v}))
}

/// Longest time limit of a discussion: one week.
const MAX_DURATION_S: u64 = 7 * 24 * 3600;

fn settings_json(s: &RoomSettings, layer: &SessionLayer) -> Value {
    let l = layer.rooms.limits();
    json!({
        "effort": s.effort.clone().unwrap_or_else(|| "none".into()),
        "fast": s.fast,
        "approval_mode": s.approval.clone().unwrap_or_else(|| "default".into()),
        // The discussion length in force (the room's own, else the server's) and the server's defaults.
        "rounds": s.rounds.unwrap_or(l.max_rounds),
        "member_messages": s.member_messages.unwrap_or(l.max_member_messages),
        "open": s.open,
        "duration_s": s.duration_s,
        "kanban_board": s.kanban_board,
        "default_rounds": l.max_rounds,
        "default_member_messages": l.max_member_messages,
    })
}

/// `groups.settings {room_id, effort?, fast?, approval_mode?}` → `{settings}`: what the room applies to its
/// members' hidden sessions before each of their turns (the next ones; a turn that runs is not changed).
/// `effort`: `none` (the member's default) or `minimal`…`ultra`; `fast`: a boolean or `fast`/`normal`;
/// `approval_mode`: `manual`, `smart`, `off`, or `default` (the member's policy). Only the keys sent change.
async fn settings(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    require_enabled(&layer)?;
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", STATE_ROOM)?;
    let room = layer
        .store
        .get_room(&room_id, false)
        .await
        .map_err(|e| failure(e, STATE_ROOM, STATE_FAILED))?;
    if room.disbanded_at.is_some() {
        return Err(room_error(STATE_ROOM, "the room is disbanded"));
    }
    let bad = |m: &str| RpcError::new(neo_protocol::codes::INVALID_PARAMS, m);
    let mut cur = layer
        .store
        .room_settings(&room_id)
        .await
        .map_err(|e| failure(e, STATE_ROOM, STATE_FAILED))?;
    if let Some(v) = p.get("effort") {
        let e = v
            .as_str()
            .ok_or_else(|| bad("effort must be a text"))?
            .trim()
            .to_ascii_lowercase();
        if e.is_empty() || e == "none" {
            cur.effort = None;
        } else if crate::aux_model::REASONING_EFFORTS.contains(&e.as_str()) {
            cur.effort = Some(e);
        } else {
            return Err(bad(
                "effort must be one of: none, minimal, low, medium, high, xhigh, max, ultra",
            ));
        }
    }
    if let Some(v) = p.get("fast") {
        cur.fast = match v {
            Value::Bool(b) => *b,
            Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
                "1" | "on" | "true" | "yes" | "fast" => true,
                "0" | "off" | "false" | "no" | "normal" | "" => false,
                _ => return Err(bad("fast must be on, off, fast or normal")),
            },
            _ => return Err(bad("fast must be on or off")),
        };
    }
    if let Some(v) = p.get("approval_mode") {
        let m = v
            .as_str()
            .ok_or_else(|| bad("approval_mode must be a text"))?
            .trim()
            .to_ascii_lowercase();
        cur.approval = match m.as_str() {
            "" | "default" => None,
            "manual" | "smart" | "off" => Some(m),
            _ => {
                return Err(bad(
                    "approval_mode must be one of: manual, smart, off, default",
                ))
            }
        };
    }
    // Open channel (no cap on turns) and the optional time limit of a discussion (seconds, null / 0: none).
    if let Some(v) = p.get("open") {
        cur.open = v.as_bool().ok_or_else(|| bad("open must be a boolean"))?;
    }
    if let Some(v) = p.get("duration_s") {
        cur.duration_s = match v {
            Value::Null => None,
            Value::Number(n) => match n.as_u64() {
                Some(0) => None,
                Some(k) if (1..=MAX_DURATION_S).contains(&k) => Some(k),
                _ => {
                    return Err(bad(&format!(
                        "duration_s must be 0 (no limit) or in 1..={MAX_DURATION_S}"
                    )))
                }
            },
            _ => return Err(bad("duration_s must be a number")),
        };
    }
    // Discussion length: a number in the allowed range, or null / 0 for the server's default.
    for (key, range, slot) in [
        ("rounds", neo_store::rooms_config::MAX_ROUNDS_RANGE, 0),
        (
            "member_messages",
            neo_store::rooms_config::MAX_MEMBER_MESSAGES_RANGE,
            1,
        ),
    ] {
        let Some(v) = p.get(key) else { continue };
        let n = match v {
            Value::Null => None,
            Value::Number(n) => match n.as_u64() {
                Some(0) => None,
                Some(k) if range.contains(&(k as usize)) => Some(k as usize),
                _ => {
                    return Err(bad(&format!(
                        "{key} must be 0 (default) or in {}..={}",
                        range.start(),
                        range.end()
                    )))
                }
            },
            _ => return Err(bad(&format!("{key} must be a number"))),
        };
        if slot == 0 {
            cur.rounds = n
        } else {
            cur.member_messages = n
        }
    }
    // The Kanban board the room follows (null / "": none). Only what happens AFTER the choice is announced.
    let before = cur.kanban_board.clone();
    if let Some(v) = p.get("kanban_board") {
        cur.kanban_board = match v {
            Value::Null => None,
            Value::String(b) if b.trim().is_empty() => None,
            Value::String(b) => {
                let b = b.trim();
                let known = layer
                    .store
                    .kanban_boards(false)
                    .await
                    .map(|(boards, _)| boards.iter().any(|x| x.slug == b))
                    .unwrap_or(false);
                if !known {
                    return Err(bad("kanban_board is not an existing board"));
                }
                Some(b.to_owned())
            }
            _ => return Err(bad("kanban_board must be a text")),
        };
    }
    layer
        .store
        .set_room_settings(&room_id, cur.clone())
        .await
        .map_err(|e| failure(e, STATE_ROOM, STATE_FAILED))?;
    if cur.kanban_board != before {
        if let Some(b) = &cur.kanban_board {
            let latest = layer.store.kanban_latest_event(b).await.unwrap_or(0);
            let _ = layer.store.set_room_kanban_cursor(&room_id, latest).await;
        }
    }
    Ok(json!({"settings": settings_json(&cur, &layer)}))
}

/// `groups.state {room_id, include_disbanded?}` → `{room, context?, driver_status?}`.
async fn state(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", STATE_ROOM)?;
    let room = layer
        .store
        .get_room(&room_id, flag(&p, "include_disbanded"))
        .await
        .map_err(|e| failure(e, STATE_ROOM, STATE_FAILED))?;
    let mut out = json!({"room": room_json(&room, false)});
    if let Ok(Some(w)) = layer.store.room_workspace(&room_id).await {
        out["room"]["workspace"] = json!(w);
    }
    if let Ok(s) = layer.store.room_settings(&room_id).await {
        out["room"]["settings"] = settings_json(&s, &layer);
    }
    if room.disbanded_at.is_none() {
        out["context"] = json!({
            "purpose": "", "notes": "", "routing": "everyone", "lead_member_id": ""
        });
        let (queued, running, stopping) = layer.rooms.counts(&room_id);
        let lost = rooms::indeterminate(&layer, &room).await;
        let mut actions = rooms::approval_actions(&layer, &room_id);
        let blocked = !actions.is_empty() || stopping > 0 || !lost.is_empty();
        actions.extend(lost.iter().map(|i| {
            json!({
                "kind": "retry",
                "member_id": i.member.member_id,
                "task_id": i.task_id,
                "execution_generation": i.generation,
            })
        }));
        let mut counts = Map::new();
        for (key, n) in [
            ("queued", queued),
            ("running", running),
            ("stopping", stopping),
            ("indeterminate", lost.len()),
        ] {
            if n > 0 {
                counts.insert(key.into(), json!(n));
            }
        }
        let activity: Vec<Value> = layer
            .rooms
            .working(&room_id)
            .into_iter()
            .map(|m| json!({"member_id": m}))
            .collect();
        out["driver_status"] = json!({
            "running": true,
            "working": running > 0,
            "blocked": blocked,
            "counts": counts,
            "pending_actions": actions,
            "member_activity": activity,
            "last_error": null,
            "max_rounds": layer
                .store
                .room_settings(&room_id)
                .await
                .ok()
                .and_then(|s| s.rounds)
                .unwrap_or(layer.rooms.limits().max_rounds),
            "routing_modes": ["everyone"],
            "peer_routes": [],
        });
    }
    Ok(out)
}

/// `groups.send {room_id, event_id, payload: {text, thread_id}}` → `{event, client_event_id, accepted,
/// driver_started}` : ajoute le message au journal (idempotent par `event_id`) et fait répondre le
/// membre adressé. Le résultat accuse l'ajout, pas la réponse d'un bot.
async fn send(layer: Arc<SessionLayer>, ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    require_enabled(&layer)?;
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", SEND_ROOM)?;
    let client_event_id = id_param(&p, "event_id", SEND_ROOM)?;
    let Some(payload) = p.get("payload").and_then(Value::as_object) else {
        return Err(room_error(SEND_ROOM, "payload must be an object"));
    };
    let text = match payload.get("text") {
        Some(Value::String(t))
            if !t.trim().is_empty() && t.len() <= MAX_TEXT_BYTES && !t.contains('\0') =>
        {
            t.trim().to_owned()
        }
        _ => {
            return Err(room_error(
                SEND_ROOM,
                "text must be 1 to 64 KiB of visible text",
            ))
        }
    };
    let thread_id = id_param(payload, "thread_id", SEND_ROOM)?;
    let room = layer
        .store
        .get_room(&room_id, false)
        .await
        .map_err(|e| failure(e, SEND_ROOM, SEND_FAILED))?;
    let Some(place) = layer.rooms.admit(&room_id) else {
        return Err(RpcError {
            code: SEND_ROOM,
            message: "too many messages are waiting in this chat; try again shortly".into(),
            data: Some(json!({"admitted": false})),
        });
    };
    // The client's retry key becomes a server-owned event id.
    let event_id = format!("user:{}", hex(&Sha256::digest(client_event_id.as_bytes())));
    let actor = json!({"kind": "user", "id": ctx.identity.login});
    let (event, idempotent) = layer
        .store
        .append_room_event(
            &room_id,
            &event_id,
            "message.user",
            actor,
            json!({"text": text, "thread_id": thread_id}),
        )
        .await
        .map_err(|e| failure(e, SEND_ROOM, SEND_FAILED))?;
    // A retried message was answered (or is being) the first time: nothing more is started.
    if !idempotent {
        tokio::spawn(rooms::dispatch(layer.clone(), room, event.clone(), place));
    }
    Ok(json!({
        "event": event_json(&event, idempotent),
        "client_event_id": client_event_id,
        "accepted": true,
        "driver_started": true,
    }))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `groups.stop {room_id, cancel_id}` → `{cancelled}` : annule ce qui attend, interrompt les tours en
/// cours, et note `room.stop_requested` dans le journal (idempotent par `cancel_id`).
async fn stop(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", STOP_FAILED)?;
    let cancel_id = match p.get("cancel_id") {
        None | Some(Value::Null) => format!(
            "stop-{}",
            hex(&Sha256::digest(room_id.as_bytes()))[..16].to_owned()
        ),
        _ => id_param(&p, "cancel_id", STOP_FAILED)?,
    };
    layer
        .store
        .get_room(&room_id, false)
        .await
        .map_err(|e| failure(e, STOP_FAILED, STOP_FAILED))?;
    let event_id = format!(
        "room-stop:{}",
        &hex(&Sha256::digest(cancel_id.as_bytes()))[..32]
    );
    let (_, again) = layer
        .store
        .append_room_event(
            &room_id,
            &event_id,
            "room.stop_requested",
            json!({"kind": "gateway", "id": GATEWAY_ID}),
            json!({"cancel_id": cancel_id}),
        )
        .await
        .map_err(|e| failure(e, STOP_FAILED, STOP_FAILED))?;
    // The same `cancel_id` again was already acted on: nothing more is cancelled.
    let cancelled = if again {
        0
    } else {
        layer.rooms.request_stop(&layer, &room_id)
    };
    Ok(json!({"cancelled": cancelled}))
}

fn generation_param(p: &Map<String, Value>, code: i64) -> Result<u32, RpcError> {
    match p.get("execution_generation") {
        Some(Value::Number(n)) => n
            .as_u64()
            .filter(|g| (1..=u64::from(u32::MAX)).contains(g))
            .map(|g| g as u32)
            .ok_or_else(|| room_error(code, "execution_generation must be a positive integer")),
        _ => Err(room_error(
            code,
            "execution_generation must be a positive integer",
        )),
    }
}

/// Une tâche dont l'identité a changé depuis l'action : la raison que l'app lit (« rouvrez »).
fn stale() -> RpcError {
    RpcError {
        code: 4001,
        message: "stale_generation".into(),
        data: Some(json!({"reason": "stale_generation"})),
    }
}

/// `groups.approve {room_id, member_id, task_id, execution_generation, request_id, choice}` →
/// `{approved, result}` : répond à la carte d'approbation d'un membre (`once` ou `deny`).
async fn approve(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", APPROVE_FAILED)?;
    let member_id = id_param(&p, "member_id", APPROVE_FAILED)?;
    let task_id = id_param(&p, "task_id", APPROVE_FAILED)?;
    let request_id = id_param(&p, "request_id", APPROVE_FAILED)?;
    let generation = generation_param(&p, APPROVE_FAILED)?;
    let allow = match p.get("choice").and_then(Value::as_str) {
        Some("once") => true,
        Some("deny") => false,
        _ => return Err(room_error(APPROVE_FAILED, "choice must be once or deny")),
    };
    layer
        .store
        .get_room(&room_id, false)
        .await
        .map_err(|e| failure(e, APPROVE_FAILED, APPROVE_FAILED))?;
    match rooms::approve(
        &layer,
        &room_id,
        &member_id,
        &task_id,
        generation,
        &request_id,
        allow,
    ) {
        Ok(()) => Ok(json!({"approved": true, "result": {"resolved": true}})),
        Err(rooms::ApproveError::Stale) => Err(stale()),
        Err(rooms::ApproveError::NotPending) => Err(RpcError::new(
            APPROVE_FAILED,
            "this approval is no longer pending",
        )),
    }
}

/// `groups.retry {room_id, task_id, member_id?, execution_generation?}` → `{retried, task}` : rejoue un
/// tour que le serveur n'a pas fini, sous la génération suivante.
async fn retry(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", RETRY_FAILED)?;
    let task_id = id_param(&p, "task_id", RETRY_FAILED)?;
    let room = layer
        .store
        .get_room(&room_id, false)
        .await
        .map_err(|e| failure(e, RETRY_FAILED, RETRY_FAILED))?;
    let Some(item) = rooms::indeterminate(&layer, &room)
        .await
        .into_iter()
        .find(|i| i.task_id == task_id)
    else {
        // Already retried, finished or stopped: what the action named is gone.
        return Err(stale());
    };
    if let Some(Value::String(m)) = p.get("member_id") {
        if *m != item.member.member_id {
            return Err(stale());
        }
    }
    if p.get("execution_generation").is_some_and(|g| !g.is_null())
        && generation_param(&p, RETRY_FAILED)? != item.generation
    {
        return Err(stale());
    }
    rooms::retry(&layer, &room, &item)
        .await
        .map_err(|e| failure(e, RETRY_FAILED, RETRY_FAILED))?;
    let thread = item.user_event.payload["thread_id"].as_str().unwrap_or("");
    Ok(json!({"retried": true, "task": rooms::retry_receipt(&room_id, &item, thread)}))
}

/// `groups.continue {room_id, discussion_event_id}` → `{continued: true, event}` : une discussion
/// arrêtée à son plafond reçoit un budget de plus (au plus cinq fois). Refusée quand elle n'est pas
/// en pause : pas arrêtée au plafond, un `groups.stop` ou un message plus récent du même fil l'ayant
/// close depuis.
async fn continue_discussion(
    layer: Arc<SessionLayer>,
    _ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", CONTINUE_FAILED)?;
    let discussion_id = id_param(&p, "discussion_event_id", CONTINUE_FAILED)?;
    let room = layer
        .store
        .get_room(&room_id, false)
        .await
        .map_err(|e| failure(e, CONTINUE_FAILED, CONTINUE_ROOM))?;
    let refuse = |m: &str| RpcError::new(CONTINUE_ROOM, m);
    // The whole log of the room, to judge whether the discussion is paused.
    let mut events: Vec<RoomEvent> = Vec::new();
    let mut since = 0i64;
    for _ in 0..100 {
        let page = layer
            .store
            .read_room_events(&room_id, since, MAX_LOG_LIMIT, false)
            .await
            .map_err(|e| failure(e, CONTINUE_FAILED, CONTINUE_ROOM))?;
        let more = page.has_more;
        since = page.cursor;
        events.extend(page.events);
        if !more {
            break;
        }
    }
    let Some(user_event) = events
        .iter()
        .find(|e| e.event_id == discussion_id && e.kind == "message.user")
        .cloned()
    else {
        return Err(refuse("This discussion is not paused."));
    };
    let mut grants = 0u32;
    let mut bounded: Option<&RoomEvent> = None;
    for e in &events {
        if e.payload["discussion_event_id"] != discussion_id.as_str() {
            continue;
        }
        match e.kind.as_str() {
            "room.continued" => {
                grants += 1;
                bounded = None;
            }
            "room.activity" => {
                bounded = (e.payload["status"] == "bounded").then_some(e);
            }
            _ => {}
        }
    }
    let Some(bounded) = bounded else {
        return Err(refuse("This discussion is not paused."));
    };
    let thread_id = bounded.payload["thread_id"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    // A stop, or a newer message of the same thread after the discussion's own message, closes it.
    if events.iter().any(|e| {
        e.seq > user_event.seq
            && (e.kind == "room.stop_requested"
                || (e.kind == "message.user"
                    && e.event_id != discussion_id
                    && e.payload["thread_id"].as_str().unwrap_or("") == thread_id))
    }) {
        return Err(refuse("This discussion is not paused."));
    }
    let grant = grants + 1;
    if grant > MAX_DISCUSSION_CONTINUES {
        return Err(refuse("This discussion already used every Continue."));
    }
    let (event, again) = layer
        .store
        .append_room_event(
            &room_id,
            &format!("dcontinue:{discussion_id}:{grant}"),
            "room.continued",
            json!({"kind": "gateway", "id": GATEWAY_ID}),
            json!({"discussion_event_id": discussion_id, "thread_id": thread_id, "grant": grant}),
        )
        .await
        .map_err(|e| failure(e, CONTINUE_FAILED, CONTINUE_ROOM))?;
    if !again {
        let replies = rooms::discussion_replies(&layer, &room_id, &discussion_id).await;
        tokio::spawn(rooms::resume(
            layer.clone(),
            room,
            user_event,
            replies,
            grant,
        ));
    }
    Ok(json!({"continued": true, "event": event_json(&event, again)}))
}

/// `groups.discard`: like upstream's standalone server, which forwards it to the gateway that OWNS the
/// room and otherwise answers 4127 (code 5125 for the rest). It is not announced by `groups.capabilities`:
/// hermex then offers Retry alone for an unfinished turn.
async fn discard(_layer: Arc<SessionLayer>, _ctx: Ctx, _params: Value) -> Result<Value, RpcError> {
    Err(RpcError::new(
        4127,
        "Only the Neo gateway that owns this Group Chat can discard its work.",
    ))
}

/// `groups.rename {room_id, event_id, name}` → `{<salon>, event}`.
async fn rename(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", RENAME_ROOM)?;
    let event_id = id_param(&p, "event_id", RENAME_ROOM)?;
    let name = name_param(&p, RENAME_ROOM)?;
    let (room, event, idempotent) = layer
        .store
        .rename_room(&room_id, &event_id, &name)
        .await
        .map_err(|e| failure(e, RENAME_ROOM, RENAME_FAILED))?;
    let mut v = room_json(&room, idempotent);
    v["event"] = event_json(&event, idempotent);
    Ok(v)
}

/// `groups.log {room_id, since_seq?, limit?, include_disbanded?}` → une page du journal.
async fn log(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", LOG_ROOM)?;
    let since = int_param(&p, "since_seq", 0, 0, i64::MAX, LOG_ROOM)?;
    let limit = int_param(&p, "limit", 100, 1, i64::from(MAX_LOG_LIMIT), LOG_ROOM)?;
    let page = layer
        .store
        .read_room_events(&room_id, since, limit as u32, flag(&p, "include_disbanded"))
        .await
        .map_err(|e| failure(e, LOG_ROOM, LOG_FAILED))?;
    Ok(page_json(&page))
}

/// `groups.disband {room_id}` → `{tombstone}` : l'id du salon est réservé pour toujours.
async fn disband(layer: Arc<SessionLayer>, _ctx: Ctx, params: Value) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let room_id = id_param(&p, "room_id", DISBAND_ROOM)?;
    // What the room still does stops with it.
    layer.rooms.request_stop(&layer, &room_id);
    let room = layer.store.get_room(&room_id, true).await.ok();
    let t = layer
        .store
        .disband_room(&room_id)
        .await
        .map_err(|e| failure(e, DISBAND_ROOM, DISBAND_FAILED))?;
    // Its members' hidden sessions go with it (once their last turn has ended).
    if let (Some(room), false) = (room, t.idempotent) {
        tokio::spawn(rooms::cleanup_sessions(layer.clone(), room));
    }
    Ok(json!({"tombstone": tombstone_json(&t)}))
}
