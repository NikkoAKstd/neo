//! What the tests of the mode Code do with a server: open a session, follow a turn, accept its cards.
#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::a4w::*;
use crate::code_hub::*;
use crate::support::*;

pub struct Bench {
    pub hub: Arc<Hub>,
    pub shell: Arc<Shell>,
    pub srv: Srv,
    _dir: tempfile::TempDir,
}

pub async fn bench(script: Vec<neo_testkit::Scripted>) -> Bench {
    bench_for("go", script).await
}

/// `said`: what a message of the conversation holds.
pub async fn bench_for(said: &'static str, script: Vec<neo_testkit::Scripted>) -> Bench {
    bench_on(Hub::start().await, said, script).await
}

/// A server that has an access to this forge, and none to the other.
pub async fn bench_on(
    hub: Arc<Hub>,
    said: &'static str,
    script: Vec<neo_testkit::Scripted>,
) -> Bench {
    std::env::set_var(TOKEN_ENV, TOKEN);
    std::env::set_var(gitlab::TOKEN_ENV, gitlab::TOKEN);
    std::env::set_var("NEO_VAULT_KEY", VAULT_KEY);
    let dir = tempfile::tempdir().unwrap();
    let shell = Shell::new(&dir.path().join("ws"));
    let h = hub.clone();
    let srv = start_with_runner(
        vec![(said, script)],
        move |c| h.is_for(c),
        Arc::new(Runner(shell.clone())),
    )
    .await;
    Bench {
        hub,
        shell,
        srv,
        _dir: dir,
    }
}

pub fn ok(r: Value) -> Value {
    assert!(r["error"].is_null(), "{r}");
    r["result"].clone()
}

pub async fn open(c: &mut Client, branch: Option<&str>, env: Option<&str>) -> (String, String) {
    open_in(c, REPO, branch, env).await
}

pub async fn open_in(
    c: &mut Client,
    repo: &str,
    branch: Option<&str>,
    env: Option<&str>,
) -> (String, String) {
    let code = json!({"repo": repo, "branch": branch, "environment": env});
    let r = ok(call(c, 1, "session.create", json!({"code": code})).await);
    (
        r["session_id"].as_str().unwrap().into(),
        r["stored_session_id"].as_str().unwrap().into(),
    )
}

pub async fn state(c: &mut Client, id: &str) -> Value {
    ok(call(
        c,
        50,
        "code.state",
        json!({"session_id": id, "changes": true}),
    )
    .await)["code"]
        .clone()
}

pub async fn settled(c: &mut Client, id: &str) -> Value {
    for _ in 0..200 {
        let s = state(c, id).await;
        if s["state"] == "ready" || s["state"] == "failed" {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the folder is still not ready");
}

/// One turn, every card accepted. The results of the tools.
pub async fn turn(c: &mut Client, rt: &str) -> (Vec<Value>, Vec<Value>) {
    send(
        c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    follow(c, rt).await
}

/// The turn that runs, or is about to.
pub async fn follow(c: &mut Client, rt: &str) -> (Vec<Value>, Vec<Value>) {
    let (mut results, mut cards) = (vec![], vec![]);
    loop {
        let frames = read_until(c, |f| is_card(f) || is_event(f, "message.complete")).await;
        for f in frames.iter().filter(|f| is_event(f, "tool.complete")) {
            results.push(f["params"]["payload"]["result"].clone());
        }
        let last = frames.last().unwrap().clone();
        if !is_card(&last) {
            return (results, cards);
        }
        cards.push(last.clone());
        let id = &last["params"]["request_id"];
        let answer = json!({"session_id": rt, "choice": "once", "request_id": id});
        send(c, 9, "approval.respond", answer).await;
    }
}

pub const COMMIT: &str = "printf 'two\\n' >> f1.txt && echo new > new.txt && git add -A && git commit -q -m 'the work' && git branch --show-current";

pub async fn idle(b: &Bench, stored: &str) {
    for _ in 0..200 {
        let running = b.srv.state.sessions.registry.running_turns();
        if !running.iter().any(|(s, _)| s.stored_id == stored) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the turn does not end");
}

pub async fn issues(c: &mut Client) -> Value {
    ok(call(c, 61, "code.issues", json!({})).await)
}

pub async fn look(b: &Bench) {
    neo_server::code::issues::pass(&b.srv.state.sessions).await;
}

/// Accepts the cards of a session nobody has open, until its turn ends. What they asked.
pub async fn attend(b: &Bench, c: &mut Client, stored: &str) -> Vec<String> {
    let mut asked = vec![];
    for _ in 0..200 {
        let r = ok(call(c, 62, "session.resume", json!({"session_id": stored})).await);
        let card = &r["pending_approval"];
        if card.is_object() {
            asked.push(card["command"].as_str().unwrap_or("").to_owned());
            let answer = json!({"session_id": r["session_id"], "choice": "once", "request_id": card["request_id"]});
            ok(call(c, 63, "approval.respond", answer).await);
        }
        let running = b.srv.state.sessions.registry.running_turns();
        if !running.iter().any(|(s, _)| s.stored_id == stored) {
            return asked;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the turn does not end: {asked:?}");
}
