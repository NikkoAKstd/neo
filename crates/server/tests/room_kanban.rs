//! A room that follows a Kanban board: the tasks completed, blocked or given up are announced in it, once.
#![cfg(unix)]

mod support;

use neo_server::room_triggers::scan;
use neo_store::{NewKanbanTask, StatusChange};
use serde_json::json;
use std::time::Duration;
use support::*;

async fn task(srv: &Srv, title: &str) -> String {
    srv.state
        .store
        .kanban_create_task(NewKanbanTask {
            board: "default".into(),
            title: title.into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .id
}

async fn room_events(srv: &Srv) -> Vec<neo_store::rooms::RoomEvent> {
    srv.state
        .store
        .read_room_events("room-1", 0, 100, false)
        .await
        .unwrap()
        .events
}

#[tokio::test]
async fn a_room_is_told_once_about_the_tasks_done_or_blocked_after_it_followed_the_board() {
    let srv = start(vec![("You are @default", vec![text("seen")])]).await;
    let mut c = connect(&srv).await;
    srv.state
        .store
        .create_room(
            "room-1",
            "Ops",
            vec![json!({"member_id": "m1", "profile": "default", "handle": "default"})],
            "neo",
        )
        .await
        .unwrap();
    // What happened BEFORE the room followed the board is never announced.
    let old = task(&srv, "Old task").await;
    srv.state
        .store
        .kanban_set_status(
            &old,
            "blocked",
            StatusChange {
                reason: Some("old".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    // An unknown board is refused.
    let r = call(
        &mut c,
        1,
        "groups.settings",
        json!({"room_id": "room-1", "kanban_board": "ghost"}),
    )
    .await;
    assert!(!r["error"].is_null(), "{r}");
    let r = call(
        &mut c,
        2,
        "groups.settings",
        json!({"room_id": "room-1", "kanban_board": "default"}),
    )
    .await;
    assert_eq!(r["result"]["settings"]["kanban_board"], "default");
    let layer = srv.state.sessions.clone();
    scan(&layer).await;
    assert!(
        room_events(&srv).await.is_empty(),
        "an old event was announced"
    );
    // After: a blocked and a completed task are one message; created / claimed are not announced.
    let a = task(&srv, "Ship the release").await;
    let b = task(&srv, "Write the docs").await;
    srv.state
        .store
        .kanban_set_status(
            &a,
            "blocked",
            StatusChange {
                reason: Some("needs a decision".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    srv.state
        .store
        .kanban_set_status(
            &b,
            "done",
            StatusChange {
                summary: Some("all written".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    scan(&layer).await;
    let mut events = Vec::new();
    for _ in 0..100 {
        events = room_events(&srv).await;
        if events.iter().any(|e| e.kind == "message.member") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let posts: Vec<_> = events.iter().filter(|e| e.kind == "message.user").collect();
    assert_eq!(posts.len(), 1, "{events:?}");
    let text = posts[0].payload["text"].as_str().unwrap();
    assert!(
        text.contains("Ship the release") && text.contains("is blocked: needs a decision"),
        "{text}"
    );
    assert!(
        text.contains("Write the docs") && text.contains("is done: all written"),
        "{text}"
    );
    assert!(!text.contains("Old task"), "{text}");
    assert_eq!(posts[0].payload["trigger"], "kanban:default");
    // Scanning again repeats nothing.
    scan(&layer).await;
    assert_eq!(
        room_events(&srv)
            .await
            .iter()
            .filter(|e| e.kind == "message.user")
            .count(),
        1
    );
    // Back to no board: nothing more is announced.
    let r = call(
        &mut c,
        3,
        "groups.settings",
        json!({"room_id": "room-1", "kanban_board": null}),
    )
    .await;
    assert!(r["result"]["settings"]["kanban_board"].is_null());
}
