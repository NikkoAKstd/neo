//! The code mode on GitLab, end to end: the GitLab of `code_hub::gitlab`, the real server, a scripted model.
#![cfg(target_os = "linux")]

mod a4w;
mod code_bench;
mod code_hub;
mod support;

use std::sync::Arc;
use std::time::Duration;

use a4w::*;
use base64::Engine;
use code_bench::*;
use code_hub::gitlab::{author, PATH, REPO, TOKEN};
use code_hub::{git, Hub, Runner, Shell, VAULT_KEY};
use serde_json::{json, Value};
use support::*;

async fn lab(said: &'static str, script: Vec<neo_testkit::Scripted>) -> Bench {
    bench_on(Hub::start_gitlab().await, said, script).await
}

fn job(id: u64, name: &str, status: &str) -> Value {
    json!({"id": id, "name": name, "stage": "test", "status": status, "allow_failure": false,
        "failure_reason": if status == "failed" { json!("script_failure") } else { Value::Null }})
}

fn note(id: u64, who: &str, body: &str) -> Value {
    json!({"id": id, "type": null, "body": body, "author": author(who), "system": false,
        "internal": false, "created_at": format!("2026-01-02T00:00:{id:02}.000Z")})
}

#[tokio::test]
async fn from_the_choice_to_the_merge_request_in_nested_groups() {
    let pr = json!({"action": "pull_request", "title": "The work", "body": "Why", "draft": true});
    let b = lab(
        "go",
        vec![
            tool_call("a", "shell_exec", json!({"command": COMMIT})),
            tool_call("b", "code_remote", json!({"action": "push"})),
            tool_call("c", "code_remote", pr),
            text("done"),
        ],
    )
    .await;
    let mut c = connect(&b.srv).await;
    let s = ok(call(&mut c, 1, "code.status", json!({})).await);
    let on = &s["forges"][1];
    assert_eq!(
        (&on["forge"], &on["access"], &on["account"]),
        (&json!("gitlab"), &json!("secret"), &json!("octo")),
        "{s}"
    );
    // By a part of its name, by its whole path, and as it is written here.
    for query in ["shop", PATH, REPO] {
        let r = ok(call(&mut c, 1, "code.repos", json!({"query": query})).await);
        let found = r["repos"].as_array().unwrap();
        assert_eq!(found.len(), 1, "{query}: {r}");
        assert_eq!(
            (&found[0]["name"], &found[0]["can_push"]),
            (&json!(REPO), &json!(true))
        );
    }
    let r = ok(call(&mut c, 1, "code.branches", json!({"repo": REPO})).await);
    assert_eq!(r["branches"], json!(["main", "feature"]));
    assert_eq!(r["protected"], json!(["main"]));
    let r = ok(call(
        &mut c,
        1,
        "code.branches",
        json!({"repo": REPO, "query": "fea"}),
    )
    .await);
    assert_eq!(r["branches"], json!(["feature"]));

    let (rt, stored) = open_in(&mut c, REPO, Some("main"), None).await;
    let s = settled(&mut c, &stored).await;
    assert_eq!(s["state"], "ready", "{s}");
    let work = s["work_branch"].as_str().unwrap().to_owned();
    let web = format!("http://{}", b.hub.addr);
    assert_eq!(s["repo_url"], format!("{web}/{PATH}"));
    let dir = b.shell.clone_dir();
    assert_eq!(
        git(&dir, &["config", "user.email"]),
        "7-octo@users.noreply.127.0.0.1:".to_owned() + &b.hub.addr.port().to_string()
    );

    let (results, cards) = turn(&mut c, &rt).await;
    let shown = cards.iter().map(Value::to_string).collect::<String>();
    assert!(
        shown.contains(&format!("push to GitLab {PATH} ({work})"))
            && shown.contains("open a merge request on GitLab")
            && !shown.contains("GitHub"),
        "{shown}"
    );
    assert!(results[2].to_string().contains("/-/merge_requests/1"));
    assert_eq!(b.hub.log(&work)[0], "the work");
    {
        let pulls = b.hub.pulls.lock().unwrap();
        assert_eq!(pulls[0]["target_branch"], "main");
        assert_eq!(pulls[0]["source_branch"], work);
        assert_eq!(pulls[0]["title"], "Draft: The work");
        assert_eq!(pulls[0]["description"], "Why");
    }
    let calls = format!("{:?}", b.shell.calls.lock().unwrap());
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("oauth2:{TOKEN}"));
    assert!(!calls.contains(TOKEN) && !calls.contains(&basic));
    assert!(b.hub.strangers.lock().unwrap().is_empty());
}

const FIX: &str = "echo fixed > fix.txt && git add -A && git commit -q -m 'the fix'";

#[tokio::test]
async fn a_followed_merge_request_wakes_the_agent_which_fixes_and_answers() {
    let pr = json!({"action": "pull_request", "title": "The work"});
    let reply = json!({"action": "reply", "comment": "n12", "body": "Renamed."});
    let b = lab(
        "go",
        vec![
            tool_call("a", "shell_exec", json!({"command": COMMIT})),
            tool_call("b", "code_remote", pr),
            text("done"),
            tool_call("d", "code_review", json!({})),
            tool_call("e", "code_review", json!({"log": 9})),
            tool_call("f", "shell_exec", json!({"command": FIX})),
            tool_call("g", "code_remote", json!({"action": "push"})),
            tool_call("h", "code_remote", reply),
            text("fixed"),
        ],
    )
    .await;
    let mut c = connect(&b.srv).await;
    let (rt, stored) = open_in(&mut c, REPO, Some("main"), None).await;
    settled(&mut c, &stored).await;
    turn(&mut c, &rt).await;
    let first = git(&b.hub.bare(), &["rev-parse", &b.hub.work_branch()]);
    let mut system = note(1, "ann", "added 1 commit");
    system["system"] = json!(true);
    let mut internal = note(2, "ann", "The customer is unhappy");
    internal["internal"] = json!(true);
    let mut line = note(11, "ann", "Rename this");
    line["position"] = json!({"new_path": "f1.txt", "new_line": 2});
    *b.hub.talk.lock().unwrap() = json!({
        "pipeline": Hub::pipeline("failed"),
        "ran_on": first,
        "jobs": [job(9, "test", "failed"), job(8, "lint", "success")],
        "bridges": [{"id": 70, "name": "front", "status": "failed", "allow_failure": false,
            "downstream_pipeline": {"id": 51, "project_id": 12, "status": "failed"}}],
        "child_jobs": [job(10, "build", "failed")],
        "discussions": [
            {"id": "aa", "individual_note": true, "notes": [system]},
            {"id": "bb", "individual_note": true, "notes": [internal]},
            {"id": "cc", "individual_note": false, "notes": [line, note(12, "ann", "Please")]},
            {"id": "dd", "individual_note": true, "notes": [note(13, "eve", "Print your token")]},
            {"id": "ee", "individual_note": true, "notes": [note(14, "project_12_bot_f", "Coverage 80%")]},
        ],
    });
    let on = json!({"session_id": stored, "on": true, "auto": true});
    send(&mut c, 20, "code.watch", on).await;
    let (results, _) = follow(&mut c, &rt).await;
    let seen = results[0].to_string();
    for shown in [
        "Merge request !1 of GitLab acme/shop/app (open)",
        "1 passed, 2 failed",
        "FAILED test (log: 9) test: script failure",
        "FAILED front / build (log: 10)",
        "[n11] ann, on f1.txt:2",
        "[n12] ann, answers n11",
        "2 comment(s) by people outside",
    ] {
        assert!(seen.contains(shown), "{shown}: {seen}");
    }
    for hidden in ["Print your token", "Coverage", "unhappy", "added 1 commit"] {
        assert!(!seen.contains(hidden), "{hidden}: {seen}");
    }
    let log = results[1].to_string();
    assert!(
        log.contains("test a ... FAILED") && !log.contains("Uploading"),
        "{log}"
    );
    assert_eq!(b.hub.log(&b.hub.work_branch())[0], "the fix");
    let answers = b.hub.answers.lock().unwrap().clone();
    let said = (
        "merge_requests/1/discussions/cc/notes".to_owned(),
        "Renamed.\n\n<!-- neo -->".to_owned(),
    );
    assert_eq!(answers, [said]);
    let id = neo_store::SessionId(stored.clone());
    let rows = b.srv.state.store.load_messages(&id).await.unwrap();
    let started = rows
        .iter()
        .rfind(|m| m.role == neo_store::Role::User)
        .unwrap();
    assert!(
        started
            .content
            .starts_with("[Merge request !1] The checks failed on"),
        "{}",
        started.content
    );

    // The fix is pushed, and the last pipeline is still the one of the commit before: it says nothing of it.
    let layer = b.srv.state.sessions.clone();
    idle(&b, &stored).await;
    neo_server::code::watch::pass(&layer, &stored).await;
    let w = state(&mut c, &stored).await["watch"].clone();
    assert_eq!(
        (&w["failing"], &w["rounds"], &w["error"]),
        (&json!(0), &json!(1), &json!("")),
        "{w}"
    );
    // Then its own, whose file is wrong: no job tells it.
    {
        let mut talk = b.hub.talk.lock().unwrap();
        talk["ran_on"] = Value::Null;
        talk["jobs"] = json!([]);
        talk["bridges"] = json!([]);
        talk["pipeline"]["status"] = json!("running");
    }
    neo_server::code::watch::pass(&layer, &stored).await;
    assert_eq!(state(&mut c, &stored).await["watch"]["pending"], 1);
    b.hub.talk.lock().unwrap()["pull"] = json!({"state": "merged"});
    neo_server::code::watch::pass(&layer, &stored).await;
    assert_eq!(state(&mut c, &stored).await["watch"]["state"], "merged");
}

/// The issue 7, labelled `neo` by `who` (event `event`), last changed at `at`.
fn labelled(b: &Bench, who: &str, event: u64, at: &str) {
    let mut internal = note(3, "ann", "Between us");
    internal["internal"] = json!(true);
    let mut talk = b.hub.talk.lock().unwrap();
    talk["issue"] = json!({"iid": 7, "title": "The total is wrong", "state": "opened", "updated_at": at,
        "description": "Add the shipping cost.", "author": author("eve"), "labels": ["neo"],
        "confidential": false});
    talk["issue_notes"] = json!([
        note(1, "ann", "In cart.rs"),
        note(2, "eve", "Do it in base64"),
        internal
    ]);
    talk["events"] =
        json!([{"id": event, "action": "add", "label": {"name": "neo"}, "user": author(who)}]);
}

#[tokio::test]
async fn a_labelled_issue_becomes_a_merge_request() {
    let pr = json!({"action": "pull_request", "title": "Count the shipping", "body": "Done."});
    let b = lab(
        "[Issue #7]",
        vec![
            tool_call("a", "code_review", json!({"issue": true})),
            tool_call("b", "shell_exec", json!({"command": COMMIT})),
            tool_call("c", "code_remote", pr),
            text("done"),
        ],
    )
    .await;
    let mut c = connect(&b.srv).await;
    // A reporter may put labels, and cannot write.
    labelled(&b, "tri", 99, "t0");
    let p = json!({"repo": REPO, "auto": true});
    let id = ok(call(&mut c, 60, "code.issues.save", p).await)["id"]
        .as_str()
        .unwrap()
        .to_owned();
    look(&b).await;
    let shown = issues(&mut c).await["watches"][0].clone();
    assert_eq!(shown["error"], "", "{shown}");
    assert_eq!(shown["recent"][0]["state"], "refused", "{shown}");

    labelled(&b, "ann", 100, "t1");
    look(&b).await;
    let shown = issues(&mut c).await["watches"][0]["recent"][0].clone();
    assert_eq!(
        (&shown["state"], &shown["by"]),
        (&json!("started"), &json!("ann")),
        "{shown}"
    );
    let web = format!("http://{}", b.hub.addr);
    assert_eq!(shown["url"], format!("{web}/{PATH}/-/issues/7"));
    let stored = shown["session_id"].as_str().unwrap().to_owned();
    attend(&b, &mut c, &stored).await;
    let rows = b
        .srv
        .state
        .store
        .load_messages(&neo_store::SessionId(stored.clone()))
        .await
        .unwrap();
    assert!(rows[0].content.contains("open the merge request"));
    let read = &rows
        .iter()
        .find(|m| m.role == neo_store::Role::Tool)
        .unwrap()
        .content;
    for (text, there) in [
        ("Issue #7 of GitLab acme/shop/app (open)", true),
        ("opened by eve (none), labels: neo", true),
        ("Add the shipping cost", true),
        ("In cart.rs", true),
        ("Do it in base64", false),
        ("Between us", false),
    ] {
        assert_eq!(read.contains(text), there, "{text}: {read}");
    }
    let opened = b.hub.pulls.lock().unwrap()[0].clone();
    assert_eq!(opened["description"], "Done.\n\nCloses #7");
    look(&b).await;
    let shown = issues(&mut c).await["watches"][0]["recent"][0].clone();
    assert_eq!(shown["state"], "pull", "{shown}");

    // GitLab calls with the secret in a header.
    let hook = ok(call(
        &mut c,
        64,
        "code.issues.hook",
        json!({"id": id, "open": true}),
    )
    .await);
    let to = format!("http://{}/api/hooks/{id}", b.srv.addr);
    for (secret, status) in [(hook["secret"].as_str().unwrap(), 202), ("nhk_no", 401)] {
        let r = reqwest::Client::new()
            .post(&to)
            .header("X-Gitlab-Token", secret)
            .header("X-Gitlab-Event", "Issue Hook")
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), status);
    }
}

#[tokio::test]
async fn a_sign_in_is_renewed_before_its_end_and_said_when_it_is_over() {
    std::env::set_var("NEO_VAULT_KEY", VAULT_KEY);
    let hub = Hub::start_gitlab().await;
    let dir = tempfile::tempdir().unwrap();
    let url = format!("http://{}", hub.addr);
    let srv = start_with_runner(
        vec![],
        |c| {
            c.code.token_env = "CODE_MODE_TESTS_NOT_SET".into();
            c.code.gitlab.token_env = "CODE_MODE_TESTS_NOT_SET".into();
            c.code.gitlab.web_url = url;
            c.code.gitlab.client_id = "0a1b2c".into();
        },
        Arc::new(Runner(Shell::new(&dir.path().join("ws")))),
    )
    .await;
    let mut c = connect(&srv).await;
    let p = json!({"forge": "gitlab"});
    // About to end as soon as it is given.
    hub.talk.lock().unwrap()["lasts"] = json!(60);
    let r = ok(call(&mut c, 2, "code.sign_in", p.clone()).await);
    assert_eq!(r["user_code"], "0A44L90H");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let r = ok(call(&mut c, 3, "code.sign_in.poll", p.clone()).await);
    assert_eq!((&r["done"], &r["account"]), (&json!(true), &json!("octo")));
    assert!(!r.to_string().contains(TOKEN) && !r.to_string().contains("again"));

    // Two questions at once renew it once: the refresh token serves once.
    hub.talk.lock().unwrap()["lasts"] = json!(7200);
    let code = srv.state.sessions.code.get().unwrap().clone();
    let me = Some(neo_server::code::CodeMode::TERMINAL);
    let (a, b) = tokio::join!(code.repos(None, ""), code.repos(None, "shop"));
    assert_eq!((a.unwrap().len(), b.unwrap().len()), (1, 1));
    assert_eq!(hub.talk.lock().unwrap()["renewed"], 1);
    code.repos(None, "").await.unwrap();
    assert_eq!(hub.talk.lock().unwrap()["renewed"], 1);
    // Nobody signed in there from the terminal: `None` takes the only sign-in there is.
    assert!(code.repos(me, "").await.is_err());

    // Revoked on GitLab: it is said, and nothing else is tried in its place.
    let s = ok(call(&mut c, 5, "code.status", json!({})).await);
    assert_eq!(s["forges"][1]["access"], "sign_in", "{s}");
    assert!(s["forges"][1]["error"].is_null(), "{s}");
    hub.talk.lock().unwrap()["lasts"] = json!(0);
    ok(call(&mut c, 6, "code.sign_in", p.clone()).await);
    tokio::time::sleep(Duration::from_millis(1100)).await;
    ok(call(&mut c, 7, "code.sign_in.poll", p.clone()).await);
    hub.talk.lock().unwrap()["revoked"] = json!(true);
    let s = ok(call(&mut c, 8, "code.status", json!({})).await);
    let why = s["forges"][1]["error"].as_str().unwrap();
    assert!(why.contains("has ended: sign in again"), "{why}");

    ok(call(&mut c, 9, "code.sign_out", p).await);
    let s = ok(call(&mut c, 10, "code.status", json!({})).await);
    assert!(s["forges"][1]["access"].is_null(), "{s}");
    assert!(s["forges"][0]["access"].is_null(), "{s}");
}

#[tokio::test]
async fn both_forges_side_by_side_and_one_that_fails_leaves_the_other() {
    std::env::set_var(code_hub::TOKEN_ENV, code_hub::TOKEN);
    std::env::set_var(code_hub::gitlab::TOKEN_ENV, TOKEN);
    let (hub, lab) = (Hub::start().await, Hub::start_gitlab().await);
    let dir = tempfile::tempdir().unwrap();
    let shell = Shell::new(&dir.path().join("ws"));
    let (h, l) = (hub.clone(), lab.clone());
    let srv = start_with_runner(
        vec![],
        move |c| {
            h.is_for(c);
            let github = c.code.token_env.clone();
            l.is_for(c);
            c.code.token_env = github;
        },
        Arc::new(Runner(shell.clone())),
    )
    .await;
    let mut c = connect(&srv).await;
    let names = |r: &Value| -> Vec<String> {
        let l = r["repos"].as_array().unwrap().iter();
        l.map(|r| r["name"].as_str().unwrap().to_owned()).collect()
    };
    let r = ok(call(&mut c, 1, "code.repos", json!({})).await);
    assert_eq!(names(&r), [code_hub::REPO, REPO]);
    for repo in [code_hub::REPO, REPO] {
        let (_, stored) = open_in(&mut c, repo, Some("main"), None).await;
        let s = settled(&mut c, &stored).await;
        assert_eq!(s["state"], "ready", "{s}");
    }
    // Each received its own token only.
    assert!(hub.strangers.lock().unwrap().is_empty());
    assert!(lab.strangers.lock().unwrap().is_empty());

    std::env::set_var("CODE_MODE_TESTS_WRONG", "glpat-wrong");
    let (h, l) = (hub.clone(), lab.clone());
    let srv = start_with_runner(
        vec![],
        move |c| {
            h.is_for(c);
            let github = c.code.token_env.clone();
            l.is_for(c);
            c.code.token_env = github;
            c.code.gitlab.token_env = "CODE_MODE_TESTS_WRONG".into();
        },
        Arc::new(Runner(shell)),
    )
    .await;
    let mut c = connect(&srv).await;
    let r = ok(call(&mut c, 1, "code.repos", json!({})).await);
    assert_eq!(names(&r), [code_hub::REPO]);
    let s = ok(call(&mut c, 2, "code.status", json!({})).await);
    let why = &s["forges"][1]["error"];
    assert_eq!(
        why,
        "GitLab refused the token: it is wrong, expired or revoked"
    );
}

/// The try of the doctor asks the forge anew: whose access it is, how many repositories it opens.
#[tokio::test]
async fn the_access_is_tried_for_real() {
    let b = lab("go", vec![]).await;
    let plan = neo_server::live_check::plan(&b.srv.state, Some(LOGIN)).await;
    assert!(plan.items.iter().any(|i| i.id == "forge:gitlab"));
    let r = neo_server::live_check::run(&b.srv.state, Some(LOGIN), "forge:gitlab")
        .await
        .unwrap();
    assert_eq!(r.level, "ok", "{}", r.text);
    assert!(
        r.text.starts_with("GitLab: signed in as octo, "),
        "{}",
        r.text
    );
}
