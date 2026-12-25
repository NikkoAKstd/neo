//! Diagnostics : signaux de détresse d'une tâche, structurés et actionnables (modèle :
//! `hermes_cli/kanban_diagnostics.py`). Règles sans état, en lecture seule sur (tâche, événements,
//! runs), calculées à la demande ; chacune s'efface quand la cause disparaît.
//!
//! Règles faites : `repeated_failures` (échecs de suite >= `kanban.max_failures`), `stuck_in_blocked`
//! (bloquée depuis 24 h sans commentaire ni déblocage), `stranded_in_ready` (assignée, `ready` depuis
//! 30 min sans que rien la prenne), `stale_running` (un worker sans battement de cœur depuis
//! `kanban.stale_heartbeat_s`), `running_with_open_parents`. Écarts assumés : pas de règles pour les
//! cartes hallucinées, les références fantômes, l'auxiliaire de triage, les crashes de sous-processus
//! ni le va-et-vient bloquée/débloquée (rien de tel dans ce serveur) ; les seuils d'heures ne sont
//! pas des réglages ; les actions `cli_hint` (commandes `neo …`) n'existent pas ici.

use neo_store::{KanbanDiagInput, KanbanEvent};
use serde_json::{json, Value};

pub const SEVERITIES: [&str; 3] = ["warning", "error", "critical"];
const BLOCKED_STALE_S: i64 = 24 * 3600;
const STRANDED_S: i64 = 30 * 60;

/// Seuils (réglables par les réglages `kanban`).
#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    pub failures: i64,
    pub stale_heartbeat_s: i64,
}

fn rank(sev: &str) -> usize {
    SEVERITIES.iter().position(|s| *s == sev).unwrap_or(0)
}

/// `severity` is at or above `threshold` (an unknown name never matches).
pub fn at_or_above(severity: &str, threshold: &str) -> bool {
    SEVERITIES.contains(&severity)
        && SEVERITIES.contains(&threshold)
        && rank(severity) >= rank(threshold)
}

fn action(kind: &str, label: &str, payload: Value, suggested: bool) -> Value {
    json!({"kind": kind, "label": label, "payload": payload, "suggested": suggested})
}

fn latest(events: &[KanbanEvent], kinds: &[&str]) -> i64 {
    events
        .iter()
        .filter(|e| kinds.contains(&e.kind.as_str()))
        .map(|e| e.created_at)
        .max()
        .unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
fn diag(
    kind: &str,
    severity: &str,
    title: String,
    detail: String,
    actions: Vec<Value>,
    seen: i64,
    count: i64,
    data: Value,
) -> Value {
    json!({
        "kind": kind, "severity": severity, "title": title, "detail": detail, "actions": actions,
        "first_seen_at": seen, "last_seen_at": seen, "count": count, "run_id": null, "data": data,
    })
}

fn age_text(s: i64) -> String {
    if s >= 3600 {
        format!("{:.1}h", s as f64 / 3600.0)
    } else {
        format!("{}m", s / 60)
    }
}

/// Escalation with age: under 2x the threshold a warning, up to 6x an error, beyond a critical.
fn by_age(age: i64, threshold: i64) -> &'static str {
    if age >= threshold * 6 {
        "critical"
    } else if age >= threshold * 2 {
        "error"
    } else {
        "warning"
    }
}

/// The diagnostics of one task, most severe first (ties: most recent first).
pub fn compute(input: &KanbanDiagInput, now: i64, th: Thresholds) -> Vec<Value> {
    let t = &input.task;
    let ev = &input.events;
    let mut out = Vec::new();
    let running = t.status == "running";
    let recover = |running: bool| {
        let mut v = Vec::new();
        if running {
            v.push(action("reclaim", "Reclaim task", json!({}), false));
        }
        v.push(action(
            "reassign",
            "Reassign to different profile",
            json!({"reclaim_first": running}),
            false,
        ));
        v
    };

    // repeated_failures: the dispatcher keeps retrying, a person has to step in.
    if !matches!(t.status.as_str(), "done" | "archived" | "running")
        && t.consecutive_failures >= th.failures
    {
        let failures = t.consecutive_failures;
        let last = t.last_failure_error.as_deref().unwrap_or("");
        let outcome = input.runs.iter().rev().find_map(|r| {
            r.outcome
                .as_deref()
                .filter(|o| matches!(*o, "failed" | "timed_out"))
        });
        let label = match outcome {
            Some("timed_out") => "timeout",
            _ => "failure",
        };
        let mut actions = Vec::new();
        if t.status == "blocked" {
            actions.push(action(
                "unblock",
                "Unblock the task to retry",
                json!({}),
                true,
            ));
        }
        actions.extend(recover(false));
        let first = last
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(160)
            .collect::<String>();
        let (title, detail) = if last.is_empty() {
            (
                format!("Agent {label} x{failures} (no error recorded)"),
                format!("This task has failed {failures} times in a row but no error text was captured. Check the worker log."),
            )
        } else {
            (
                format!("Agent {label} x{failures}: {first}"),
                format!(
                    "This task has failed {failures} times in a row (most recent: {label}). Last error:\n\n{last}\n\n\
                     The dispatcher gives up after {} consecutive failures. Fix the root cause, then unblock or reclaim the task to retry.",
                    th.failures
                ),
            )
        };
        let sev = if failures >= th.failures * 2 {
            "critical"
        } else {
            "error"
        };
        out.push(diag(
            "repeated_failures", sev, title, detail, actions, now, failures,
            json!({"consecutive_failures": failures, "most_recent_outcome": outcome, "last_error": t.last_failure_error, "failure_limit": th.failures}),
        ));
    }

    // stuck_in_blocked
    if t.status == "blocked" {
        let at = latest(ev, &["blocked", "gave_up"]);
        let age = now - at;
        let touched = ev
            .iter()
            .any(|e| matches!(e.kind.as_str(), "commented" | "unblocked") && e.created_at > at);
        if at > 0 && age >= BLOCKED_STALE_S && !touched {
            out.push(diag(
                "stuck_in_blocked",
                "warning",
                format!("Task has been blocked for {}h", age / 3600),
                format!(
                    "This task was blocked {}h ago and has had no comments or unblock attempts since. Blocked tasks wait for a person: read the block reason, then unblock with feedback or answer with a comment.",
                    age / 3600
                ),
                vec![action("comment", "Add a comment / unblock the task", json!({}), true)],
                at,
                1,
                json!({"blocked_at": at, "age_hours": (age as f64 / 360.0).round() / 10.0}),
            ));
        }
    }

    // stranded_in_ready
    if t.status == "ready" && t.assignee.as_deref().is_some_and(|a| !a.trim().is_empty()) {
        let mut since = latest(
            ev,
            &[
                "created",
                "promoted",
                "reclaimed",
                "unblocked",
                "failed",
                "timed_out",
            ],
        );
        if since == 0 {
            since = t.created_at;
        }
        let age = now - since;
        if age >= STRANDED_S {
            let assignee = t.assignee.clone().unwrap_or_default();
            out.push(diag(
                "stranded_in_ready",
                by_age(age, STRANDED_S),
                format!("Ready for {} with no worker", age_text(age)),
                format!(
                    "This task has been ready for {} but nothing started it. Common causes: the dispatcher is off (kanban.dispatch), the board is full (kanban.max_concurrent), or the assignee {assignee:?} is misspelled or deleted.",
                    age_text(age)
                ),
                vec![action("reassign", "Reassign to a different worker", json!({"current_assignee": assignee}), false)],
                since,
                1,
                json!({"ready_since": since, "age_seconds": age, "assignee": assignee, "threshold_seconds": STRANDED_S}),
            ));
        }
    }

    // stale_running: a live worker beats every kanban.heartbeat_s.
    if running {
        let beat = t.last_heartbeat_at.or(t.started_at).unwrap_or(t.created_at);
        let gap = now - beat;
        if gap >= th.stale_heartbeat_s {
            out.push(diag(
                "stale_running",
                by_age(gap, th.stale_heartbeat_s),
                format!("Running with no heartbeat for {}", age_text(gap)),
                format!(
                    "The worker of this task has not beaten for {}. A live worker does every few seconds, so it is probably stuck or lost. Check the worker log, then reclaim the task.",
                    age_text(gap)
                ),
                vec![action("reclaim", "Reclaim the stuck worker", json!({}), true)],
                beat,
                1,
                json!({"last_heartbeat_at": t.last_heartbeat_at, "gap_seconds": gap, "threshold_seconds": th.stale_heartbeat_s}),
            ));
        }
    }

    // running_with_open_parents (a link added after the worker started)
    if running && !input.open_parents.is_empty() {
        let at = t.started_at.unwrap_or(t.created_at);
        out.push(diag(
            "running_with_open_parents",
            "warning",
            "Running while a parent is not done".to_owned(),
            format!(
                "This task is running but depends on {} that is not done yet; its worker may be building on unfinished work.",
                input.open_parents.join(", ")
            ),
            vec![action("reclaim", "Reclaim task", json!({}), false)],
            at,
            1,
            json!({"open_parents": input.open_parents}),
        ));
    }

    out.sort_by(|a, b| {
        let key = |d: &Value| {
            (
                rank(d["severity"].as_str().unwrap_or("")),
                d["last_seen_at"].as_i64().unwrap_or(0),
            )
        };
        key(b).cmp(&key(a))
    });
    out
}

/// `{count, kinds, latest_at, highest_severity}` for a card badge; `None` without diagnostics.
pub fn summary(diags: &[Value]) -> Option<Value> {
    if diags.is_empty() {
        return None;
    }
    let mut kinds = serde_json::Map::new();
    let (mut count, mut latest_at, mut highest) = (0i64, 0i64, None::<&str>);
    for d in diags {
        let n = d["count"].as_i64().unwrap_or(1);
        let k = d["kind"].as_str().unwrap_or("").to_owned();
        let prev = kinds.get(&k).and_then(Value::as_i64).unwrap_or(0);
        kinds.insert(k, json!(prev + n));
        count += n;
        latest_at = latest_at.max(d["last_seen_at"].as_i64().unwrap_or(0));
        let sev = d["severity"].as_str().unwrap_or("");
        if SEVERITIES.contains(&sev) && highest.is_none_or(|h| rank(sev) > rank(h)) {
            highest = Some(sev);
        }
    }
    Some(
        json!({"count": count, "kinds": kinds, "latest_at": latest_at, "highest_severity": highest}),
    )
}
