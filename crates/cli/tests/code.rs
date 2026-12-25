//! `/code` end to end: the three choices typed in the terminal, the session in its clone, the push, the pull
//! request and the end. The GitHub and the runner are those of the server's own tests.
#![cfg(target_os = "linux")]

#[path = "../../server/tests/code_hub/mod.rs"]
mod code_hub;

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use code_hub::*;
use neo_cli::chat::{Chat, ChatOpts, TurnEnd};
use neo_cli::engine::Engine;
use neo_cli::render::sink;
use neo_cli::repl;
use neo_cli::term::{Input, Terminal};
use neo_store::config::Config;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::daemon::server::{serve, ServerCaps};
use serde_json::json;

const SECRET: &str = "s3cr3t-Of-The-Shop+42/x";

/// A terminal whose lines are written in advance; no menu, so every choice is typed.
#[derive(Default)]
struct Typed {
    lines: Mutex<VecDeque<String>>,
    seen: Mutex<String>,
}

#[async_trait]
impl Terminal for Typed {
    fn interactive(&self) -> bool {
        true
    }
    async fn read_line(&self, prompt: &str, _history: bool) -> Input {
        self.say(&format!("{prompt}\n"));
        let next = self.lines.lock().unwrap().pop_front();
        next.map_or(Input::Eof, Input::Line)
    }
    fn say(&self, text: &str) {
        self.seen.lock().unwrap().push_str(text);
    }
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Bench {
    hub: Arc<Hub>,
    shell: Arc<Shell>,
    term: Arc<Typed>,
    err: Buf,
    chat: Chat,
    _dir: tempfile::TempDir,
}

impl Bench {
    async fn new(script: Vec<Scripted>) -> Bench {
        Bench::on(Hub::start().await, script).await
    }

    async fn on(hub: Arc<Hub>, script: Vec<Scripted>) -> Bench {
        std::env::set_var(TOKEN_ENV, TOKEN);
        std::env::set_var(gitlab::TOKEN_ENV, gitlab::TOKEN);
        std::env::set_var("NEO_VAULT_KEY", VAULT_KEY);
        let dir = tempfile::Builder::new().prefix("hc").tempdir().unwrap();
        let shell = Shell::new(&dir.path().join("ws"));
        let socket = dir.path().join("t.sock");
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(serve(
            listener,
            Arc::new(Runner(shell.clone())),
            ServerCaps::default(),
        ));
        let fake = FakeLlm::start(script);
        let mut cfg = Config::default_for(dir.path());
        cfg.llm.base_url = format!("{}/v1", fake.base_url);
        cfg.llm.model = "fake-model".into();
        cfg.tools.enabled = true;
        cfg.tools.socket = socket;
        hub.is_for(&mut cfg);
        let term = Arc::new(Typed::default());
        let engine = Engine::with_config(cfg, dir.path(), term.clone())
            .await
            .unwrap();
        let err = Buf::default();
        let opts = ChatOpts {
            yolo: true,
            ..ChatOpts::default()
        };
        let out = sink(Buf::default());
        let chat = Chat::start(Arc::new(engine), term.clone(), out, sink(err.clone()), opts);
        let chat = chat.await.unwrap();
        // The model answers for as long as the test runs.
        std::mem::forget(fake);
        Bench {
            hub,
            shell,
            term,
            err,
            chat,
            _dir: dir,
        }
    }

    /// Types a command, then `answers`; what the terminal showed since.
    async fn types(&mut self, command: &str, answers: &[&str]) -> String {
        {
            let mut lines = self.term.lines.lock().unwrap();
            assert!(lines.is_empty(), "nobody asked for {lines:?}");
            lines.extend(answers.iter().map(|a| (*a).to_owned()));
        }
        self.term.seen.lock().unwrap().clear();
        self.err.0.lock().unwrap().clear();
        repl::command(&mut self.chat, command).await.unwrap();
        self.shown()
    }

    fn shown(&self) -> String {
        let err = String::from_utf8_lossy(&self.err.0.lock().unwrap()).into_owned();
        self.term.seen.lock().unwrap().clone() + &err
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn from_the_three_choices_to_the_end_of_the_session() {
    let work = "echo two >> f1.txt; git add -A; git commit -q -m 'the work'; echo three > left.txt; echo \"$API_KEY\"";
    let call = ScriptedToolCall {
        id: "c1".into(),
        name: "terminal".into(),
        args_json: json!({"command": work}).to_string(),
    };
    let done = Scripted::Text(vec!["done".into()]);
    let mut b = Bench::new(vec![Scripted::ToolCalls(vec![call]), done]).await;
    let plain = b.chat.session.id.clone();

    // Repository by its name, branch by its number, an environment made on the spot.
    let answers = [
        "acme/app",
        "1",
        "new environment",
        "Shop",
        "2",
        "@npm",
        "MODE=test",
        "",
        "API_KEY",
        SECRET,
        "",
        "echo ready > .neo-setup",
        "",
    ];
    let seen = b.types("/code", &answers).await;
    for step in ["Repository", "Branch", "Environment", "3/3"] {
        assert!(seen.contains(step), "{step}: {seen}");
    }
    assert!(seen.contains("acme/app is cloned, on neo/"), "{seen}");
    assert_ne!(b.chat.session.id, plain);
    let clone = b.shell.clone_dir();
    assert!(clone.join(".neo-setup").exists());
    let made = &b.shell.setups()[0]["envk"]["vars"];
    assert_eq!(
        (&made["MODE"], &made["API_KEY"]),
        (&json!("test"), &json!(SECRET))
    );

    let end = b.chat.send_with("go", Default::default()).await.unwrap();
    assert!(matches!(end, TurnEnd::Completed { .. }), "{end:?}");
    assert!(!b.shown().contains(SECRET));

    let seen = b.types("/code", &[]).await;
    assert!(
        seen.contains("1 file not committed, 1 commit not pushed"),
        "{seen}"
    );
    assert!(
        seen.contains("f1.txt") && seen.contains("environment Shop"),
        "{seen}"
    );
    let seen = b.types("/code diff f1.txt", &[]).await;
    assert!(seen.contains("+two"), "{seen}");

    // Ending would lose work: it is asked, and by default nothing is lost.
    let seen = b.types("/code end", &["3"]).await;
    assert!(
        seen.contains("not on GitHub yet") && clone.exists(),
        "{seen}"
    );

    let seen = b.types("/code pr Two lines", &[]).await;
    assert!(seen.contains("pull request"), "{seen}");
    assert_eq!(b.hub.pulls.lock().unwrap()[0]["title"], "Two lines");
    let seen = b.types("/code status", &[]).await;
    assert!(seen.contains("everything is on GitHub"), "{seen}");

    // Following it only sets the flag: the server does the looks.
    let seen = b.types("/code watch auto", &[]).await;
    assert!(seen.contains("followed until it is merged"), "{seen}");
    let seen = b.types("/code status", &[]).await;
    assert!(seen.contains("follow-up"), "{seen}");
    let seen = b.types("/code watch off", &[]).await;
    assert!(seen.contains("no longer followed"), "{seen}");

    let seen = b.types("/code end", &[]).await;
    assert!(seen.contains("its folder is destroyed"), "{seen}");
    b.shell.left(0).await;
    let seen = b.types("/code end", &[]).await;
    assert!(seen.contains("not a code session"), "{seen}");
    // The environment is what stays.
    let seen = b.types("/code env", &[]).await;
    assert!(seen.contains("Shop") && seen.contains("1 secret"), "{seen}");
    assert!(b.types("/code env rm shop", &[]).await.contains("deleted"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_choice_given_on_the_line_is_not_asked_and_giving_up_starts_nothing() {
    let mut b = Bench::new(vec![]).await;
    let plain = b.chat.session.id.clone();
    let seen = b.types("/code acme/app nowhere default", &[]).await;
    assert!(seen.contains("has no branch nowhere"), "{seen}");
    let seen = b.types("/code acme/app", &[]).await;
    assert!(
        seen.contains("nothing started") && !seen.contains("Repository"),
        "{seen}"
    );
    assert_eq!(b.chat.session.id, plain);
    let seen = b.types("/code acme/app feature default", &[]).await;
    assert!(seen.contains("cloned, on feature"), "{seen}");
    // The prompt says where one is.
    let id = b.chat.session.id.0.clone();
    assert_eq!(
        neo_cli::code::current(&b.chat).await.unwrap().session_id,
        id
    );
    let seen = b.types("/code end", &[]).await;
    assert!(seen.contains("its folder is destroyed"), "{seen}");
    assert!(b
        .types("/code list", &[])
        .await
        .contains("no open code session"));
    assert!(b
        .types("/code what", &[])
        .await
        .contains("/code [owner/name"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gitlab_repository_ends_in_a_merge_request() {
    let work = "echo two >> f1.txt; git add -A; git commit -q -m 'the work'";
    let call = ScriptedToolCall {
        id: "c1".into(),
        name: "terminal".into(),
        args_json: json!({"command": work}).to_string(),
    };
    let done = Scripted::Text(vec!["done".into()]);
    let script = vec![Scripted::ToolCalls(vec![call]), done];
    let mut b = Bench::on(Hub::start_gitlab().await, script).await;
    // As GitLab writes it, without the mark of the forge.
    let seen = b
        .types("/code", &["acme/shop/app", "main", "default"])
        .await;
    assert!(
        seen.contains("GitLab acme/shop/app is cloned, on neo/")
            && seen.contains("opens a merge request"),
        "{seen}"
    );
    b.chat.send_with("go", Default::default()).await.unwrap();
    let seen = b.types("/code end", &["3"]).await;
    assert!(seen.contains("not on GitLab yet"), "{seen}");
    let seen = b.types("/code pr Two lines", &[]).await;
    assert!(
        seen.contains("merge request") && seen.contains("/-/merge_requests/1"),
        "{seen}"
    );
    let seen = b.types("/code status", &[]).await;
    assert!(
        seen.contains("everything is on GitLab") && !seen.contains("GitHub"),
        "{seen}"
    );
    assert!(b.types("/code login nowhere", &[]).await.contains("gitlab"));
    let seen = b.types("/code login gitlab", &[]).await;
    assert!(seen.contains("client_id"), "{seen}");
    let seen = b.types("/code end", &[]).await;
    assert!(seen.contains("its folder is destroyed"), "{seen}");
    let line = format!("/code {} feature default", gitlab::REPO);
    let seen = b.types(&line, &[]).await;
    assert!(seen.contains("cloned, on feature"), "{seen}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pull_request_is_reviewed_and_the_draft_sent_after_a_yes() {
    let hub = Hub::start().await;
    hub.stranger("f1.txt", "one\ntwo\nthree\n");
    {
        let mut talk = hub.talk.lock().unwrap();
        talk["files"] =
            json!([{"filename": "f1.txt", "patch": "@@ -1 +1,3 @@\n one\n+two\n+three"}]);
        talk["pull"] = json!({"title": "Add two", "user": {"login": "eve"}});
        talk["checks"] = json!([]);
        let open =
            json!({"number": 1, "title": "Add two", "user": {"login": "eve"}, "draft": false});
        hub.pulls.lock().unwrap().push(open);
    }
    let call = ScriptedToolCall {
        id: "c1".into(),
        name: "review_comments".into(),
        args_json: json!({"comments": [
            {"path": "f1.txt", "line": 2, "body": "Why \u{1b}[2Jtwo?"},
            {"path": "f1.txt", "line": 3, "body": "And three?"},
        ]})
        .to_string(),
    };
    let done = Scripted::Text(vec!["done".into()]);
    let mut b = Bench::on(hub, vec![Scripted::ToolCalls(vec![call]), done]).await;
    b.term.lines.lock().unwrap().push_back("1".into());
    // Chosen among the open ones: what the prompt sends then.
    let ask = neo_cli::code::review(&mut b.chat, "acme/app")
        .await
        .unwrap();
    assert_eq!(ask.as_deref(), Some("Review this pull request."));
    let seen = b.shown();
    assert!(seen.contains("acme/app is cloned, on review/1"), "{seen}");
    b.chat.send_with("go", Default::default()).await.unwrap();

    let seen = b.types("/code comments", &[]).await;
    assert!(seen.contains("f1.txt:2") && seen.contains("+two"), "{seen}");
    assert!(
        seen.contains("two?") && !seen.contains("\u{1b}[2J"),
        "{seen}"
    );
    let seen = b.types("/code comments rm 2", &[]).await;
    assert!(!seen.contains("And three?"), "{seen}");
    assert!(b.types("/code push", &[]).await.contains("does not push"));

    let seen = b.types("/code send", &["n"]).await;
    assert!(seen.contains("nothing is sent"), "{seen}");
    assert!(b.hub.answers.lock().unwrap().is_empty());
    let seen = b.types("/code send", &["y"]).await;
    assert!(seen.contains("sent on pull request #1"), "{seen}");
    let answers = b.hub.answers.lock().unwrap().clone();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].0, "pulls/1/reviews");
    assert!(!answers[0].1.contains("And three?"), "{answers:?}");
}
