//! Outils d'agent `kanban_*` : les workers et l'orchestrateur manipulent le tableau (liste d'upstream,
//! `tools/kanban_tools_schemas.py`).
//!
//! Deux publics, par les outils que la session reçoit à sa création :
//! - un worker (session ouverte par la boucle, voir [`worker_tool_names`]) : `kanban_show`,
//!   `kanban_complete`, `kanban_block`, `kanban_schedule`, `kanban_request_review`, `kanban_heartbeat`,
//!   `kanban_comment`, `kanban_create`, `kanban_link`, `kanban_attachments`. Il ne modifie QUE sa
//!   tâche (celle dont il est `worker_session`, retrouvée par l'id de session : pas de variable
//!   d'environnement) ; ses cartes créées portent `created_by = worker:<id>` et lui seul les relie ;
//! - l'orchestrateur (sessions ordinaires du profil `orchestrator_profile`, SEULEMENT s'il est réglé
//!   explicitement, voir [`ORCHESTRATOR_TOOLS`]) : `kanban_list`, `kanban_show`, `kanban_create`,
//!   `kanban_comment`, `kanban_link`, `kanban_unblock`, avec un `task_id` explicite.
//!
//! Un worker dont la tâche lui a été reprise (reclaim, changement de statut) est refusé : son run n'est
//! plus courant. Les outils ne reçoivent jamais de chemin : ni `workspace_path`, ni `kanban_attach`
//! (fichier de l'hôte) ni `kanban_attach_url` (écarts assumés), ni `kanban_request_changes` (pas de voie
//! `review` dispatchée). Les enfants (`delegate_task`) n'y ont pas accès (`forbidden_for_child`).

use std::path::PathBuf;
use std::sync::Arc;

use crate::agent_tools::AgentLink;
use crate::task_owner::Asker;
use neo_core::{ApprovalSpec, Tool, ToolCtx, ToolOutput};
use neo_store::{KanbanTask, NewKanbanTask, StatusChange, Store, StoreError};
use serde_json::{json, Value};

use super::KanbanHub;
use crate::methods::SessionLayer;

pub const WORKER_TOOLS: [&str; 13] = [
    "kanban_show",
    "kanban_complete",
    "kanban_block",
    "kanban_schedule",
    "kanban_request_review",
    "kanban_heartbeat",
    "kanban_comment",
    "kanban_create",
    "kanban_link",
    "kanban_attachments",
    "kanban_request_changes",
    "kanban_attach",
    "kanban_attach_url",
];
pub const ORCHESTRATOR_TOOLS: [&str; 6] = [
    "kanban_list",
    "kanban_show",
    "kanban_create",
    "kanban_comment",
    "kanban_link",
    "kanban_unblock",
];
/// Every tool this module registers.
pub const ALL_TOOLS: [&str; 15] = [
    "kanban_show",
    "kanban_list",
    "kanban_complete",
    "kanban_block",
    "kanban_schedule",
    "kanban_request_review",
    "kanban_heartbeat",
    "kanban_comment",
    "kanban_create",
    "kanban_unblock",
    "kanban_link",
    "kanban_attachments",
    "kanban_request_changes",
    "kanban_attach",
    "kanban_attach_url",
];
const MAX_TEXT: usize = 8 * 1024;
const MAX_LIST: i64 = 200;
const MAX_INLINE_ATTACHMENT: usize = 64 * 1024;

/// Names of the worker tools that this process registered.
pub fn worker_tool_names(layer: &Arc<SessionLayer>) -> Vec<String> {
    WORKER_TOOLS
        .iter()
        .filter(|n| layer.tool_registered(n))
        .map(|n| (*n).to_owned())
        .collect()
}

/// Names of the orchestrator tools that this process registered.
pub fn orchestrator_tool_names(layer: &SessionLayer) -> Vec<String> {
    ORCHESTRATOR_TOOLS
        .iter()
        .filter(|n| layer.tool_registered(n))
        .map(|n| (*n).to_owned())
        .collect()
}

pub struct KanbanTool {
    name: &'static str,
    store: Store,
    hub: Arc<KanbanHub>,
    data_dir: PathBuf,
    /// `web.policy` (judged on the host and at every redirect of `kanban_attach_url`).
    site: Option<Arc<neo_core::site_policy::SitePolicy>>,
    /// `kanban.attachment_max_bytes`.
    attachment_max: u64,
    /// Who asks (the person behind the calling session).
    link: Arc<AgentLink>,
}

/// The tools to register.
pub fn tools(
    store: &Store,
    hub: &Arc<KanbanHub>,
    data_dir: PathBuf,
    site: Option<Arc<neo_core::site_policy::SitePolicy>>,
    attachment_max: u64,
    link: &Arc<AgentLink>,
) -> Vec<Box<dyn Tool>> {
    ALL_TOOLS
        .iter()
        .map(|n| {
            Box::new(KanbanTool {
                name: n,
                store: store.clone(),
                hub: hub.clone(),
                data_dir: data_dir.clone(),
                site: site.clone(),
                attachment_max,
                link: link.clone(),
            }) as Box<dyn Tool>
        })
        .collect()
}

fn prop(t: &str, d: &str) -> Value {
    json!({"type": t, "description": d})
}

fn s(a: &Value, k: &str) -> Option<String> {
    a.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn cut(v: &str, n: usize) -> String {
    v.chars().take(n).collect()
}

fn ok(v: Value) -> Result<ToolOutput, String> {
    Ok(ToolOutput {
        content: v.to_string(),
        truncated: false,
    })
}

fn serr(e: StoreError) -> String {
    match e {
        StoreError::NotFound(m) => format!("{m} not found"),
        StoreError::Conflict(m) | StoreError::InvalidContent(m) => m,
        _ => "the board could not be read or written".to_owned(),
    }
}

fn row(t: &KanbanTask) -> Value {
    json!({
        "id": t.id, "title": t.title, "status": t.status, "assignee": t.assignee, "priority": t.priority,
        "tenant": t.tenant, "parents": t.parents, "children": t.children, "comments": t.comment_count,
        "latest_summary": t.latest_summary, "block_reason": t.block_reason,
    })
}

/// Who calls: the worker of `task`, or a session that is not a worker.
struct Caller {
    task: Option<KanbanTask>,
}

/// Without what only its results say, for someone who may not read them.
fn blank(asker: &Asker, mut t: KanbanTask) -> KanbanTask {
    if !asker.may_read_results(t.owner.as_deref(), &t.results) {
        t.result = None;
        t.latest_summary = None;
        t.block_reason = None;
        t.last_failure_error = None;
    }
    t
}

impl KanbanTool {
    async fn caller(&self, ctx: &ToolCtx) -> Result<Caller, String> {
        Ok(Caller {
            task: self
                .store
                .kanban_task_of_session(&ctx.session_id)
                .await
                .map_err(serr)?,
        })
    }

    /// The task a mutation targets: the worker's own (an explicit other id is refused), or the explicit
    /// `task_id` of a non-worker.
    fn target(&self, c: &Caller, a: &Value) -> Result<String, String> {
        match (&c.task, s(a, "task_id")) {
            (Some(own), None) => Ok(own.id.clone()),
            (Some(own), Some(id)) if id == own.id => Ok(id),
            (Some(_), Some(_)) => Err("a worker may only act on its own task".into()),
            (None, Some(id)) => Ok(id),
            (None, None) => Err("task_id is required (use kanban_list to find ids)".into()),
        }
    }

    /// The worker's task and live run, for the tools that end or beat the run.
    async fn own_run(&self, c: &Caller, a: &Value) -> Result<(KanbanTask, i64), String> {
        let own = c
            .task
            .clone()
            .ok_or("this tool is only for the worker of a task")?;
        self.target(c, a)?;
        let run = self
            .store
            .kanban_current_run(&own.id)
            .await
            .map_err(serr)?
            .ok_or("this task is no longer yours")?;
        Ok((own, run.id))
    }

    async fn end(
        &self,
        own: &KanbanTask,
        run: i64,
        to: &str,
        ch: StatusChange,
        meta: Option<Value>,
    ) -> Result<ToolOutput, String> {
        if let Some(m) = meta.filter(|m| !m.is_null()) {
            self.store
                .kanban_set_run_metadata(run, m)
                .await
                .map_err(serr)?;
        }
        match self
            .store
            .kanban_end_run_as(&own.id, run, to, ch)
            .await
            .map_err(serr)?
        {
            Some(t) => {
                self.hub.nudge();
                ok(json!({"ok": true, "task_id": t.id, "status": t.status}))
            }
            None => Err("this task is no longer yours".into()),
        }
    }

    /// Stores `data` as an attachment of `task` (same naming, caps and layout as the REST upload).
    async fn store_attachment(
        &self,
        task: &str,
        filename: &str,
        data: Vec<u8>,
        content_type: Option<&str>,
        by: &str,
    ) -> Result<ToolOutput, String> {
        use super::attachments as att;
        let max = self.attachment_max as usize;
        if data.len() > max {
            return Err(format!("the file is larger than {max} bytes"));
        }
        let existing = self.store.kanban_attachments(task).await.map_err(serr)?;
        if existing.len() >= att::MAX_PER_TASK {
            return Err("too many attachments on this task".into());
        }
        let display = att::safe_name(filename).ok_or("invalid attachment filename")?;
        let taken: Vec<String> = existing.iter().map(|a| a.filename.clone()).collect();
        let display = att::unique_name(&display, &taken);
        let stored = att::stored_name(&display).ok_or("invalid attachment filename")?;
        let dir = att::task_dir(&self.data_dir, task).ok_or("invalid task id")?;
        let (d2, n2, bytes) = (dir.clone(), stored.clone(), data.clone());
        tokio::task::spawn_blocking(move || att::write_file(&d2, &n2, &bytes))
            .await
            .map_err(|_| "failed to store the attachment".to_owned())?
            .map_err(|_| "failed to store the attachment".to_owned())?;
        let ctype = content_type.map(str::trim).filter(|c| {
            !c.is_empty() && c.len() <= 100 && c.chars().all(|ch| ch.is_ascii_graphic())
        });
        match self
            .store
            .kanban_add_attachment(task, &display, &stored, ctype, data.len() as i64, by)
            .await
        {
            Ok(a) => ok(
                json!({"ok": true, "task_id": task, "attachment_id": a.id, "filename": a.filename, "size": data.len()}),
            ),
            Err(e) => {
                att::remove_file(&dir, &stored);
                Err(serr(e))
            }
        }
    }

    /// Who is behind this call (see [`crate::task_owner`]).
    async fn asker(&self, session: &str) -> Asker {
        match self.link.layer() {
            Some(layer) => Asker::of(&layer, session).await,
            None => Asker::nobody(),
        }
    }

    async fn run_tool(&self, ctx: ToolCtx, a: Value) -> Result<ToolOutput, String> {
        let c = self.caller(&ctx).await?;
        let asker = self.asker(&ctx.session_id).await;
        if let (Some(login), Some(layer)) = (asker.login.as_deref(), self.link.layer()) {
            if let Some(g) = layer.governance.get() {
                if !g.may_use_kanban(login).await {
                    return Err(crate::governance::KANBAN_CLOSED.into());
                }
            }
        }
        let st = &self.store;
        let author = || {
            c.task.as_ref().map_or("orchestrator".to_owned(), |t| {
                format!("worker:{}", t.assignee.as_deref().unwrap_or("agent"))
            })
        };
        match self.name {
            "kanban_show" => {
                let id = self.target(&c, &a)?;
                let mut d = st.kanban_detail(&id).await.map_err(serr)?;
                if !asker.may_read_results(d.task.owner.as_deref(), &d.task.results) {
                    d.task = blank(&asker, d.task);
                    d.runs.clear();
                    d.comments.retain(|c| !c.author.starts_with("worker:"));
                }
                let mut handoffs = Vec::new();
                for p in &d.parents {
                    let t = blank(&asker, st.kanban_get_task(p).await.map_err(serr)?);
                    if t.status == "done" {
                        handoffs.push(json!({"id": t.id, "title": t.title, "result": t.result.as_deref().map(|r| cut(r, 4000)), "summary": t.latest_summary}));
                    }
                }
                ok(json!({
                    "task": {"id": d.task.id, "title": d.task.title, "body": d.task.body.as_deref().map(|b| cut(b, 16 * 1024)),
                             "status": d.task.status, "assignee": d.task.assignee, "priority": d.task.priority,
                             "tenant": d.task.tenant, "block_reason": d.task.block_reason, "result": d.task.result.as_deref().map(|r| cut(r, 4000))},
                    "parents": d.parents, "children": d.children, "parent_handoffs": handoffs,
                    "comments": d.comments.iter().rev().take(30).rev().map(|c| json!({"author": c.author, "body": cut(&c.body, 2000), "created_at": c.created_at})).collect::<Vec<_>>(),
                    "runs": d.runs.iter().rev().take(10).rev().map(|r| json!({"id": r.id, "profile": r.profile, "status": r.status, "outcome": r.outcome, "summary": r.summary, "error": r.error})).collect::<Vec<_>>(),
                }))
            }
            "kanban_list" => {
                if c.task.is_some() {
                    return Err("kanban_list is for the orchestrator, not for task workers".into());
                }
                let board = match s(&a, "board") {
                    Some(b) => b,
                    None => st.kanban_boards(false).await.map_err(serr)?.1,
                };
                let limit = a
                    .get("limit")
                    .and_then(Value::as_i64)
                    .unwrap_or(50)
                    .clamp(1, MAX_LIST) as usize;
                let archived = a
                    .get("include_archived")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let all = st
                    .kanban_list_tasks(&board, archived, s(&a, "tenant").as_deref())
                    .await
                    .map_err(serr)?;
                let (assignee, status) = (s(&a, "assignee"), s(&a, "status"));
                let rows: Vec<&KanbanTask> = all
                    .iter()
                    .filter(|t| {
                        assignee
                            .as_deref()
                            .is_none_or(|x| t.assignee.as_deref() == Some(x))
                    })
                    .filter(|t| status.as_deref().is_none_or(|x| t.status == x))
                    .collect();
                let truncated = rows.len() > limit;
                ok(
                    json!({"board": board, "tasks": rows.iter().take(limit).map(|t| row(&blank(&asker, (*t).clone()))).collect::<Vec<_>>(), "count": rows.len().min(limit), "truncated": truncated}),
                )
            }
            "kanban_complete" => {
                let (own, run) = self.own_run(&c, &a).await?;
                let (summary, result) = (
                    s(&a, "summary").map(|v| cut(&v, MAX_TEXT)),
                    s(&a, "result").map(|v| cut(&v, 60_000)),
                );
                if summary.is_none() && result.is_none() {
                    return Err("at least one of summary or result is required".into());
                }
                for id in a
                    .get("created_cards")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    let t = st
                        .kanban_get_task(id)
                        .await
                        .map_err(|_| format!("created_cards: {id} does not exist"))?;
                    if t.created_by.as_deref() != Some(&format!("worker:{}", own.id)) {
                        return Err(format!(
                            "created_cards: {id} was not created by this worker"
                        ));
                    }
                }
                self.end(
                    &own,
                    run,
                    "done",
                    StatusChange {
                        result: result.or_else(|| summary.clone()),
                        summary,
                        ..Default::default()
                    },
                    a.get("metadata").cloned(),
                )
                .await
            }
            "kanban_block" => {
                let (own, run) = self.own_run(&c, &a).await?;
                let reason = s(&a, "reason").ok_or("reason is required")?;
                let waiting = a.get("kind").and_then(Value::as_str) == Some("dependency");
                let open = !st
                    .kanban_diag_input(&own.id)
                    .await
                    .map_err(serr)?
                    .open_parents
                    .is_empty();
                let to = if waiting && open { "todo" } else { "blocked" };
                self.end(
                    &own,
                    run,
                    to,
                    StatusChange {
                        reason: Some(cut(&reason, MAX_TEXT)),
                        ..Default::default()
                    },
                    None,
                )
                .await
            }
            "kanban_schedule" => {
                let (own, run) = self.own_run(&c, &a).await?;
                self.end(
                    &own,
                    run,
                    "scheduled",
                    StatusChange {
                        reason: s(&a, "reason").map(|r| cut(&r, MAX_TEXT)),
                        ..Default::default()
                    },
                    None,
                )
                .await
            }
            "kanban_request_review" => {
                let (own, run) = self.own_run(&c, &a).await?;
                let summary = s(&a, "summary").ok_or("summary is required")?;
                let out = self
                    .end(
                        &own,
                        run,
                        "review",
                        StatusChange {
                            summary: Some(cut(&summary, MAX_TEXT)),
                            ..Default::default()
                        },
                        a.get("metadata").cloned(),
                    )
                    .await?;
                if let Some(rv) = s(&a, "reviewer") {
                    let _ = st
                        .kanban_edit_task(
                            &own.id,
                            neo_store::KanbanTaskEdit {
                                assignee: Some(rv),
                                ..Default::default()
                            },
                        )
                        .await;
                }
                Ok(out)
            }
            "kanban_request_changes" => {
                let (own, run) = self.own_run(&c, &a).await?;
                let reason =
                    s(&a, "reason").ok_or("reason is required — describe the changes needed")?;
                let reason = cut(&reason, MAX_TEXT);
                // The review run ends and the task goes back to ready for its implementer; the
                // requested changes stay on the task as a comment (the next worker reads them).
                let _ = st
                    .kanban_add_comment(&own.id, &author(), &format!("Changes requested: {reason}"))
                    .await;
                self.end(
                    &own,
                    run,
                    "ready",
                    StatusChange {
                        reason: Some(reason),
                        ..Default::default()
                    },
                    None,
                )
                .await
            }
            "kanban_attach" => {
                use base64::Engine;
                let id = self.target(&c, &a)?;
                let name = s(&a, "filename").ok_or("filename is required")?;
                let b64 = s(&a, "content_base64").ok_or("content_base64 is required")?;
                let max = self.attachment_max as usize;
                if b64.len() > max / 3 * 4 + 8 {
                    return Err(format!("the file is larger than {max} bytes"));
                }
                let data = base64::engine::general_purpose::STANDARD
                    .decode(b64.as_bytes())
                    .map_err(|_| "content_base64 is not valid base64".to_owned())?;
                self.store_attachment(
                    &id,
                    &name,
                    data,
                    s(&a, "content_type").as_deref(),
                    &author(),
                )
                .await
            }
            "kanban_attach_url" => {
                use neo_tools::daemon::web::fetch::{fetch_bytes_with, Policy, SystemResolver};
                let id = self.target(&c, &a)?;
                let url = s(&a, "url").ok_or("url is required")?;
                let max = self.attachment_max as usize;
                // Same download as the web tools: public http(s) addresses only, redirects
                // judged again, size capped while streaming, `web.policy` applied.
                let policy = Policy::strict().with_site(self.site.clone());
                let got = fetch_bytes_with(&url, 30, max, &policy, &SystemResolver)
                    .await
                    .map_err(|e| format!("the file could not be downloaded ({e})"))?;
                let name = s(&a, "filename")
                    .or_else(|| s(&a, "title"))
                    .or_else(|| {
                        url.split(['?', '#'])
                            .next()
                            .and_then(|u| u.rsplit('/').next())
                            .map(str::to_owned)
                            .filter(|n| !n.is_empty())
                    })
                    .unwrap_or_else(|| "download".to_owned());
                self.store_attachment(
                    &id,
                    &name,
                    got.bytes,
                    s(&a, "content_type").as_deref(),
                    &author(),
                )
                .await
            }
            "kanban_heartbeat" => {
                let (own, run) = self.own_run(&c, &a).await?;
                match st
                    .kanban_heartbeat(&own.id, Some(run), s(&a, "note").as_deref(), true)
                    .await
                    .map_err(serr)?
                {
                    true => ok(json!({"ok": true})),
                    false => Err("this task is no longer yours".into()),
                }
            }
            "kanban_comment" => {
                let id = s(&a, "task_id")
                    .or_else(|| c.task.as_ref().map(|t| t.id.clone()))
                    .ok_or("task_id is required")?;
                let body = s(&a, "body").ok_or("body is required")?;
                let cm = st
                    .kanban_add_comment(&id, &author(), &cut(&body, 16 * 1024))
                    .await
                    .map_err(serr)?;
                ok(json!({"ok": true, "comment_id": cm.id}))
            }
            "kanban_create" => {
                let title = s(&a, "title").ok_or("title is required")?;
                let board = match &c.task {
                    Some(t) => t.board.clone(),
                    None => match s(&a, "board") {
                        Some(b) => b,
                        None => st.kanban_boards(false).await.map_err(serr)?.1,
                    },
                };
                let parents: Vec<String> = a
                    .get("parents")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                let t = st
                    .kanban_create_task(NewKanbanTask {
                        board,
                        title,
                        body: s(&a, "body").map(|b| cut(&b, 60_000)),
                        assignee: s(&a, "assignee"),
                        tenant: s(&a, "tenant"),
                        priority: a.get("priority").and_then(Value::as_i64).unwrap_or(0),
                        parents,
                        triage: a.get("triage").and_then(Value::as_bool).unwrap_or(false),
                        idempotency_key: s(&a, "idempotency_key"),
                        max_runtime_seconds: a
                            .get("max_runtime_seconds")
                            .and_then(Value::as_i64)
                            .filter(|n| *n > 0),
                        model_override: s(&a, "model"),
                        provider_override: s(&a, "provider"),
                        created_by: Some(
                            c.task
                                .as_ref()
                                .map_or("orchestrator".to_owned(), |t| format!("worker:{}", t.id)),
                        ),
                        // The person who asked: never a name an argument carries.
                        owner: asker.login.clone(),
                        ..Default::default()
                    })
                    .await
                    .map_err(serr)?;
                let work = format!("kanban:{}", t.id);
                crate::tracing::handed_over(st, &ctx.session_id, &work).await;
                self.hub.nudge();
                ok(json!({"ok": true, "task_id": t.id, "status": t.status}))
            }
            "kanban_unblock" => {
                if c.task.is_some() {
                    return Err(
                        "kanban_unblock is for the orchestrator, not for task workers".into(),
                    );
                }
                let id = s(&a, "task_id").ok_or("task_id is required")?;
                let t = st.kanban_get_task(&id).await.map_err(serr)?;
                if t.status != "blocked" {
                    return Err(format!("the task is {}, not blocked", t.status));
                }
                let t = match st
                    .kanban_set_status(&id, "ready", StatusChange::default())
                    .await
                {
                    Ok(t) => t,
                    Err(StoreError::Conflict(_)) => st
                        .kanban_set_status(&id, "todo", StatusChange::default())
                        .await
                        .map_err(serr)?,
                    Err(e) => return Err(serr(e)),
                };
                self.hub.nudge();
                ok(json!({"ok": true, "task_id": id, "status": t.status}))
            }
            "kanban_link" => {
                let (p, ch) = (
                    s(&a, "parent_id").ok_or("parent_id is required")?,
                    s(&a, "child_id").ok_or("child_id is required")?,
                );
                if let Some(own) = &c.task {
                    let child = st.kanban_get_task(&ch).await.map_err(serr)?;
                    if ch != own.id
                        && child.created_by.as_deref() != Some(&format!("worker:{}", own.id))
                    {
                        return Err(
                            "a worker may only link its own task or the tasks it created".into(),
                        );
                    }
                }
                st.kanban_link(&p, &ch).await.map_err(serr)?;
                self.hub.nudge();
                ok(json!({"ok": true}))
            }
            "kanban_attachments" => {
                let id = self.target(&c, &a)?;
                let task = st.kanban_get_task(&id).await.map_err(serr)?;
                if !asker.may_read_results(task.owner.as_deref(), &task.results) {
                    return Err("only the owner of this task reads its files".into());
                }
                let list = st.kanban_attachments(&id).await.map_err(serr)?;
                let want = a.get("attachment_id").and_then(Value::as_i64);
                let mut out = Vec::new();
                for at in list.iter().filter(|x| want.is_none_or(|w| w == x.id)) {
                    let mut v = json!({"id": at.id, "filename": at.filename, "content_type": at.content_type, "size": at.size});
                    let texty = at
                        .content_type
                        .as_deref()
                        .is_some_and(|t| t.starts_with("text/") || t.contains("json"));
                    if want.is_some() && texty && (at.size as usize) <= MAX_INLINE_ATTACHMENT {
                        let (dir, name) = (
                            super::attachments::task_dir(&self.data_dir, &id),
                            at.stored_name.clone(),
                        );
                        let bytes = tokio::task::spawn_blocking(move || {
                            dir.and_then(|d| super::attachments::read_file(&d, &name))
                        })
                        .await
                        .ok()
                        .flatten();
                        v["content"] =
                            json!(bytes.map(|b| String::from_utf8_lossy(&b).into_owned()));
                    }
                    out.push(v);
                }
                ok(json!({"attachments": out}))
            }
            _ => Err("unknown tool".into()),
        }
    }
}

#[async_trait::async_trait]
impl Tool for KanbanTool {
    fn name(&self) -> &str {
        self.name
    }

    fn schema(&self) -> Value {
        let task_id = prop("string", "Task id. A worker defaults to its own task and may not name another; the orchestrator must pass it (see kanban_list).");
        let (desc, props, required): (&str, Value, Vec<&str>) = match self.name {
            "kanban_show" => ("Read a task's state: body, assignee, parent handoffs, comments and recent runs.", json!({"task_id": task_id}), vec![]),
            "kanban_list" => (
                "List Kanban task summaries (orchestrator only): filters assignee, status, tenant, include_archived; at most 50 rows by default, 200 max.",
                json!({"assignee": prop("string", "Assignee/profile filter."), "status": prop("string", "Status filter."), "tenant": prop("string", "Tenant filter."), "include_archived": prop("boolean", "Include archived tasks."), "limit": prop("integer", "Maximum rows (default 50, max 200).")}),
                vec![],
            ),
            "kanban_complete" => (
                "Mark your task done with a handoff. Give summary (1-3 sentences) and/or result; metadata holds machine-readable facts; created_cards lists the ids you created with kanban_create.",
                json!({"summary": prop("string", "Human-readable handoff."), "result": prop("string", "Result text (defaults to the summary)."), "metadata": prop("object", "Structured facts about this attempt."), "created_cards": json!({"type": "array", "items": {"type": "string"}, "description": "Ids of tasks you created during this run."})}),
                vec![],
            ),
            "kanban_block" => (
                "Stop work and route the task by why you are stuck: kind dependency (waits in todo for an open parent), needs_input, capability or transient. Only for genuine blockers.",
                json!({"reason": prop("string", "What you need or what stopped you."), "kind": json!({"type": "string", "enum": ["dependency", "needs_input", "capability", "transient"], "description": "Why you are blocked."})}),
                vec!["reason"],
            ),
            "kanban_schedule" => ("Park your task as 'scheduled' while it waits for a time or an event. It is not woken by a timer: someone unblocks it.", json!({"reason": prop("string", "Reason or wake-up marker.")}), vec![]),
            "kanban_request_review" => (
                "Hand a finished task to a reviewer: it moves to the review column.",
                json!({"summary": prop("string", "What was done and how it was verified."), "reviewer": prop("string", "Optional reviewer profile to assign."), "metadata": prop("object", "Structured handoff facts.")}),
                vec!["summary"],
            ),
            "kanban_heartbeat" => ("Signal that you are alive during a long operation.", json!({"note": prop("string", "Short progress note.")}), vec![]),
            "kanban_comment" => ("Append a comment to a task's thread.", json!({"task_id": prop("string", "Task id (defaults to your own task for a worker)."), "body": prop("string", "Comment text.")}), vec!["body"]),
            "kanban_create" => (
                "Create a task (a worker creates it on its own board; parents make it wait for them). The assignee is the profile that will work on it.",
                json!({"title": prop("string", "Short title."), "assignee": prop("string", "Profile that executes the task."), "body": prop("string", "Full spec."), "parents": json!({"type": "array", "items": {"type": "string"}, "description": "Parent task ids."}), "tenant": prop("string", "Namespace."), "priority": prop("integer", "Higher runs sooner."), "triage": prop("boolean", "Land in triage to be specified."), "idempotency_key": prop("string", "Return the existing task with this key."), "max_runtime_seconds": prop("integer", "Runtime cap."), "model": prop("string", "Pin a declared model."), "provider": prop("string", "Provider of that model."), "board": prop("string", "Board slug (orchestrator only; default: the current board).")}),
                vec!["title"],
            ),
            "kanban_unblock" => ("Unblock a task (orchestrator only): ready, or todo while a parent is open.", json!({"task_id": prop("string", "Blocked task id.")}), vec!["task_id"]),
            "kanban_link" => ("Add a parent -> child dependency after both exist. Cycles are refused.", json!({"parent_id": prop("string", "Parent task id."), "child_id": prop("string", "Child task id.")}), vec!["parent_id", "child_id"]),
            "kanban_request_changes" => (
                "Reviewer verdict: send the task back to its implementer with concrete changes. Ends the review run and returns the task to ready.",
                json!({"task_id": task_id, "reason": prop("string", "Specific, actionable changes the implementer must make before another review.")}),
                vec!["reason"],
            ),
            "kanban_attach" => (
                "Attach a file to a task by passing its bytes inline (base64). Use for real file artifacts (reports, images, exports); capped by kanban.attachment_max_bytes. Prefer kanban_attach_url when you only have a URL.",
                json!({"task_id": task_id, "filename": prop("string", "Name to store it under (only the leaf is kept)."), "content_base64": prop("string", "The file contents, base64-encoded."), "content_type": prop("string", "Optional MIME type.")}),
                vec!["filename", "content_base64"],
            ),
            "kanban_attach_url" => (
                "Attach a file to a task by URL: the server downloads it (public http/https only, size capped) and stores it as a real attachment.",
                json!({"task_id": task_id, "url": prop("string", "http(s) URL to fetch and store."), "filename": prop("string", "Optional name (default: the URL's last path part)."), "content_type": prop("string", "Optional MIME type override.")}),
                vec!["url"],
            ),
            _ => ("List the attachments of a task; with attachment_id, a small text file is returned inline.", json!({"task_id": task_id, "attachment_id": prop("integer", "Attachment id to read.")}), vec![]),
        };
        json!({"name": self.name, "description": desc, "parameters": {"type": "object", "properties": props, "required": required}})
    }

    fn approval(&self, _args: &Value) -> Option<ApprovalSpec> {
        None
    }

    async fn call(&self, ctx: ToolCtx, args: Value) -> Result<ToolOutput, String> {
        self.run_tool(ctx, args).await
    }
}
