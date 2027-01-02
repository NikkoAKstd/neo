//! `computer` from the model to the daemon: what a call carries, what a card says, what the model sees, and the person
//! who takes the mouse. The daemon is a fake, except in the last test (the real one with a real display); its own tests
//! are in `crates/tools/tests/desktop.rs`.
#![cfg(unix)]

mod a4w;
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use a4w::start_with_runner;
use async_trait::async_trait;
use neo_store::config::Config;
use neo_tools::daemon::server::{CallCtx, ExecCall, ToolRunner};
use neo_tools::daemon::Output;
use serde_json::{json, Value};
use support::*;

/// Answers like the daemon: one window, and a picture that says how many calls there were.
#[derive(Default)]
struct Desk(Mutex<Vec<Value>>);

#[async_trait]
impl ToolRunner for Desk {
    async fn exec(&self, call: ExecCall, _: CallCtx) -> Result<Output, String> {
        assert_eq!(call.tool, "desktop");
        let n = {
            let mut g = self.0.lock().unwrap();
            g.push(call.args.clone());
            g.len()
        };
        let content = match call.args["op"].as_str().unwrap() {
            "close" => json!({"message": "closed"}),
            "apps" => json!({"apps": [{"id": "calc", "name": "Calc", "about": "Tables"}]}),
            _ if call.args["quick"] == true => json!({"message": "done"}),
            _ => json!({
                "open": true, "tag": "t1", "size": [1280, 800], "pointer": [5, 6], "image": format!("UElD{n}"),
                "windows": [{"id": 7, "app": "Calc", "title": "sales\u{200b}", "front": true}],
            }),
        };
        Ok(Output {
            ok: true,
            content: content.to_string(),
            truncated: false,
        })
    }

    async fn drop_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

fn steps(calls: Vec<Value>) -> Vec<neo_testkit::Scripted> {
    let mut steps: Vec<_> = calls
        .into_iter()
        .enumerate()
        .map(|(i, a)| tool_call(&format!("t{i}"), "computer", a))
        .collect();
    steps.push(text("done"));
    steps
}

fn on(c: &mut Config) {
    c.computer.desktop.enabled = true;
}

/// Runs the turn on `c`; the cards and the results. Every card is answered with `choice`.
async fn follow(c: &mut Client, rt: &str, choice: &str) -> (Vec<Value>, Vec<String>) {
    let (mut cards, mut results) = (Vec::new(), Vec::new());
    loop {
        let f = next_json(c).await;
        if is_card(&f) {
            let card = f["params"].clone();
            let answer =
                json!({"session_id": rt, "choice": choice, "request_id": card["request_id"]});
            send(c, 9, "approval.respond", answer).await;
            cards.push(card);
        } else if is_event(&f, "tool.complete") {
            let r = &f["params"]["payload"]["result"];
            let out = r["output"].as_str().filter(|s| !s.is_empty());
            results.push(out.or(r["error"].as_str()).unwrap_or_default().to_owned());
        } else if is_idle(&f) {
            return (cards, results);
        }
    }
}

async fn turn(
    runner: Arc<dyn ToolRunner>,
    calls: Vec<Value>,
    tune: impl FnOnce(&mut Config),
    choice: &str,
) -> (Vec<Value>, Vec<String>, Srv) {
    let tune = |c: &mut Config| {
        on(c);
        tune(c);
    };
    let srv = start_with_runner(vec![("go", steps(calls))], tune, runner).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let (cards, results) = follow(&mut c, &rt, choice).await;
    (cards, results, srv)
}

/// The pictures of a request to the model.
fn pictures(req: &Value) -> Vec<String> {
    req["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter_map(|p| p["image_url"]["url"].as_str().map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn the_tool_is_opt_in() {
    let desk = || Arc::new(Desk::default());
    let srv = start_with_runner(vec![], |_| {}, desk()).await;
    assert!(srv.state.agent.tools().get("computer").is_none());
    let srv = start_with_runner(vec![], on, desk()).await;
    assert!(srv.state.agent.tools().get("computer").is_some());
    assert!(neo_core::forbidden_for_child("computer"));
    assert!(neo_core::taint::is_untrusted_source("computer", &[]));
    assert!(!neo_core::plan_mode::allowed_in_plan("computer"));
}

#[tokio::test]
async fn the_model_sees_the_screen_and_the_person_agrees_once() {
    let desk = Arc::new(Desk::default());
    let calls = vec![
        json!({"action": "open", "app": "calc", "net": {"mode": "open"}, "conversation": "other"}),
        json!({"action": "click", "x": 10, "y": 20}),
        json!({"action": "type", "text": "42"}),
        json!({"action": "apps"}),
        json!({"action": "close"}),
    ];
    let deny = |c: &mut Config| c.web.policy.deny = vec!["bad.example".into()];
    let (cards, results, srv) = turn(desk.clone(), calls, deny, "session").await;
    assert_eq!(cards.len(), 1, "one card for the desktop: {cards:?}");
    assert_eq!(cards[0]["command"], "computer: open calc");

    let seen = desk.0.lock().unwrap().clone();
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[1]["act"], json!({"action": "click", "x": 10, "y": 20}));
    for a in &seen {
        assert_ne!(a["conversation"], "other");
        assert_eq!(a["site_policy"]["deny"], json!(["bad.example"]));
        assert_eq!(
            (&a["size"], &a["idle_s"]),
            (&json!("1280x800"), &json!(900))
        );
    }
    assert!(
        results[0].contains("- #7 Calc \"sales\" (gets the keys)"),
        "{}",
        results[0]
    );
    assert!(
        !results[0].contains("UElD"),
        "the picture is not text: {}",
        results[0]
    );
    assert!(
        results[3].contains("- calc: Calc (Tables)"),
        "{}",
        results[3]
    );
    assert_eq!(results[4], "closed");

    let reqs = srv.fake.requests_for("go");
    assert_eq!(pictures(&reqs[0]), Vec::<String>::new());
    assert_eq!(pictures(&reqs[1]), ["data:image/jpeg;base64,UElD1"]);
    let last = pictures(&reqs[3]);
    assert_eq!(last.last().unwrap(), "data:image/jpeg;base64,UElD3");
}

#[tokio::test]
async fn nothing_is_done_when_refused_or_when_the_model_is_blind() {
    let desk = Arc::new(Desk::default());
    let calls = vec![
        json!({"action": "open", "app": "calc"}),
        json!({"action": "check"}),
    ];
    let (cards, results, _srv) = turn(desk.clone(), calls, |_| {}, "deny").await;
    assert_eq!(cards.len(), 1);
    assert!(results[1].contains("unknown `action`"), "{}", results[1]);
    assert!(desk.0.lock().unwrap().is_empty());

    let calls = vec![json!({"action": "screenshot"})];
    let blind = |c: &mut Config| c.llm.model = "deepseek-chat".into();
    let (_, results, _srv) = turn(desk.clone(), calls, blind, "deny").await;
    assert!(
        results[0].contains("does not read images"),
        "{}",
        results[0]
    );
    assert!(desk.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_person_takes_the_mouse_and_the_agent_waits() {
    let desk = Arc::new(Desk::default());
    let calls = vec![json!({"action": "click", "x": 1, "y": 2})];
    let srv = start_with_runner(vec![("go", steps(calls))], on, desk.clone()).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let click = json!({"session_id": rt, "action": {"action": "click", "x": 3, "y": 4}});
    let r = call(&mut c, 20, "computer.input", click.clone()).await;
    assert_eq!(r["error"]["code"], 4030, "not without the control: {r}");
    let r = call(
        &mut c,
        21,
        "computer.control",
        json!({"session_id": rt, "take": true}),
    )
    .await;
    assert_eq!(r["result"]["holder"], LOGIN);
    assert_eq!(
        call(&mut c, 22, "computer.input", click).await["result"]["message"],
        "done"
    );
    let f = call(
        &mut c,
        23,
        "computer.frame",
        json!({"session_id": rt, "seen": "t0"}),
    )
    .await;
    assert_eq!(
        (&f["result"]["mine"], &f["result"]["open"]),
        (&json!(true), &json!(true))
    );

    let mut other = connect(&srv).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let free = async {
        tokio::time::sleep(Duration::from_millis(600)).await;
        let n = desk.0.lock().unwrap().len();
        assert_eq!(n, 2, "the agent's click waits");
        let give = json!({"session_id": rt, "take": false});
        call(&mut other, 24, "computer.control", give).await;
    };
    let ((), (_, results)) = tokio::join!(free, follow(&mut c, &rt, "session"));
    assert!(
        results[0].contains("Your action was NOT done"),
        "{}",
        results[0]
    );
    let seen = desk.0.lock().unwrap().clone();
    assert_eq!(seen.last().unwrap()["op"], "screenshot");
}

#[tokio::test]
async fn the_person_shows_a_task() {
    let desk = Arc::new(Desk::default());
    let srv = start_with_runner(vec![], on, desk.clone()).await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let ask = |more: Value| {
        let mut v = json!({"session_id": rt});
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        v
    };
    let r = call(&mut c, 20, "computer.apps", json!({})).await;
    assert_eq!(r["result"]["apps"][0]["id"], "calc", "{r}");
    let r = call(&mut c, 21, "computer.demo", ask(json!({"op": "list"}))).await;
    assert!(r["error"].is_object(), "nothing was shown: {r}");

    let r = call(&mut c, 22, "computer.demo", ask(json!({"op": "start"}))).await;
    assert_eq!(r["result"]["demo"], 0, "{r}");
    let r = call(&mut c, 23, "computer.open", ask(json!({"app": "calc"}))).await;
    assert!(r["error"].is_null(), "{r}");
    for (i, a) in [
        json!({"action": "click", "x": 3, "y": 4}),
        json!({"action": "type", "text": "Tr0ub4dor&3"}),
        json!({"action": "key", "keys": "Enter"}),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(
            &mut c,
            24 + i as i64,
            "computer.input",
            ask(json!({"action": a})),
        )
        .await;
        assert_eq!(r["result"]["message"], "done", "{r}");
    }
    let f = call(&mut c, 30, "computer.frame", ask(json!({}))).await;
    assert_eq!(
        (&f["result"]["demo"], &f["result"]["mine"]),
        (&json!(4), &json!(true))
    );

    let r = call(&mut c, 31, "computer.demo", ask(json!({"op": "list"}))).await;
    let steps = r["result"]["steps"].as_array().unwrap();
    assert_eq!((steps.len(), &steps[2]["secret"]), (4, &json!(true)), "{r}");
    assert_eq!(steps[1]["title"], "sales", "the hidden characters are gone");

    let kept = json!([{"n": 0}, {"n": 1}, {"n": 2, "hide": true}]);
    let tell = json!({"op": "tell", "goal": "Sign in", "steps": kept});
    let r = call(&mut c, 32, "computer.demo", ask(tell.clone())).await;
    let told = r["result"]["text"].as_str().unwrap();
    assert!(
        told.starts_with("Sign in\n\n[DEMONSTRATION: 3 steps"),
        "{told}"
    );
    assert!(
        told.contains("1. open calc") && told.contains("skill_create"),
        "{told}"
    );
    assert!(
        !told.contains("Tr0ub4dor") && !told.contains("press Enter"),
        "{told}"
    );

    call(&mut c, 33, "computer.demo", ask(json!({"op": "forget"}))).await;
    let r = call(&mut c, 34, "computer.demo", ask(tell)).await;
    assert!(r["error"].is_object(), "{r}");
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn the_server_and_the_real_daemon_agree() {
    use neo_tools::daemon::netproxy::{SystemDialer, SystemResolver};
    use neo_tools::daemon::workspace::WorkspaceRoot;
    use neo_tools::daemon::DaemonRunner;
    if !["/usr/bin/Xvfb", "/usr/bin/xterm"]
        .iter()
        .all(|p| std::path::Path::new(p).exists())
    {
        neo_testkit::skip("Xvfb and xterm are needed");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (ws, homes, apps) = (
        dir.path().join("ws"),
        dir.path().join("homes"),
        dir.path().join("apps"),
    );
    std::fs::create_dir(&homes).unwrap();
    std::fs::create_dir(&apps).unwrap();
    let entry =
        "[Desktop Entry]\nType=Application\nName=Notes\nExec=/usr/bin/xterm -T notes -e cat\n";
    std::fs::write(apps.join("notes.desktop"), entry).unwrap();
    let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
    let runner = DaemonRunner::new(root, ws, None).with_desktop(|d| {
        d.unconfined_for_tests(
            homes,
            apps,
            Arc::new(SystemResolver),
            Arc::new(SystemDialer),
        )
    });
    let calls = vec![
        json!({"action": "open", "app": "notes"}),
        json!({"action": "click", "x": 200, "y": 100, "button": "left", "count": 2}),
        json!({"action": "type", "text": "bonjour"}),
        json!({"action": "scroll", "x": 5, "y": 5, "direction": "down"}),
        json!({"action": "drag", "x": 5, "y": 5, "to_x": 50, "to_y": 50}),
        json!({"action": "key", "keys": "ctrl+l"}),
        json!({"action": "close"}),
    ];
    let (cards, results, srv) = turn(Arc::new(runner), calls, |_| {}, "session").await;
    if results[0].contains("namespaces") {
        neo_testkit::skip(&results[0]);
        return;
    }
    assert_eq!(cards.len(), 1);
    assert!(
        results[0].contains("XTerm \"notes\" (gets the keys)"),
        "{}",
        results[0]
    );
    assert!(results[1].contains("Pointer at 200,100"), "{}", results[1]);
    for r in &results[2..6] {
        assert!(r.contains("The picture of the screen (1280x800)"), "{r}");
    }
    assert_eq!(results[6], "closed");
    let last = srv.fake.requests_for("go");
    let p = pictures(&last[1]);
    assert!(p[0].starts_with("data:image/jpeg;base64,/9j/") && p[0].len() > 5000);
}

/// The picture of a window of a person's computer.
fn shown(n: usize) -> Value {
    json!({
        "size": [1440, 900], "pointer": [1, 2], "image": format!("TUlORQ{n}"),
        "windows": [
            {"id": 1, "app": "Mail", "title": "Inbox", "front": true, "at": [0, 0, 100, 100]},
            {"id": 2, "app": "KeePassXC", "title": "", "front": false, "refused": "secrets", "at": [100, 0, 200, 100]},
            {"id": 3, "app": "Notes", "title": "ideas", "front": false, "at": [200, 0, 300, 100]},
        ],
    })
}

/// Lends a computer on the connection `c` and answers `n` requests; what was asked.
async fn lend(c: &mut Client, n: usize) -> Vec<Value> {
    let mut asked = Vec::new();
    while asked.len() < n {
        let f = next_json(c).await;
        if !is_event(&f, "computer.request") {
            continue;
        }
        let p = f["params"]["payload"].clone();
        let answer = json!({"id": p["id"], "result": shown(asked.len())});
        send(c, 50, "computer.reply", answer).await;
        asked.push(p);
    }
    asked
}

fn shares(c: &mut Config) {
    c.computer.share.enabled = true;
    c.auth.allowed_logins = vec![LOGIN.into(), "bob@example.com".into()];
}

#[tokio::test]
async fn a_person_lends_their_computer_and_agrees_for_each_program() {
    let desk = Arc::new(Desk::default());
    let calls = vec![
        json!({"on": "person", "action": "click", "x": 5, "y": 5}),
        json!({"on": "person", "action": "screenshot"}),
        json!({"on": "person", "action": "click", "x": 5, "y": 5, "there": {"app": "Notes"}}),
        json!({"on": "person", "action": "type", "text": "hi"}),
        json!({"on": "person", "action": "click", "x": 150, "y": 5}),
        json!({"on": "person", "action": "focus", "window": 3}),
        json!({"on": "person", "action": "open", "app": "Mail"}),
    ];
    let srv = start_with_runner(
        vec![
            ("go", steps(calls)),
            (
                "again",
                steps(vec![json!({"on": "person", "action": "screenshot"})]),
            ),
        ],
        shares,
        desk.clone(),
    )
    .await;
    let (mut c, mut laptop) = (connect(&srv).await, connect(&srv).await);
    let r = call(&mut laptop, 30, "computer.share", json!({"name": "mbp"})).await;
    assert_eq!(r["result"]["name"], "mbp");
    let r = call(&mut c, 31, "computer.share", json!({"name": "other"})).await;
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already share"),
        "{r}"
    );

    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "go"}),
    )
    .await;
    let (asked, (cards, results)) =
        tokio::join!(lend(&mut laptop, 4), follow(&mut c, &rt, "session"));

    let said: Vec<_> = cards
        .iter()
        .map(|c| c["command"].as_str().unwrap())
        .collect();
    assert_eq!(
        said,
        [
            "computer: see your own computer",
            "computer: click at 5,5 in Mail",
            "computer: bring the window to the front in Notes"
        ]
    );
    assert!(cards[1]["description"].as_str().unwrap().contains("(mbp)"));
    assert!(results[0].contains("take a screenshot"), "{}", results[0]);
    assert!(
        results[1].contains("- #1 Mail \"Inbox\" (gets the keys)"),
        "{}",
        results[1]
    );
    assert!(
        results[1].contains("- #2 KeePassXC \"\" (black"),
        "{}",
        results[1]
    );
    assert!(results[4].contains("does not lend it"), "{}", results[4]);
    assert!(results[6].contains("not offered"), "{}", results[6]);
    let brief: Vec<_> = asked
        .iter()
        .map(|a| (a["op"].clone(), a["app"].clone()))
        .collect();
    let app = |o: &str, a: &str| (json!(o), json!(a));
    assert_eq!(
        brief,
        [
            (json!("look"), Value::Null),
            app("act", "Mail"),
            app("act", "Mail"),
            app("focus", "Notes")
        ]
    );
    let last = srv.fake.requests_for("go");
    assert!(pictures(last.last().unwrap())
        .iter()
        .all(|p| p.contains("TUlORQ")));
    assert!(
        desk.0.lock().unwrap().is_empty(),
        "the isolated desktop is not used"
    );

    // Once the connection is closed there is nothing to use.
    drop(laptop);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "again"}),
    )
    .await;
    let (cards, results) = follow(&mut c, &rt, "session").await;
    assert!(cards.is_empty(), "{cards:?}");
    assert!(results[0].contains("neo computer share"), "{}", results[0]);
}

#[tokio::test]
async fn a_computer_serves_only_the_conversations_of_its_person() {
    let screenshot = || steps(vec![json!({"on": "person", "action": "screenshot"})]);
    let srv = start_with_runner(
        vec![("bob", screenshot()), ("alice", screenshot())],
        shares,
        Arc::new(Desk::default()),
    )
    .await;
    // Bob lends his; Alice's conversation does not reach it.
    let mut bob = connect_as(&srv, "bob@example.com").await;
    let r = call(&mut bob, 30, "computer.share", json!({"name": "pc"})).await;
    assert_eq!(r["result"]["name"], "pc");
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "alice"}),
    )
    .await;
    let (_, results) = follow(&mut c, &rt, "session").await;
    assert!(results[0].contains("shares no computer"), "{}", results[0]);

    // In Bob's own conversation, Alice, who can open it, does not answer for him.
    let mut desk = connect_as(&srv, "bob@example.com").await;
    let (rt, stored) = create(&mut desk).await;
    send(
        &mut desk,
        3,
        "prompt.submit",
        json!({"session_id": rt, "text": "bob"}),
    )
    .await;
    let card = loop {
        let f = next_json(&mut desk).await;
        if is_card(&f) {
            break f["params"].clone();
        }
    };
    let r = call(&mut c, 31, "session.resume", json!({"session_id": stored})).await;
    let theirs = r["result"]["session_id"].clone();
    let answer =
        |rt: &Value| json!({"session_id": rt, "choice": "once", "request_id": card["request_id"]});
    let r = call(&mut c, 32, "approval.respond", answer(&theirs)).await;
    assert_eq!(r["result"]["resolved"], 0, "{r}");
    send(&mut desk, 33, "approval.respond", answer(&json!(rt))).await;
    let (asked, (_, results)) = tokio::join!(lend(&mut bob, 1), follow(&mut desk, &rt, "once"));
    assert_eq!(asked[0]["op"], "look");
    assert!(results[0].contains("Mail"), "{}", results[0]);
}

#[tokio::test]
async fn a_server_that_takes_no_computer_says_so() {
    let srv = start_with_runner(vec![], on, Arc::new(Desk::default())).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 30, "computer.share", json!({"name": "mbp"})).await;
    assert!(
        r["error"]["message"]
            .as_str()
            .unwrap()
            .contains("computer.share.enabled"),
        "{r}"
    );
}

#[tokio::test]
async fn a_person_who_is_not_on_the_list_gets_no_computer() {
    let (cards, results, _srv) = turn(
        Arc::new(Desk::default()),
        vec![json!({"action": "screenshot"})],
        |c| {
            c.deployment.mode = neo_store::deployment_config::DeploymentMode::Enterprise;
            c.enterprise.computer_access = Some(vec![]);
        },
        "once",
    )
    .await;
    assert!(cards.is_empty(), "{cards:?}");
    assert!(results[0].contains("computer_access"), "{}", results[0]);
}
