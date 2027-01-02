//! What a finished run does with its reply (`CronJob::deliver`):
//!
//! - `local`: nothing, the reply stays in the run's own session;
//! - `origin`: the reply is written into the conversation the job was created from, as a message
//!   (like upstream's local mirror: seen when the conversation is reopened and by its next turn,
//!   no model call);
//! - `new`: the reply opens a NEW conversation, in the same folder (so the same project) as the
//!   origin conversation.
//!
//! What only the owner of a task reads is delivered to them alone: not to another's conversation, not to a room.
//!
//! The reply `[SILENT]` delivers nothing. A failed run delivers a one-line notice. An origin that
//! no longer exists falls back to `local`: the run's session still holds the reply.

use neo_store::{CronJob, CronRunState, NewMessage, NewSession, Role, SessionId, SessionRecord};

use super::CronService;
use crate::push::silence;

/// `deliver` values that need a conversation to report to.
pub const DELIVER_ORIGIN: &str = "origin";
pub const DELIVER_NEW: &str = "new";
/// `room:<room_id>`: the reply is posted in that Group Chat room, as an automatic message that starts a
/// discussion among its members.
pub const DELIVER_ROOM_PREFIX: &str = "room:";
const MAX_REPORT_CHARS: usize = 20_000;

/// The header of a delivered message (the app and the next turn see where it comes from).
fn framed(job: &CronJob, title: &str, body: &str) -> String {
    let body: String = body.chars().take(MAX_REPORT_CHARS).collect();
    format!(
        "[Scheduled job \u{ab} {} \u{bb} \u{2014} {title}]\n\n{body}",
        job.name
    )
}

/// The text to deliver for a run that ended in `state`; `None`: nothing to deliver.
fn report(
    job: &CronJob,
    state: CronRunState,
    error: Option<&str>,
    reply: Option<&str>,
) -> Option<String> {
    match state {
        CronRunState::Succeeded => {
            let reply = reply?.trim();
            (!reply.is_empty() && !silence::is_intentional_silence(reply))
                .then(|| framed(job, "result", silence::strip_trailing_marker(reply).trim()))
        }
        CronRunState::Failed => Some(framed(
            job,
            "failed",
            error.unwrap_or("the run failed without a message"),
        )),
        _ => None,
    }
}

/// What the run answered; an answer the output limit cut says so.
async fn last_reply(svc: &CronService, run_session: &str) -> Option<String> {
    let (msgs, _) = svc
        .store
        .last_messages(&SessionId(run_session.to_owned()), 8)
        .await
        .ok()?;
    let m = msgs
        .iter()
        .rev()
        .find(|m| m.role == Role::Assistant && !m.content.trim().is_empty())?;
    if m.display_kind.as_deref() == Some(neo_core::DISPLAY_CUT) {
        return Some(format!(
            "{}\n\n[incomplete: the model reached its output limit]",
            m.content.trim_end()
        ));
    }
    Some(m.content.clone())
}

/// Delivers the outcome of the run held by session `run_session` (best effort: a failure is
/// logged, the run's outcome is already recorded).
pub(super) async fn deliver(
    svc: &CronService,
    job: &CronJob,
    run_session: &str,
    state: CronRunState,
    error: Option<&str>,
    title: &str,
) {
    // `failure_deliver` overrides the target of a FAILURE notice (`local` sends none).
    let mut job = job.clone();
    if state == CronRunState::Failed {
        if let Ok(o) = svc.store.cron_options(&job.id).await {
            if let Some(d) = o.failure_deliver {
                job.deliver = d;
            }
        }
    }
    let job = &job;
    let private = job
        .owner
        .as_deref()
        .filter(|_| job.results == neo_store::RESULTS_OWNER);
    if private.is_some() && job.deliver.starts_with(DELIVER_ROOM_PREFIX) {
        svc.layer.log.warn(&format!(
            "cron: job {} is not posted in a room: only its owner reads its results",
            job.id
        ));
        return;
    }
    if let Some(room_id) = job.deliver.strip_prefix(DELIVER_ROOM_PREFIX) {
        deliver_to_room(svc, job, run_session, state, error, room_id).await;
        return;
    }
    if crate::chat::out::is_chat(&job.deliver) {
        deliver_to_chat(svc, job, run_session, state, error).await;
        return;
    }
    if job.deliver != DELIVER_ORIGIN && job.deliver != DELIVER_NEW {
        return;
    }
    let log = &svc.layer.log;
    let reply = last_reply(svc, run_session).await;
    let Some(text) = report(job, state, error, reply.as_deref()) else {
        return;
    };
    let origin: Option<SessionRecord> = match &job.origin_session {
        Some(id) => svc.store.get_session(&SessionId(id.clone())).await.ok(),
        None => None,
    };
    let origin = match (private, origin) {
        (Some(owner), Some(o)) if job.deliver == DELIVER_ORIGIN => {
            let theirs = svc.store.session_owner(&o.id).await.ok().flatten();
            theirs
                .is_some_and(|t| t.eq_ignore_ascii_case(owner))
                .then_some(o)
        }
        (_, origin) => origin,
    };
    let target = if job.deliver == DELIVER_NEW {
        new_conversation(svc, job, run_session, origin.as_ref(), title).await
    } else {
        origin.map(|o| o.id)
    };
    let Some(target) = target else {
        log.warn(&format!(
            "cron: job {} reports to a conversation that is gone; the reply stays in the run's session",
            job.id
        ));
        return;
    };
    let msg = NewMessage {
        role: Role::User,
        content: text,
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    };
    if let Err(e) = svc.store.append_message(&target, msg).await {
        log.warn(&format!("cron: job {} not delivered ({e})", job.id));
    }
}

/// The reply of the run (or its failure notice) sent to Slack (#176).
async fn deliver_to_chat(
    svc: &CronService,
    job: &CronJob,
    run_session: &str,
    state: CronRunState,
    error: Option<&str>,
) {
    let Some(out) = svc.layer.chat_out.get() else {
        return;
    };
    let reply = last_reply(svc, run_session).await;
    // Silence and empty answers send nothing.
    if report(job, state, error, reply.as_deref()).is_none() {
        return;
    }
    let failed = state == CronRunState::Failed;
    let body = match failed {
        true => error
            .unwrap_or("the run failed without a message")
            .to_owned(),
        false => silence::strip_trailing_marker(reply.unwrap_or_default().trim())
            .trim()
            .to_owned(),
    };
    let sent = out
        .send(
            &job.deliver,
            job.owner.as_deref(),
            job.owner.is_some() && job.results == neo_store::RESULTS_OWNER,
            &crate::chat::out::Report {
                name: job.name.clone(),
                failed,
                body,
                session: run_session.to_owned(),
            },
        )
        .await;
    if let Err(e) = sent {
        svc.layer
            .log
            .warn(&format!("cron: job {} not sent to Slack ({e})", job.id));
        // Said on the task too: its owner does not read the server log.
        if let Err(s) = svc.store.set_cron_delivery_error(&job.id, &e).await {
            svc.layer
                .log
                .warn(&format!("cron: job {}: failure not recorded ({s})", job.id));
        }
    }
}

/// The reply of the run (or its failure notice) posted in a room, as an automatic message from the job.
async fn deliver_to_room(
    svc: &CronService,
    job: &CronJob,
    run_session: &str,
    state: CronRunState,
    error: Option<&str>,
    room_id: &str,
) {
    let log = &svc.layer.log;
    if let (Some(owner), Some(g)) = (job.owner.as_deref(), svc.layer.governance.get()) {
        if !g.may_use_rooms(owner).await {
            log.warn(&format!(
                "cron: job {} is not posted in a room: its owner may not use rooms",
                job.id
            ));
            return;
        }
    }
    let reply = last_reply(svc, run_session).await;
    let Some(text) = report(job, state, error, reply.as_deref()) else {
        return;
    };
    if let Err(e) = crate::methods::rooms::post_trigger(
        &svc.layer,
        room_id,
        &format!("cron:{}", job.name),
        &text,
    )
    .await
    {
        log.warn(&format!(
            "cron: job {} not delivered to room {room_id} ({e})",
            job.id
        ));
    }
}

/// Opens the conversation of a `new` delivery: the frozen setup of the run's session, the folder
/// of the origin conversation, the profile of the job.
async fn new_conversation(
    svc: &CronService,
    job: &CronJob,
    run_session: &str,
    origin: Option<&SessionRecord>,
    title: &str,
) -> Option<SessionId> {
    let run = svc
        .store
        .get_session(&SessionId(run_session.to_owned()))
        .await
        .ok()?;
    let new = NewSession {
        model: run.model,
        system_prompt: run.system_prompt,
        tools_json: run.tools_json,
        mcp_tools_json: run.mcp_tools_json,
        cwd: origin.and_then(|o| o.cwd.clone()),
    };
    let rec = svc
        .store
        .create_session_in_profile(new, &job.profile)
        .await
        .ok()?;
    let _ = svc.store.set_title(&rec.id, title).await;
    if let Some(owner) = &job.owner {
        svc.store
            .session_assign_task(&rec.id, owner, job.results == neo_store::RESULTS_TEAM)
            .await
            .ok()?;
    }
    let policy = svc.layer.resolve_policy(&job.profile).ok()?;
    svc.layer
        .freeze_policy(&rec.id, policy.as_ref())
        .await
        .ok()?;
    Some(rec.id)
}
