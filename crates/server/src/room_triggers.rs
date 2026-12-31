//! Room triggers that come from the server itself (the scheduled jobs deliver through `cron::delivery`).
//!
//! **Kanban** : a room can follow a board (`groups.settings {kanban_board}`). Every few seconds the watcher reads the
//! events of the board after the room's cursor and announces in the room the tasks that were COMPLETED, BLOCKED or
//! GIVEN UP, in ONE automatic message per scan (one discussion, not one per task). The cursor moves before the
//! message is posted: a refusal (room full, hourly limit) loses that announcement, never repeats it. Only events
//! after the choice of the board are announced. The text of a task (title, summary, reason) is data written by
//! people and agents: it reaches the members as the content of an automatic message, like any other message.

use std::sync::Arc;
use std::time::Duration;

use neo_store::KanbanEvent;
use tokio_util::sync::CancellationToken;

use crate::methods::rooms::post_trigger;
use crate::methods::SessionLayer;

const SCAN_PERIOD: Duration = Duration::from_secs(5);
const TITLE_CHARS: usize = 120;
const DETAIL_CHARS: usize = 300;

/// The loop; returns when `shutdown` is cancelled.
pub async fn run(layer: Arc<SessionLayer>, shutdown: CancellationToken) {
    let mut tick = tokio::time::interval(SCAN_PERIOD);
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tick.tick() => scan(&layer).await,
        }
    }
}

fn clip(s: &str, n: usize) -> String {
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        s
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// One line for an event worth announcing; `None` for the others (created, claimed, heartbeat…).
async fn describe(layer: &SessionLayer, e: &KanbanEvent) -> Option<String> {
    if !matches!(e.kind.as_str(), "completed" | "blocked" | "gave_up") {
        return None;
    }
    let task = layer
        .store
        .kanban_get_task(e.task_id.as_deref()?)
        .await
        .ok()?;
    let title = clip(&task.title, TITLE_CHARS);
    let id = &task.id;
    // A room is read by its members: what only the owner of a task reads is not told there.
    let private = task.owner.is_some() && task.results != neo_store::RESULTS_TEAM;
    let detail = |s: &Option<String>| {
        s.as_deref()
            .filter(|_| !private)
            .filter(|d| !d.trim().is_empty())
            .map(|d| format!(": {}", clip(d, DETAIL_CHARS)))
            .unwrap_or_default()
    };
    Some(match e.kind.as_str() {
        "completed" => format!(
            "- Task \u{201c}{title}\u{201d} ({id}) is done{}",
            detail(&task.latest_summary.clone().or(task.result.clone()))
        ),
        "blocked" => format!(
            "- Task \u{201c}{title}\u{201d} ({id}) is blocked{}",
            detail(&task.block_reason)
        ),
        _ => format!(
            "- Task \u{201c}{title}\u{201d} ({id}) was given up after repeated failures{}",
            detail(&task.last_failure_error)
        ),
    })
}

/// One pass over the rooms that follow a board (the loop calls it every few seconds).
pub async fn scan(layer: &Arc<SessionLayer>) {
    if !layer.rooms.limits().enabled {
        return;
    }
    let Ok(links) = layer.store.room_kanban_links().await else {
        return;
    };
    for (room, board, cursor) in links {
        let Ok(events) = layer.store.kanban_events_since(&board, cursor).await else {
            continue;
        };
        let Some(newest) = events.last().map(|e| e.id) else {
            continue;
        };
        let mut lines = Vec::new();
        for e in &events {
            if let Some(l) = describe(layer, e).await {
                lines.push(l);
            }
        }
        // First the cursor: a refused post is lost, never repeated every five seconds.
        let _ = layer.store.set_room_kanban_cursor(&room, newest).await;
        if lines.is_empty() {
            continue;
        }
        let text = format!("Kanban board \u{ab}{board}\u{bb}:\n{}", lines.join("\n"));
        if let Err(e) = post_trigger(layer, &room, &format!("kanban:{board}"), &text).await {
            layer.log.warn(&format!(
                "kanban: room {room} not told about board {board} ({e})"
            ));
        }
    }
}
