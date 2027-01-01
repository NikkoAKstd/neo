//! RPC `projects.tree|create|update|delete|project_sessions` and
//! `session.workspace.move` : ce que la liste de chats et les pages de projet de
//! hermes-conduit appellent (`HermesClient.swift`, `MessageNormalizer.normalizeProjects`).
//!
//! Un projet est un nom et des dossiers de l'hôte, propres à un profil (son propriétaire). Une session
//! appartient au projet dont un dossier contient son `cwd` ; les autres sessions vont dans « Home »
//! (`isNoProject`).
//!
//! Partage (`projects.share`) : le propriétaire partage un projet avec des profils nommés ou avec tous
//! (`["*"]`). Ils le VOIENT (`projects.tree`, `projects.project_sessions`, marqué `shared: true` et
//! `read_only: true`) et y rangent leurs propres sessions ; seul le propriétaire le modifie, le partage
//! ou le supprime. Les sessions ne sont pas partagées, et le partage ne donne aucun accès aux dossiers
//! de l'hôte : `tools.roots` et les droits du profil décident toujours. Il ne donne pas non plus accès au
//! workspace partagé du projet : ce droit est une invitation explicite (`workspaces.shared.invite`, `ro`
//! ou `rw`), jamais déduite du partage (migration 77 a converti les anciens accès déduits en invitations).
//!
//! Écarts assumés : pas de projets « auto » (dépôts découverts) ; au plus [`SESSION_SCAN`] sessions
//! récentes du profil sont réparties entre les projets ; le dossier d'un projet n'est pas vérifié sur
//! le disque (chemin absolu, sans `..`).

use std::collections::HashMap;
use std::sync::Arc;

use neo_protocol::RpcError;
use neo_store::{
    folder_contains, ArchivedFilter, NewProject, Project, ProjectPatch, SessionId, SessionOrder,
    SessionQuery, SessionSummary, SourceFilter, StoreError,
};
use serde_json::{json, Map, Value};

use super::events::emit_global;
use super::{invalid_params, opt_string, params_object, store_error, SessionLayer};
use crate::ws::Ctx;

/// Sessions du profil lues pour les répartir entre les projets.
const SESSION_SCAN: u32 = 500;
const DEFAULT_PREVIEW: u32 = 3;
const MAX_PREVIEW: u32 = 50;
/// Identifiant du projet « sans projet ».
const HOME_ID: &str = "home";
const NOT_FOUND: i64 = 4084;

use crate::clock::ms_to_secs as secs;

fn project_error(e: StoreError) -> RpcError {
    match e {
        StoreError::NotFound(_) => RpcError::new(NOT_FOUND, "project not found"),
        StoreError::InvalidContent(m) => RpcError::new(neo_protocol::codes::INVALID_PARAMS, m),
        other => store_error(other),
    }
}

fn session_row(s: &SessionSummary) -> Value {
    json!({
        "id": s.id.0,
        "title": s.title.clone().unwrap_or_default(),
        "preview": s.preview,
        "started_at": secs(s.created_at),
        "last_active": secs(s.updated_at),
        "message_count": s.message_count,
        "source": s.source,
        "profile": s.profile,
        "cwd": s.cwd,
    })
}

fn profile_of(layer: &SessionLayer, p: &Map<String, Value>) -> Result<String, RpcError> {
    Ok(layer
        .choose_profile(opt_string(p, "profile")?.as_deref())?
        .name)
}

/// Sessions récentes du profil (sans les exécutions cron), la plus récente d'abord.
async fn recent_sessions(
    layer: &SessionLayer,
    profile: &str,
) -> Result<Vec<SessionSummary>, RpcError> {
    Ok(layer
        .store
        .session_page_for_profile(
            SessionQuery {
                limit: SESSION_SCAN,
                offset: 0,
                min_messages: 0,
                archived: ArchivedFilter::Exclude,
                order: SessionOrder::Recent,
            },
            &SourceFilter {
                include: vec![],
                exclude: vec!["cron".into()],
                owner: None,
            },
            Some(profile),
        )
        .await
        .map_err(store_error)?
        .rows)
}

/// The shared workspace each of the profile's sessions works in (`session_workspace`).
type Workspaces = HashMap<String, String>;

fn holds_folder_of(project: &Project, s: &SessionSummary) -> bool {
    s.cwd
        .as_deref()
        .is_some_and(|cwd| project.folders.iter().any(|f| folder_contains(f, cwd)))
}

/// Does `s` belong to `project`? By its folder. A *managed* project (a workspace and no host folder) has
/// no folder to match: it owns the sessions that work in its workspace, unless a project holds their
/// folder, and only the first managed project of that workspace does (a session is never listed twice).
fn belongs(project: &Project, projects: &[Project], s: &SessionSummary, ws: &Workspaces) -> bool {
    if holds_folder_of(project, s) {
        return true;
    }
    if !project.is_managed() || projects.iter().any(|p| holds_folder_of(p, s)) {
        return false;
    }
    ws.get(&s.id.0).is_some()
        && ws.get(&s.id.0) == project.workspace.as_ref()
        && projects
            .iter()
            .find(|p| p.is_managed() && p.workspace == project.workspace)
            .is_some_and(|first| first.id == project.id)
}

fn in_project<'a>(
    project: &Project,
    projects: &[Project],
    sessions: &'a [SessionSummary],
    ws: &Workspaces,
) -> Vec<&'a SessionSummary> {
    sessions
        .iter()
        .filter(|s| belongs(project, projects, s, ws))
        .collect()
}

fn unassigned<'a>(
    projects: &[Project],
    sessions: &'a [SessionSummary],
    ws: &Workspaces,
) -> Vec<&'a SessionSummary> {
    sessions
        .iter()
        .filter(|s| !projects.iter().any(|p| belongs(p, projects, s, ws)))
        .collect()
}

/// Le projet tel que `viewer` le voit : un projet partagé porte son propriétaire et reste en lecture seule ;
/// seul le propriétaire voit avec qui il est partagé.
fn base(project: &Project, viewer: &str) -> Map<String, Value> {
    let shared = project.profile != viewer;
    let Value::Object(m) = json!({
        "id": project.id,
        "name": project.name,
        "label": project.name,
        "path": project.primary_path,
        "primary_path": project.primary_path,
        "icon": project.icon,
        "color": project.color,
        "isNoProject": false,
        "isAuto": false,
        "folders": project.folders.iter().map(|p| json!({"path": p})).collect::<Vec<_>>(),
        "repos": project.folders.iter().map(|p| json!({"path": p, "label": p})).collect::<Vec<_>>(),
        "owner_profile": project.profile,
        "workspace": project.workspace,
        "shared": shared,
        "read_only": shared,
    }) else {
        unreachable!()
    };
    let mut m = m;
    if !shared {
        m.insert("shared_with".into(), json!(project.shared_with));
    }
    m
}

fn summary(project: &Project, sessions: &[&SessionSummary], preview: usize, viewer: &str) -> Value {
    let mut m = base(project, viewer);
    m.insert("session_count".into(), json!(sessions.len()));
    m.insert(
        "preview_sessions".into(),
        Value::Array(
            sessions
                .iter()
                .take(preview)
                .map(|s| session_row(s))
                .collect(),
        ),
    );
    Value::Object(m)
}

fn home(sessions: &[&SessionSummary], preview: usize) -> Value {
    json!({
        "id": HOME_ID,
        "name": "Home",
        "label": "Home",
        "path": null,
        "isNoProject": true,
        "isAuto": false,
        "folders": [],
        "repos": [],
        "session_count": sessions.len(),
        "preview_sessions": sessions.iter().take(preview).map(|s| session_row(s)).collect::<Vec<_>>(),
    })
}

/// `projects.tree {preview_limit?, profile?}` → `{projects: [...]}`, « Home » en dernier.
pub(super) async fn tree(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = profile_of(&layer, &p)?;
    let closed = match layer.governance.get() {
        Some(g) => g.closed_agents(&ctx.identity.login).await,
        None => Vec::new(),
    };
    let preview = match p.get("preview_limit") {
        None | Some(Value::Null) => DEFAULT_PREVIEW,
        Some(v) => v
            .as_u64()
            .map(|n| n.min(u64::from(MAX_PREVIEW)) as u32)
            .ok_or_else(|| invalid_params("invalid preview_limit"))?,
    } as usize;
    let mut projects = layer
        .store
        .list_projects_visible(&profile)
        .await
        .map_err(project_error)?;
    projects.retain(|p| !closed.contains(&p.profile));
    let sessions = recent_sessions(&layer, &profile).await?;
    let ws = layer
        .store
        .session_workspaces_of(&profile)
        .await
        .map_err(store_error)?;
    // `check_folders` (our own screens, absent from the recorded contract): where each folder really
    // is for the tools, `@root/rel` or null. A folder under no declared root is only a label: its
    // sessions work in their own workspace, and the project page says so.
    let check = p.get("check_folders") == Some(&Value::Bool(true));
    if check {
        if let Some(c) = &layer.tools {
            layer.roots.refresh_if_stale(c).await;
        }
    }
    let mut out: Vec<Value> = projects
        .iter()
        .map(|pr| {
            let mut v = summary(
                pr,
                &in_project(pr, &projects, &sessions, &ws),
                preview,
                &profile,
            );
            if check {
                v["folder_roots"] = pr
                    .folders
                    .iter()
                    .map(|f| (f.clone(), json!(layer.roots.designate(f))))
                    .collect::<Map<String, Value>>()
                    .into();
            }
            v
        })
        .collect();
    out.push(home(&unassigned(&projects, &sessions, &ws), preview));
    Ok(json!({ "projects": out }))
}

/// Une voie par dossier réel (`cwd`) des sessions : `{id, label, path, sessions}`.
fn groups(sessions: &[&SessionSummary]) -> Vec<Value> {
    let mut order: Vec<String> = Vec::new();
    for s in sessions {
        let cwd = s.cwd.clone().unwrap_or_default();
        if !order.contains(&cwd) {
            order.push(cwd);
        }
    }
    order
        .into_iter()
        .map(|cwd| {
            let rows: Vec<Value> = sessions
                .iter()
                .filter(|s| s.cwd.clone().unwrap_or_default() == cwd)
                .map(|s| session_row(s))
                .collect();
            json!({
                "id": if cwd.is_empty() { "sessions".to_string() } else { cwd.clone() },
                "label": if cwd.is_empty() { "Sessions".to_string() } else { cwd.clone() },
                "path": if cwd.is_empty() { Value::Null } else { json!(cwd) },
                "sessions": rows,
            })
        })
        .collect()
}

/// `projects.project_sessions {project_id, profile?}` → `{project: {..., repos: [{groups}]}}`.
pub(super) async fn project_sessions(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = profile_of(&layer, &p)?;
    let id = opt_string(&p, "project_id")?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid_params("project_id is required"))?;
    let mut projects = layer
        .store
        .list_projects_visible(&profile)
        .await
        .map_err(project_error)?;
    if let Some(g) = layer.governance.get() {
        let closed = g.closed_agents(&ctx.identity.login).await;
        projects.retain(|p| !closed.contains(&p.profile));
    }
    let sessions = recent_sessions(&layer, &profile).await?;
    let ws = layer
        .store
        .session_workspaces_of(&profile)
        .await
        .map_err(store_error)?;
    if id == HOME_ID {
        let rows = unassigned(&projects, &sessions, &ws);
        return Ok(json!({"project": {
            "id": HOME_ID, "name": "Home", "label": "Home", "isNoProject": true,
            "repos": [{"label": "Home", "groups": groups(&rows)}],
        }}));
    }
    let project = projects
        .iter()
        .find(|pr| pr.id == id)
        .ok_or_else(|| RpcError::new(NOT_FOUND, "project not found"))?;
    let mut m = base(project, &profile);
    let repos: Vec<Value> = if project.is_managed() {
        // No host folder: one lane, the sessions working in the project's workspace.
        let rows = in_project(project, &projects, &sessions, &ws);
        vec![json!({"path": null, "label": project.workspace, "groups": groups(&rows)})]
    } else {
        project
            .folders
            .iter()
            .map(|folder| {
                let rows: Vec<&SessionSummary> = sessions
                    .iter()
                    .filter(|s| s.cwd.as_deref().is_some_and(|c| folder_contains(folder, c)))
                    .collect();
                json!({"path": folder, "label": folder, "groups": groups(&rows)})
            })
            .collect()
    };
    m.insert("repos".into(), Value::Array(repos));
    Ok(json!({ "project": Value::Object(m) }))
}

fn string_list(p: &Map<String, Value>, key: &'static str) -> Result<Option<Vec<String>>, RpcError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(a)) => a
            .iter()
            .map(|v| match v {
                Value::String(s) => Ok(s.clone()),
                _ => Err(invalid_params("invalid parameter type")),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(invalid_params("invalid parameter type")),
    }
}

/// A workspace attached to a project must exist and be the project owner's own (its files are routed to the
/// owner's daemon; who else works in them is decided by explicit invitations only).
async fn check_workspace(layer: &SessionLayer, profile: &str, w: &str) -> Result<(), RpcError> {
    let ok = matches!(
        layer.store.get_shared(w.trim()).await,
        Ok(Some(s)) if s.owner == profile
    );
    if ok {
        Ok(())
    } else {
        Err(invalid_params(
            "workspace must be a shared workspace owned by the project's profile",
        ))
    }
}

/// `projects.create {name, folders, primary_path, color?, icon?, workspace?, use, profile?}` → `{project}`.
/// `workspace` (an existing shared workspace of the profile) with no `folders` makes a *managed* project: no
/// host folder, its files and sessions live in that workspace.
pub(super) async fn create(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = profile_of(&layer, &p)?;
    let workspace = opt_string(&p, "workspace")?.filter(|w| !w.trim().is_empty());
    if let Some(w) = &workspace {
        check_workspace(&layer, &profile, w).await?;
    }
    let mut project = layer
        .store
        .create_project(
            &profile,
            NewProject {
                name: opt_string(&p, "name")?.unwrap_or_default(),
                folders: string_list(&p, "folders")?.unwrap_or_default(),
                primary_path: opt_string(&p, "primary_path")?,
                icon: opt_string(&p, "icon")?,
                color: opt_string(&p, "color")?,
            },
        )
        .await
        .map_err(project_error)?;
    if let Some(w) = workspace {
        project = layer
            .store
            .update_project(
                &profile,
                &project.id,
                ProjectPatch {
                    workspace: Some(w.trim().to_owned()),
                    ..ProjectPatch::default()
                },
            )
            .await
            .map_err(project_error)?;
    }
    emit_global(&ctx, "projects.changed");
    // A new project has no session yet.
    Ok(json!({ "project": summary(&project, &[], DEFAULT_PREVIEW as usize, &profile) }))
}

/// A project `profile` only SEES (shared with it) cannot be changed by it: a clear refusal instead of
/// the 404 that hides a project of another profile that was never shared.
async fn owner_only(layer: &SessionLayer, profile: &str, id: &str) -> Result<(), RpcError> {
    match layer.store.get_project_visible(profile, id).await {
        Ok(p) if p.profile != profile => Err(RpcError::new(
            neo_protocol::codes::INVALID_PARAMS,
            format!(
                "this project is shared by the profile `{}`: only that profile can change, share or delete it",
                p.profile
            ),
        )),
        // Own project, or not visible at all (the store answers `project not found`).
        _ => Ok(()),
    }
}

/// `projects.share {id, profiles, profile?}` → `{project}`: shares the project with these profiles
/// (`["*"]`: every profile; `[]`: stops sharing). Only its owner may; each name must be an existing
/// profile. Replaces the whole list.
pub(super) async fn share(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = profile_of(&layer, &p)?;
    let id = opt_string(&p, "id")?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid_params("id is required"))?;
    let with = string_list(&p, "profiles")?
        .ok_or_else(|| invalid_params("profiles is required (a list; [] stops sharing)"))?;
    owner_only(&layer, &profile, &id).await?;
    for name in with.iter().filter(|n| n.trim() != neo_store::SHARE_ALL) {
        let canon = neo_store::profile::canonical_profile_name(name).map_err(|_| {
            RpcError::new(
                neo_protocol::codes::INVALID_PARAMS,
                format!("{:?} is not a profile name", name.trim()),
            )
        })?;
        if !layer.profiles.exists(&canon) {
            return Err(RpcError::new(
                neo_protocol::codes::INVALID_PARAMS,
                format!("the profile `{canon}` does not exist"),
            ));
        }
    }
    let project = layer
        .store
        .set_project_shares(&profile, &id, with)
        .await
        .map_err(project_error)?;
    emit_global(&ctx, "projects.changed");
    Ok(json!({ "project": Value::Object(base(&project, &profile)) }))
}

/// `projects.update {id, name?, icon?, color?, primary_path?, folders?, workspace?, profile?}` → `{project}`.
/// `workspace`: shared workspace name to attach. Empty string or null clears it.
pub(super) async fn update(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = profile_of(&layer, &p)?;
    let id = opt_string(&p, "id")?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid_params("id is required"))?;
    owner_only(&layer, &profile, &id).await?;
    if let Some(w) = opt_string(&p, "workspace")?.filter(|w| !w.trim().is_empty()) {
        check_workspace(&layer, &profile, &w).await?;
    } else if opt_string(&p, "workspace")?.is_some() && string_list(&p, "folders")?.is_none() {
        // Detaching: a managed project (no host folder) IS its workspace, so it cannot be detached.
        let current = layer
            .store
            .get_project(&profile, &id)
            .await
            .map_err(project_error)?;
        if current.is_managed() {
            return Err(invalid_params(
                "a project without a host folder cannot be detached from its workspace: delete the project instead",
            ));
        }
    }
    let project = layer
        .store
        .update_project(
            &profile,
            &id,
            ProjectPatch {
                name: opt_string(&p, "name")?,
                icon: opt_string(&p, "icon")?,
                color: opt_string(&p, "color")?,
                primary_path: opt_string(&p, "primary_path")?,
                folders: string_list(&p, "folders")?,
                workspace: opt_string(&p, "workspace")?,
            },
        )
        .await
        .map_err(project_error)?;
    emit_global(&ctx, "projects.changed");
    Ok(json!({ "project": Value::Object(base(&project, &profile)) }))
}

/// `projects.delete {id, profile?}` → `{ok: true}`. Sessions and files stay.
pub(super) async fn delete(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let p = params_object(&params)?;
    let profile = profile_of(&layer, &p)?;
    let id = opt_string(&p, "id")?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid_params("id is required"))?;
    owner_only(&layer, &profile, &id).await?;
    layer
        .store
        .delete_project(&profile, &id)
        .await
        .map_err(project_error)?;
    emit_global(&ctx, "projects.changed");
    Ok(json!({ "ok": true }))
}

/// `session.workspace.move {session_key, cwd}` → `{cwd}` : range la session dans `cwd`, donc dans
/// le projet qui contient ce dossier. Accepté aussi pendant un tour.
pub(super) async fn workspace_move(
    layer: Arc<SessionLayer>,
    ctx: Ctx,
    params: Value,
) -> Result<Value, RpcError> {
    let mut p = params_object(&params)?;
    let cwd = opt_string(&p, "cwd")?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid_params("cwd is required"))?;
    if let Some(key) = p.get("session_key").cloned() {
        p.entry("session_id").or_insert(key);
    }
    let s = layer.resolve(&p).await?;
    let stored = SessionId(s.stored_id);
    layer
        .store
        .set_session_cwd(&stored, Some(&cwd))
        .await
        .map_err(project_error)?;
    let moved = layer
        .store
        .get_session(&stored)
        .await
        .map_err(store_error)?
        .cwd
        .unwrap_or(cwd);
    layer.roots.set_cwd(&stored.0, Some(&moved));
    emit_global(&ctx, "sessions.changed");
    emit_global(&ctx, "projects.changed");
    Ok(json!({ "cwd": moved }))
}
