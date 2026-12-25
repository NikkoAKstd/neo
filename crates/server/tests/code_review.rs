//! A code session that reviews the pull request of someone else: the agent writes a draft, the person sends it.
#![cfg(target_os = "linux")]

mod a4w;
mod code_bench;
mod code_hub;
mod support;

use code_bench::*;
use code_hub::{gitlab, Hub, REPO};
use serde_json::{json, Value};
use support::*;

const FIRST: &str = "@@ -1 +1,3 @@\n one\n+two\n+three";
/// The same after another commit: `two` went one line down, `three` is gone.
const SECOND: &str = "@@ -1 +1,3 @@\n+zero\n one\n+two";

fn draft() -> Value {
    json!({
        "comments": [
            {"path": "f1.txt", "line": 2, "body": "Why two?"},
            {"path": "f1.txt", "line": 3, "body": "And three?"},
            {"path": "f1.txt", "line": 40, "body": "Not in the diff"},
            {"path": "f2.txt", "line": 1, "body": "Not in the pull request"},
        ],
    })
}

fn reading() -> Vec<neo_testkit::Scripted> {
    vec![
        tool_call("a", "code_review", json!({})),
        tool_call("b", "code_review", json!({"file": "f1.txt"})),
        tool_call("c", "review_comments", draft()),
        tool_call("d", "code_remote", json!({"action": "push"})),
        text("done"),
    ]
}

/// Opens the review of the pull request 1, as a person names it.
async fn review_of(c: &mut Client, code: Value) -> (String, String) {
    let r = ok(call(c, 1, "session.create", json!({"code": code})).await);
    let id = |k: &str| r[k].as_str().unwrap().to_owned();
    (id("session_id"), id("stored_session_id"))
}

async fn read(c: &mut Client, id: &str) -> Value {
    let r = ok(call(c, 3, "code.review", json!({"session_id": id})).await);
    r["review"].clone()
}

fn error(r: &Value) -> &str {
    r["error"]["message"].as_str().unwrap_or("")
}

#[tokio::test]
async fn the_agent_drafts_line_by_line_and_only_the_person_sends() {
    let hub = Hub::start().await;
    let sha = hub.stranger("f1.txt", "one\ntwo\nthree\n");
    {
        let mut talk = hub.talk.lock().unwrap();
        talk["files"] = json!([{"filename": "f1.txt", "status": "modified", "patch": FIRST}]);
        talk["pull"] =
            json!({"title": "Add two", "body": "Counts further.", "user": {"login": "eve"}});
        talk["checks"] = json!([]);
    }
    let mut script = reading();
    script.extend([
        tool_call(
            "e",
            "review_comments",
            json!({"comments": [{"path": "f1.txt", "line": 3, "body": "Again two"}]}),
        ),
        text("done"),
    ]);
    let b = bench_on(hub, "go", script).await;
    let mut c = connect(&b.srv).await;
    let e = json!({"name": "Shop", "variables": {"MODE": "test"}, "secrets": {"API_KEY": "s3cr3t-Of-The-Shop"},
        "setup": "touch .neo-setup"});
    let e = ok(call(&mut c, 1, "code.environment.save", e).await);
    let env = &e["environment"]["id"];

    let bad = json!({"code": {"repo": REPO, "pull": "twelve"}});
    let bad = call(&mut c, 1, "session.create", bad).await;
    assert!(error(&bad).contains("by its address"), "{bad}");
    let url = format!("http://{}/acme/app/pull/1/files", b.hub.addr);
    let (rt, stored) = review_of(&mut c, json!({"pull": url, "environment": env})).await;
    let s = settled(&mut c, &stored).await;
    assert_eq!(
        (&s["state"], &s["detail"]),
        (&json!("ready"), &json!("")),
        "{s}"
    );
    assert_eq!(
        (&s["repo"], &s["base_branch"], &s["work_branch"]),
        (&json!(REPO), &json!("main"), &json!("review/1"))
    );
    assert_eq!(s["review"]["author"], "eve");
    let rec = neo_store::SessionId(stored.clone());
    let rec = b.srv.state.store.get_session(&rec).await.unwrap();
    assert_eq!(rec.title.as_deref(), Some("Add two"));
    assert_eq!(s["can_watch"], false);
    let clone = b.shell.clone_dir();
    let head = |dir: &std::path::Path| code_hub::git(dir, &["rev-parse", "HEAD"]);
    assert_eq!(head(&clone), sha);
    // Written by a stranger: the set-up script does not run on it.
    assert!(!clone.join(".neo-setup").exists());

    let (results, cards) = turn(&mut c, &rt).await;
    assert!(cards.is_empty(), "{cards:?}");
    let told = results[0].to_string();
    for shown in ["Add two", "By eve", "Counts further.", "f1.txt +2 -0"] {
        assert!(told.contains(shown), "{shown}: {told}");
    }
    assert!(results[1].to_string().contains("2 +two"), "{}", results[1]);
    let drafted = results[2].to_string();
    for shown in [
        "f1.txt:40: NOT added, this line is not in the diff; lines shown: 1-3",
        "f2.txt:1: NOT added",
        "[1] f1.txt:2: Why two?",
    ] {
        assert!(drafted.contains(shown), "{shown}: {drafted}");
    }
    // It has nothing that writes on GitHub.
    assert!(b.hub.answers.lock().unwrap().is_empty());
    let sent = serde_json::to_value(b.srv.fake.requests()).unwrap();
    let tools = sent[0]["tools"].to_string();
    assert!(!tools.contains("\"code_remote\"") && tools.contains("\"review_comments\""));
    for (method, p) in [
        ("code.push", json!({"session_id": stored})),
        (
            "code.pull_request",
            json!({"session_id": stored, "title": "x"}),
        ),
        ("code.watch", json!({"session_id": stored, "on": true})),
    ] {
        let r = call(&mut c, 4, method, p).await;
        assert!(error(&r).contains("it does not push"), "{method}: {r}");
    }

    // The author pushes: the folder follows, and so does the draft.
    let sha = b.hub.stranger("f1.txt", "zero\none\ntwo\n");
    b.hub.talk.lock().unwrap()["files"][0]["patch"] = json!(SECOND);
    let (results, _) = turn(&mut c, &rt).await;
    let drafted = results[0].to_string();
    assert!(drafted.contains("has new commits"), "{drafted}");
    assert_eq!(head(&clone), sha);
    let r = read(&mut c, &stored).await;
    assert_eq!(r["summary"], "`f1.txt:3`: And three?");
    assert_eq!(r["comments"][0]["place"], "f1.txt:3", "{r}");
    assert_eq!(
        r["comments"][0]["excerpt"],
        json!(["+zero", " one", "+two"])
    );
    assert_eq!(r["comments"][1]["id"], 2);

    // The person rewrites one, removes the other, and sends.
    let p = json!({"session_id": stored, "summary": "", "comments": [{"id": 1, "body": "Why two, and not 2?"}], "removed": [2]});
    let r = ok(call(&mut c, 5, "code.review.send", p.clone()).await);
    assert_eq!(r["sent"], 1);
    let answers = b.hub.answers.lock().unwrap().clone();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, "pulls/1/reviews");
    let posted: Value = serde_json::from_str(&answers[0].1).unwrap();
    assert_eq!(
        posted,
        json!({"commit_id": sha, "event": "COMMENT", "comments": [
            {"path": "f1.txt", "line": 3, "side": "RIGHT", "body": "Why two, and not 2?"}]})
    );
    // Not twice.
    let again = call(&mut c, 6, "code.review.send", p).await;
    assert!(error(&again).contains("nothing to send"), "{again}");
    let s = state(&mut c, &stored).await;
    assert_eq!(s["review"]["ready"], false);
    assert!(s["review"]["sent_at"].as_f64().unwrap() > 0.0);
    // Nothing to push: it ends without a question.
    b.srv
        .state
        .sessions
        .archive_code(&stored, false)
        .await
        .unwrap();
    b.shell.left(0).await;
}

#[tokio::test]
async fn the_commands_of_a_review_have_no_secret_and_a_home_of_their_own() {
    use neo_tools::proxy::EnvScope;
    let hub = Hub::start().await;
    hub.stranger("f1.txt", "one\ntwo\n");
    let b = bench_on(hub, "go", vec![]).await;
    let mut c = connect(&b.srv).await;
    let e = json!({"name": "Shop", "variables": {"MODE": "test"}, "secrets": {"API_KEY": "s3cr3t-Of-The-Shop"}});
    let e = ok(call(&mut c, 1, "code.environment.save", e).await);
    let env = &e["environment"]["id"];
    let state = &b.srv.state;
    let secrets = state.secrets.clone();
    let envs =
        neo_server::envs::ProjectEnvs::with_projects(state.store.clone(), true, Some(secrets));
    let (_, own) = open(&mut c, None, env.as_str()).await;
    settled(&mut c, &own).await;
    let choice = envs.choice(&own).await.unwrap();
    assert!(choice.vars.contains_key("API_KEY"));
    let code = json!({"repo": REPO, "pull": 1, "environment": env});
    let (_, stored) = review_of(&mut c, code).await;
    settled(&mut c, &stored).await;
    let choice = envs.choice(&stored).await.unwrap();
    assert_eq!(
        choice.vars.into_iter().collect::<Vec<_>>(),
        [("MODE".to_owned(), "test".to_owned())]
    );
    assert_ne!(choice.workspace.as_deref(), env.as_str());
}

#[tokio::test]
async fn on_gitlab_what_went_before_a_refusal_is_not_sent_again() {
    let hub = Hub::start_gitlab().await;
    let sha = hub.stranger("f1.txt", "one\ntwo\nthree\n");
    {
        let mut talk = hub.talk.lock().unwrap();
        talk["diffs"] = json!([{"old_path": "f1.txt", "new_path": "f1.txt", "diff": FIRST}]);
        talk["pull"] =
            json!({"title": "Add two", "description": "Counts.", "author": gitlab::author("eve")});
        talk["refuses"] = json!(3);
    }
    let b = bench_on(hub, "go", reading()).await;
    b.hub
        .pulls
        .lock()
        .unwrap()
        .push(json!({"iid": 1, "title": "Add two", "draft": false,
        "author": gitlab::author("eve")}));
    let mut c = connect(&b.srv).await;
    let l = ok(call(&mut c, 1, "code.pulls", json!({"repo": gitlab::REPO})).await);
    assert_eq!(
        l["pulls"],
        json!([{"number": 1, "title": "Add two", "author": "eve", "draft": false}])
    );
    let (rt, stored) = review_of(&mut c, json!({"pull": format!("{}!1", gitlab::REPO)})).await;
    let s = settled(&mut c, &stored).await;
    assert_eq!(s["state"], "ready", "{s}");
    let (results, _) = turn(&mut c, &rt).await;
    assert!(results[0].to_string().contains("By eve"), "{}", results[0]);

    let p = json!({"session_id": stored, "summary": "Thanks", "comments": [
        {"id": 1, "body": "Why two?"}, {"id": 2, "body": "And three?"}]});
    let r = call(&mut c, 5, "code.review.send", p.clone()).await;
    assert!(!error(&r).is_empty(), "{r}");
    let left = read(&mut c, &stored).await;
    assert_eq!(left["comments"].as_array().unwrap().len(), 1, "{left}");
    assert_eq!(
        (&left["comments"][0]["id"], &left["summary"]),
        (&json!(2), &json!("Thanks"))
    );
    b.hub.talk.lock().unwrap()["refuses"] = Value::Null;
    // The screen still shows both: the first is not in the draft any more.
    let r = ok(call(&mut c, 6, "code.review.send", p).await);
    assert_eq!(r["sent"], 1);
    let answers = b.hub.answers.lock().unwrap().clone();
    let paths: Vec<&str> = answers.iter().map(|a| a.0.as_str()).collect();
    let on_line = "merge_requests/1/discussions";
    // The refused one is in the list of what was asked only when it was accepted.
    assert_eq!(paths, [on_line, on_line, "merge_requests/1/notes"]);
    let first: Value = serde_json::from_str(&answers[0].1).unwrap();
    assert_eq!(
        first["position"],
        json!({"position_type": "text", "base_sha": "b", "start_sha": "b",
        "head_sha": sha, "old_path": "f1.txt", "new_path": "f1.txt", "new_line": 2})
    );
}
