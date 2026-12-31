//! A conversation that waits for a person holds no turn slot: the others go on, and it takes a slot again before anything
//! runs.
#![cfg(unix)]

mod support;

use neo_server::methods::Priority;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;
use tokio_util::sync::CancellationToken;

const BOB: &str = "bob@example.com";

fn shell() -> Vec<Scripted> {
    let args = json!({"command": "make report"});
    vec![tool_call("t1", "shell_exec", args), text("done")]
}

fn question() -> Vec<Scripted> {
    let ask = json!({"questions": [{"question": "Which color?", "choices": ["red", "blue"]}]});
    vec![tool_call("q", "clarify", ask), text("Blue it is.")]
}

/// A server with a single slot.
async fn boot() -> Srv {
    let hello = vec![text("hello bob")];
    let routes = vec![
        ("report", shell()),
        ("ask me", question()),
        ("hello", hello),
    ];
    let srv = start_with(routes, |c| {
        c.auth.allowed_logins.push(BOB.into());
        c.tools.max_concurrent_turns = 1;
    })
    .await;
    let mut scripted = srv.daemon.runner.scripted.lock().unwrap();
    scripted.insert("shell_exec".into(), (true, "ran ok".into()));
    drop(scripted);
    srv
}

/// Sends `prompt` in a new conversation and waits for its card.
async fn asked(c: &mut Client, prompt: &str) -> (String, Value) {
    let (rt, _) = create(c).await;
    let ask = json!({"session_id": rt, "text": prompt});
    send(c, 2, "prompt.submit", ask).await;
    let is_srq = |f: &Value| f["id"].as_str().is_some_and(|i| i.starts_with("srq-"));
    let card = read_until(c, is_srq).await.pop().unwrap();
    (rt, card)
}

fn answer(rt: &str, card: &Value, choice: &str) -> Value {
    json!({"session_id": rt, "choice": choice, "request_id": card["params"]["request_id"]})
}

fn waits_for_a_slot(f: &Value) -> bool {
    is_event(f, "status.update") && f["params"]["payload"]["kind"] == "waiting_slot"
}

/// Bob writes and gets his answer while the single slot of the server would be held.
async fn bob_is_answered(srv: &Srv) {
    let mut bob = connect_as(srv, BOB).await;
    let (rt, _) = create(&mut bob).await;
    let ask = json!({"session_id": rt, "text": "hello"});
    send(&mut bob, 2, "prompt.submit", ask).await;
    let frames = read_until(&mut bob, is_idle).await;
    let said = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(said["params"]["payload"]["text"], "hello bob");
}

async fn all_is_free(srv: &Srv) {
    let limiter = srv.state.sessions.limiter.clone();
    eventually("the slot is free", || limiter.available() == 1).await;
}

#[tokio::test]
async fn a_card_that_waits_stops_nobody_and_its_command_runs_once() {
    let srv = boot().await;
    let mut c = connect(&srv).await;
    let (rt, card) = asked(&mut c, "report").await;
    bob_is_answered(&srv).await;
    assert_eq!(ran(&srv, "shell_exec"), 0);

    send(&mut c, 3, "approval.respond", answer(&rt, &card, "once")).await;
    let frames = read_until(&mut c, is_idle).await;
    assert!(!frames.iter().any(waits_for_a_slot), "a slot was free");
    assert_eq!(ran(&srv, "shell_exec"), 1);
    all_is_free(&srv).await;
}

#[tokio::test]
async fn a_question_that_waits_stops_nobody() {
    let srv = boot().await;
    let mut c = connect(&srv).await;
    let (rt, card) = asked(&mut c, "ask me").await;
    bob_is_answered(&srv).await;
    let reply = json!({"session_id": rt, "request_id": card["id"], "answer": "blue"});
    send(&mut c, 3, "clarify.respond", reply).await;
    let frames = read_until(&mut c, is_idle).await;
    let said = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(said["params"]["payload"]["text"], "Blue it is.");
    all_is_free(&srv).await;
}

#[tokio::test]
async fn once_answered_the_turn_waits_for_a_slot_and_says_so() {
    let srv = boot().await;
    let limiter = srv.state.sessions.limiter.clone();
    let never = CancellationToken::new();
    let mut c = connect(&srv).await;
    let (rt, card) = asked(&mut c, "report").await;
    let busy = limiter.acquire(&never).await.unwrap();
    // Someone else's message arrived first: the person who answered still goes before.
    let next = tokio::spawn({
        let (limiter, never) = (limiter.clone(), never.clone());
        async move { limiter.acquire_with(Priority::Interactive, &never).await }
    });
    send(&mut c, 3, "approval.respond", answer(&rt, &card, "once")).await;
    read_until(&mut c, waits_for_a_slot).await;
    assert_eq!(ran(&srv, "shell_exec"), 0, "nothing runs without a slot");

    drop(busy);
    let frames = read_until(&mut c, is_idle).await;
    find(&frames, |f| f["params"]["payload"]["kind"] == "slot_taken");
    assert_eq!(ran(&srv, "shell_exec"), 1);
    drop(next.await.unwrap());
    all_is_free(&srv).await;
}

#[tokio::test]
async fn a_refusal_is_told_to_the_model_once_the_turn_has_a_slot() {
    let srv = boot().await;
    let mut c = connect(&srv).await;
    let (rt, card) = asked(&mut c, "report").await;
    send(&mut c, 3, "approval.respond", answer(&rt, &card, "deny")).await;
    let frames = read_until(&mut c, is_idle).await;
    let said = find(&frames, |f| is_event(f, "message.complete"));
    assert_eq!(said["params"]["payload"]["text"], "done");
    assert_eq!(ran(&srv, "shell_exec"), 0);
    all_is_free(&srv).await;
}

#[tokio::test]
async fn stopping_while_the_card_waits_frees_everything() {
    let srv = boot().await;
    let mut c = connect(&srv).await;
    let (rt, _) = asked(&mut c, "report").await;
    let stop = json!({"session_id": rt});
    send(&mut c, 3, "session.interrupt", stop).await;
    read_until(&mut c, is_idle).await;
    all_is_free(&srv).await;
}

#[tokio::test]
async fn stopping_while_it_waits_for_a_slot_again_frees_everything() {
    let srv = boot().await;
    let limiter = srv.state.sessions.limiter.clone();
    let mut c = connect(&srv).await;
    let (rt, card) = asked(&mut c, "report").await;
    let busy = limiter.acquire(&CancellationToken::new()).await.unwrap();
    send(&mut c, 3, "approval.respond", answer(&rt, &card, "once")).await;
    read_until(&mut c, waits_for_a_slot).await;
    let stop = json!({"session_id": rt});
    send(&mut c, 4, "session.interrupt", stop).await;
    read_until(&mut c, is_idle).await;
    assert_eq!(ran(&srv, "shell_exec"), 0, "approved, then stopped");
    drop(busy);
    all_is_free(&srv).await;
}
