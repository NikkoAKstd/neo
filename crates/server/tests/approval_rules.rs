//! "Stop asking for this": neo suggests a rule once a person accepted the same thing several times, and never applies
//! one they did not accept.
#![cfg(unix)]

mod support;

use neo_store::config::Config;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::*;

const BOB: &str = "bob@example.com";

/// Enough for the same command asked in several conversations.
fn shell(cmd: &str) -> Vec<Scripted> {
    let args = json!({ "command": cmd });
    let turn = || [tool_call("t1", "shell_exec", args.clone()), text("done")];
    (0..8).flat_map(|_| turn()).collect()
}

/// The script of the fake model follows the first message of a conversation: the command.
async fn boot(commands: &[&str], tune: impl FnOnce(&mut Config)) -> Srv {
    let routes = commands.iter().map(|c| (*c, shell(c))).collect();
    let srv = start_with(routes, |c| {
        c.auth.allowed_logins.push(BOB.into());
        tune(c);
    })
    .await;
    let mut scripted = srv.daemon.runner.scripted.lock().unwrap();
    scripted.insert("shell_exec".into(), (true, "ran ok".into()));
    drop(scripted);
    srv
}

/// Runs `command` in a new conversation; its card, if there was one, gets `choice`.
async fn run(c: &mut Client, command: &str, choice: &str) -> Option<Value> {
    let (rt, _) = create(c).await;
    let ask = json!({"session_id": rt, "text": command});
    send(c, 2, "prompt.submit", ask).await;
    let mut card = None;
    loop {
        let f = next_json(c).await;
        if is_card(&f) {
            let id = f["params"]["request_id"].clone();
            let answer = json!({"session_id": rt, "choice": choice, "request_id": id});
            let r = call(c, 50, "approval.respond", answer.clone()).await;
            if r["result"]["resolved"] == 0 {
                let mut once = answer;
                once["choice"] = json!("once");
                call(c, 51, "approval.respond", once).await;
                card = Some(json!("refused"));
            } else {
                card = Some(f["params"].clone());
            }
        }
        if is_idle(&f) {
            return card;
        }
    }
}

fn runs(srv: &Srv) -> usize {
    let all = srv.daemon.execs();
    all.iter().filter(|(_, t, _)| t == "shell_exec").count()
}

#[tokio::test]
async fn a_rule_is_suggested_after_three_times_and_applies_once_accepted() {
    let names = [
        "cargo test a",
        "cargo test b",
        "cargo test c",
        "cargo test d",
    ];
    let more = ["cargo test e", "cargo test f --release", "cargo test g; ls"];
    let srv = boot(&[&names[..], &more[..]].concat(), |_| {}).await;
    let mut c = connect(&srv).await;
    for n in &names[..3] {
        let card = run(&mut c, n, "once").await.expect("a card");
        assert!(card.get("rule").is_none(), "{card}");
    }
    let card = run(&mut c, names[3], "rule").await.unwrap();
    assert_eq!(card["rule"], json!({"command": "cargo test …", "times": 3}));
    assert_eq!(
        card["choices"],
        json!(["once", "session", "always", "deny"])
    );

    assert_eq!(run(&mut c, more[0], "deny").await, None, "the rule answers");
    assert_eq!(runs(&srv), 5);
    for other in &more[1..] {
        assert!(run(&mut c, other, "deny").await.is_some(), "{other}");
    }
    // Someone else's conversation still asks.
    let mut bob = connect_as(&srv, BOB).await;
    assert!(run(&mut bob, more[0], "deny").await.is_some());

    let rules = srv.state.store.approval_rules_of(LOGIN).await.unwrap();
    assert_eq!((rules.len(), rules[0].used), (1, 1));
    let store = &srv.state.store;
    store
        .approval_rule_delete(LOGIN, &rules[0].id)
        .await
        .unwrap();
    assert!(run(&mut c, more[0], "deny").await.is_some(), "asks again");
}

#[tokio::test]
async fn a_rule_that_was_not_suggested_cannot_be_asked_for() {
    let srv = boot(&["cargo test a", "rm -rf build"], |_| {}).await;
    let mut c = connect(&srv).await;
    assert_eq!(
        run(&mut c, "cargo test a", "rule").await.unwrap(),
        "refused"
    );
    for _ in 0..5 {
        let card = run(&mut c, "rm -rf build", "once").await.unwrap();
        assert!(card.get("rule").is_none(), "{card}");
    }
    let rules = srv.state.store.approval_rules_of(LOGIN).await.unwrap();
    assert!(rules.is_empty());
}

#[tokio::test]
async fn a_refusal_starts_the_count_again_and_the_setting_turns_it_off() {
    let srv = boot(&["cargo test a"], |_| {}).await;
    let mut c = connect(&srv).await;
    for choice in ["once", "once", "deny", "once", "once", "once"] {
        let card = run(&mut c, "cargo test a", choice).await.unwrap();
        assert!(card.get("rule").is_none(), "{card}");
    }
    let card = run(&mut c, "cargo test a", "once").await.unwrap();
    assert_eq!(card["rule"]["times"], 3);

    let srv = boot(&["cargo test a"], |c| c.approvals.suggest_rules = false).await;
    let mut c = connect(&srv).await;
    for _ in 0..5 {
        let card = run(&mut c, "cargo test a", "once").await.unwrap();
        assert!(card.get("rule").is_none(), "{card}");
    }
}
