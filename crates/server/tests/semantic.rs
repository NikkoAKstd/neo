//! The search by meaning, over the real reading of the documents and a model made of a few ideas.
#![cfg(unix)]

mod support;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use http_body_util::BodyExt;
use neo_core::roots::{RootMode, RootSpec};
use neo_server::semantic::{Documents, Semantic};
use neo_store::config::{Config, ProviderEntry};
use neo_store::semantic_config::SemanticSettings;
use neo_store::{NewSession, SemanticDoc, SessionId, Store};
use neo_tools::client::WorkspaceRoute;
use neo_tools::daemon::files::{run_file_tool_in, take_grants};
use neo_tools::daemon::workspace::{HostRoots, Stop, WorkspaceRoot};
use neo_tools::proxy::ByMeaning;
use serde_json::{json, Value};
use support::LOGIN;
use tower::ServiceExt;

/// Words of one line mean the same thing.
const IDEAS: [&[&str]; 4] = [
    &["holiday", "leave", "vacation", "congés"],
    &["money", "invoice", "price"],
    &["printer", "paper"],
    &["dog", "kennel"],
];

#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Fine,
    Broken,
    Slow,
    Nonsense,
    /// Answers with longer vectors: another model behind the same name.
    Another,
}

#[derive(Clone)]
struct Model {
    url: String,
    /// Every text received, in order.
    seen: Arc<Mutex<Vec<String>>>,
    mood: Arc<Mutex<Mood>>,
    /// Requests answered before it breaks.
    left: Arc<Mutex<usize>>,
}

impl Model {
    async fn start() -> Model {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let m = Model {
            url: format!("http://{}/v1", listener.local_addr().unwrap()),
            seen: Arc::default(),
            mood: Arc::new(Mutex::new(Mood::Fine)),
            left: Arc::new(Mutex::new(usize::MAX)),
        };
        let me = m.clone();
        let app = Router::new().route("/v1/embeddings", post(move |b| me.clone().answer(b)));
        tokio::spawn(async move { axum::serve(listener, app).await });
        m
    }

    async fn answer(self, Json(body): Json<Value>) -> Response {
        let mood = *self.mood.lock().unwrap();
        let left = {
            let mut left = self.left.lock().unwrap();
            *left = left.saturating_sub(1);
            *left
        };
        if mood == Mood::Broken || left == 0 {
            return (StatusCode::INTERNAL_SERVER_ERROR, "the text was: secret").into_response();
        }
        if mood == Mood::Slow {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        if mood == Mood::Nonsense {
            return Json(json!({"data": [{"index": 7, "embedding": ["a"]}]})).into_response();
        }
        assert_eq!(body["model"], "ideas");
        let texts: Vec<String> = serde_json::from_value(body["input"].clone()).unwrap();
        let vector = |t: &String| {
            let t = t.to_lowercase();
            let mut v: Vec<f32> = IDEAS
                .iter()
                .map(|words| f32::from(u8::from(words.iter().any(|w| t.contains(w)))))
                .collect();
            v.push(0.1);
            if mood == Mood::Another {
                v.push(0.2);
            }
            v
        };
        let data: Vec<Value> = texts
            .iter()
            .enumerate()
            .map(|(i, t)| json!({"index": i, "embedding": vector(t)}))
            .collect();
        self.seen.lock().unwrap().extend(texts);
        Json(json!({"data": data, "usage": {"total_tokens": 100}})).into_response()
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }

    fn becomes(&self, mood: Mood) {
        *self.mood.lock().unwrap() = mood;
    }
}

/// The tools daemon, without its socket.
struct Daemon(WorkspaceRoot, Mutex<HashMap<String, String>>);

impl Daemon {
    fn run(&self, session: &str, args: Value) -> Result<String, String> {
        let mut args = args;
        let grants = take_grants(&mut args)?;
        let (stop, name) = (Stop::none(), "search_files");
        let o = run_file_tool_in(
            &self.0,
            session,
            name,
            args,
            200_000,
            &stop,
            grants.as_deref(),
        );
        if o.ok {
            Ok(o.content)
        } else {
            Err(o.content)
        }
    }
}

#[async_trait::async_trait]
impl Documents for Daemon {
    async fn ask(&self, session: &str, args: Value) -> Result<Value, String> {
        serde_json::from_str(&self.run(session, args)?).map_err(|e| e.to_string())
    }

    /// The workspace of the agent `default`, unless the test said another.
    async fn workspace(&self, session: &str) -> Option<WorkspaceRoute> {
        let keys = self.1.lock().unwrap();
        let key = keys.get(session).map_or("p_default", String::as_str);
        (key != "unknown").then(|| WorkspaceRoute {
            key: key.to_owned(),
            daemon: "default".into(),
            readonly: false,
        })
    }
}

struct Bench {
    dir: tempfile::TempDir,
    model: Model,
    daemon: Arc<Daemon>,
    store: Store,
    settings: SemanticSettings,
    semantic: Arc<Semantic>,
}

fn config(url: &str, settings: &SemanticSettings) -> Config {
    let mut c = Config {
        semantic: settings.clone(),
        ..Config::default()
    };
    let provider = ProviderEntry {
        base_url: url.into(),
        ..ProviderEntry::default()
    };
    c.providers.insert("ideas".into(), provider);
    c
}

fn settings() -> SemanticSettings {
    SemanticSettings {
        enabled: true,
        provider: "ideas".into(),
        model: "ideas".into(),
        timeout_ms: 500,
        usd_per_million: 2.0,
        ..SemanticSettings::default()
    }
}

impl Bench {
    async fn start() -> Bench {
        Bench::with(settings()).await
    }

    async fn with(settings: SemanticSettings) -> Bench {
        let dir = tempfile::tempdir().unwrap();
        for d in ["ws", "docs", "private"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        let spec = |name: &str| RootSpec {
            name: name.into(),
            path: dir.path().join(name).display().to_string(),
            mode: RootMode::Ro,
        };
        let ws = dir.path().join("ws");
        let (host, _) = HostRoots::open(&[spec("docs"), spec("private")], 10 << 20, Some(&ws));
        let ws = WorkspaceRoot::open(&ws, 10 << 20).unwrap();
        let daemon = Arc::new(Daemon(ws.with_host_roots(host), Mutex::default()));
        let model = Model::start().await;
        let store = Store::open(&dir.path().join("neo.db")).unwrap();
        let semantic = Bench::semantic(&dir, &model, &store, &daemon, &settings);
        Bench {
            dir,
            model,
            daemon,
            store,
            settings,
            semantic,
        }
    }

    fn semantic(
        dir: &tempfile::TempDir,
        model: &Model,
        store: &Store,
        daemon: &Arc<Daemon>,
        settings: &SemanticSettings,
    ) -> Arc<Semantic> {
        let config = Arc::new(config(&model.url, settings));
        let redact: neo_core::redact::RedactFn =
            Arc::new(|t: &str| neo_core::redact::redact_known(t, &["hunter2-hunter2".to_owned()]));
        let home = dir.path().to_path_buf();
        Semantic::new(config, home, store.clone(), daemon.clone(), redact).unwrap()
    }

    /// The server stops and starts again.
    fn restart(&mut self, tune: impl FnOnce(&mut SemanticSettings)) {
        tune(&mut self.settings);
        self.semantic = Bench::semantic(
            &self.dir,
            &self.model,
            &self.store,
            &self.daemon,
            &self.settings,
        );
    }

    async fn session(&self, owner: &str) -> String {
        let new = NewSession {
            model: "m".into(),
            system_prompt: String::new(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        };
        let id = self.store.create_session(new).await.unwrap().id;
        self.store.session_claim(&id, owner).await.unwrap();
        std::fs::create_dir(self.dir.path().join("ws").join(&id.0)).unwrap();
        id.0
    }

    fn file(&self, session: &str, name: &str) -> PathBuf {
        self.dir.path().join("ws").join(session).join(name)
    }

    fn write(&self, session: &str, name: &str, text: &str) {
        std::fs::write(self.file(session, name), text).unwrap();
    }

    async fn search_in(&self, session: &str, args: Value) -> (String, Option<String>) {
        let mut args = args;
        args["target"] = "documents".into();
        let said = self.semantic.rank(session, &mut args).await;
        (self.daemon.run(session, args).unwrap(), said)
    }

    async fn search(&self, session: &str, question: &str) -> (String, Option<String>) {
        self.search_in(session, json!({"pattern": question})).await
    }

    async fn status(&self) -> Value {
        self.semantic.status().await.unwrap()
    }
}

const LEAVE: &str = "Annual leave: 25 days a year.";

#[tokio::test]
async fn a_question_finds_what_it_means_once_indexed() {
    let b = Bench::start().await;
    let s = b.session("ann").await;
    b.write(&s, "rules.md", LEAVE);
    b.write(&s, "office.md", "The printer is on the second floor.");
    let (out, said) = b.search(&s, "holiday").await;
    assert!(out.starts_with("nothing about this"), "{out}");
    let said = said.unwrap();
    assert!(said.contains("2 of 2 documents"), "{said}");

    b.semantic.pass().await;
    let (out, said) = b.search(&s, "holiday").await;
    assert_eq!(said, None);
    assert!(out.find("rules.md") < out.find("office.md"), "{out}");
    assert!(out.contains("25 days"), "{out}");
    // A word of the text is still found by the word.
    let (out, _) = b.search(&s, "second floor").await;
    assert!(out.contains("1. [office.md]"), "{out}");

    let v = b.status().await;
    assert_eq!(
        (v["documents"].as_u64(), v["waiting"].as_u64()),
        (Some(2), Some(0))
    );
    assert_eq!(
        (&v["host"], &v["local"]),
        (&json!("127.0.0.1"), &json!(true))
    );
    // Spending: at the price given, under a name of its own.
    let spent = b.store.ledger_today(None).await.unwrap();
    let (name, spent) = &spent[0];
    assert_eq!(name, "ideas (search by meaning)");
    assert_eq!(spent.cost_nusd, spent.input * 2000);
    assert_eq!(v["tokens_today"], spent.input);
}

#[tokio::test]
async fn words_answer_when_the_model_does_not() {
    for (mood, why) in [
        (Mood::Broken, "HTTP 500"),
        (Mood::Slow, "did not answer in time"),
        (Mood::Nonsense, "something else than vectors"),
    ] {
        let b = Bench::start().await;
        let s = b.session("ann").await;
        b.write(&s, "rules.md", LEAVE);
        b.model.becomes(mood);
        let t = Instant::now();
        let (out, said) = b.search(&s, "annual leave").await;
        let said = said.unwrap();
        assert!(out.contains("25 days"), "{out}");
        assert!(
            said.contains("by words only") && said.contains(why),
            "{said}"
        );
        assert!(!said.contains("secret"), "{said}");
        // The next search does not wait for it again.
        let (_, said) = b.search(&s, "annual leave").await;
        assert!(said.unwrap().contains("a moment ago"));
        assert!(t.elapsed() < Duration::from_secs(3));
    }
}

#[tokio::test]
async fn a_search_sees_only_what_its_session_may_read() {
    let b = Bench::start().await;
    let (ann, bob) = (b.session("ann").await, b.session("bob").await);
    b.write(&ann, "ann.md", LEAVE);
    b.write(&bob, "bob.md", "Bob's vacation is in June.");
    std::fs::write(
        b.dir.path().join("private").join("pay.md"),
        "Leave paid in money.",
    )
    .unwrap();
    std::fs::write(
        b.dir.path().join("docs").join("open.md"),
        "Leave is asked for in writing.",
    )
    .unwrap();
    for s in [&ann, &bob] {
        b.search(s, "holiday").await;
    }
    let all = json!([{"name": "docs", "mode": "ro"}, {"name": "private", "mode": "ro"}]);
    let private = json!({"pattern": "holiday", "path": "@private", "hroots": all});
    b.search_in(&ann, private.clone()).await;
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 3);

    let (out, _) = b.search(&ann, "holiday").await;
    assert!(
        out.contains("ann.md") && !out.contains("bob.md") && !out.contains("pay.md"),
        "{out}"
    );
    let (out, _) = b.search(&bob, "holiday").await;
    assert!(out.contains("bob.md") && !out.contains("ann.md"), "{out}");
    let (out, _) = b.search_in(&ann, private.clone()).await;
    assert!(out.contains("pay.md"), "{out}");
    // Bob was not given that folder: indexed or not, it does not exist for him.
    let mut args = private;
    args["hroots"] = json!([{"name": "docs", "mode": "ro"}]);
    args["target"] = "documents".into();
    b.semantic.rank(&bob, &mut args).await;
    assert_eq!(args["near"].as_array().map_or(0, Vec::len), 0, "{args}");
    assert!(b.daemon.run(&bob, args).is_err());
}

#[tokio::test]
async fn what_changes_is_followed_and_what_goes_leaves_nothing() {
    let b = Bench::start().await;
    let s = b.session("ann").await;
    let long = |last: &str| format!("# One\n\n{}\n\n# Two\n\n{last}\n", "Leave. ".repeat(200));
    b.write(&s, "a.md", &long("The dog sleeps."));
    b.write(&s, "b.md", "The price of paper.");
    b.search(&s, "holiday").await;
    b.semantic.pass().await;
    let first = b.model.take().len();
    b.semantic.pass().await;
    assert_eq!(b.model.take().len(), 0, "nothing new, nothing sent");

    // One passage changed: only it is sent.
    b.write(&s, "a.md", &long("The kennel is closed today."));
    b.semantic.pass().await;
    let sent = b.model.take();
    assert!(first > 3 && sent.len() < first - 1, "{first} then {sent:?}");
    assert!(sent.iter().any(|t| t.contains("kennel")));
    assert_eq!(
        b.status().await["documents"],
        2,
        "the former version is gone"
    );

    std::fs::remove_file(b.file(&s, "b.md")).unwrap();
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 1);

    // The conversation goes, then an account.
    b.store.delete_session(&SessionId(s)).await.unwrap();
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 0);
    let s = b.session("bob").await;
    b.write(&s, "c.md", LEAVE);
    b.search(&s, "holiday").await;
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 1);
    b.store.purge_user("bob").await.unwrap();
    assert!(b.store.semantic_folders().await.unwrap().is_empty());
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 0);
}

/// Two passes in the same millisecond, or a clock set back between them: what is gone leaves all the same.
#[tokio::test]
async fn what_goes_leaves_whatever_the_clock_says() {
    let b = Bench::start().await;
    let hour = 3_600_000;
    for ahead in [0, 0, 0, 0, hour, 0] {
        let doc = SemanticDoc {
            identity: "gone".into(),
            dims: 2,
            ids: vec![0; 8],
            vectors: vec![1, 2],
            marked: false,
        };
        let mark = b.store.semantic_pass().await.unwrap() + ahead;
        let signature = settings().signature();
        let put = b.store.semantic_put(&signature, "", "gone", doc, mark);
        put.await.unwrap();
        assert!(b.store.semantic_pass().await.unwrap() > mark);
        assert_eq!(b.status().await["documents"], 1);
        b.semantic.pass().await;
        assert_eq!(b.status().await["documents"], 0);
    }
}

#[tokio::test]
async fn known_secrets_do_not_leave() {
    let b = Bench::start().await;
    let s = b.session("ann").await;
    b.write(
        &s,
        "a.md",
        "The safe opens with hunter2-hunter2, on leave or not.",
    );
    b.search(&s, "is hunter2-hunter2 the code of the holiday safe?")
        .await;
    b.semantic.pass().await;
    let sent = b.model.take();
    assert!(sent.len() >= 2, "{sent:?}");
    assert!(
        sent.iter().all(|t| !t.contains("hunter2-hunter2")),
        "{sent:?}"
    );
}

#[tokio::test]
async fn an_index_cut_short_goes_on_after_a_restart() {
    let mut b = Bench::start().await;
    let s = b.session("ann").await;
    for i in 0..12 {
        b.write(&s, &format!("d{i}.md"), &format!("Document {i}: leave."));
    }
    b.search(&s, "holiday").await;
    // It breaks after five more answers.
    *b.model.left.lock().unwrap() = 6;
    b.semantic.pass().await;
    let v = b.status().await;
    assert_eq!(
        (v["documents"].as_u64(), v["waiting"].as_u64()),
        (Some(5), Some(7))
    );
    assert!(v["problem"].as_str().unwrap().contains("HTTP 500"), "{v}");
    let before = b.model.take();

    *b.model.left.lock().unwrap() = usize::MAX;
    b.restart(|_| {});
    b.semantic.pass().await;
    let v = b.status().await;
    assert_eq!(
        (v["documents"].as_u64(), v["waiting"].as_u64()),
        (Some(12), Some(0))
    );
    let after = b.model.take();
    assert_eq!(after.len(), 7);
    assert!(after.iter().all(|t| !before.contains(t)), "sent twice");
}

#[tokio::test]
async fn another_model_makes_the_index_again() {
    let mut b = Bench::start().await;
    let s = b.session("ann").await;
    b.write(&s, "a.md", LEAVE);
    b.search(&s, "holiday").await;
    b.semantic.pass().await;
    // Behind the same name: seen at the first search, whose words answer.
    b.model.becomes(Mood::Another);
    let (_, said) = b.search(&s, "holiday").await;
    assert!(said.unwrap().contains("not indexed"));
    b.semantic.pass().await;
    let (out, said) = b.search(&s, "holiday").await;
    assert!(said.is_none() && out.contains("a.md"), "{out}");
    // Another setting: the former vectors are of no use to it.
    b.restart(|s| s.document_prefix = "passage: ".into());
    let (_, said) = b.search(&s, "holiday").await;
    assert!(said.unwrap().contains("not indexed"));
    b.model.take();
    b.semantic.pass().await;
    assert!(b.model.take()[0].starts_with("passage: Annual"));
}

#[tokio::test]
async fn it_stops_at_its_budget_and_when_paused() {
    let mut b = Bench::with(SemanticSettings {
        // A search costs 100 here, then each document.
        max_tokens_per_day: 300,
        ..settings()
    })
    .await;
    let s = b.session("ann").await;
    for i in 0..4 {
        b.write(&s, &format!("d{i}.md"), &format!("Document {i}: leave."));
    }
    b.search(&s, "holiday").await;
    b.semantic.pass().await;
    let v = b.status().await;
    assert_eq!(
        (v["documents"].as_u64(), v["waiting"].as_u64()),
        (Some(2), Some(2))
    );
    assert_eq!(v["budget_reached"], true);

    b.restart(|s| s.max_tokens_per_day = 0);
    b.semantic.pause(true).await.unwrap();
    b.semantic.pass().await;
    let v = b.status().await;
    assert_eq!(
        (v["documents"].as_u64(), v["paused"].as_bool()),
        (Some(2), Some(true))
    );
    // What is indexed still answers.
    let (out, said) = b.search(&s, "holiday").await;
    assert!(out.contains("leave") && said.unwrap().contains("2 of 4"));
    b.semantic.pause(false).await.unwrap();
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 4);
}

#[tokio::test]
async fn nothing_leaves_for_a_machine_that_was_not_named() {
    let b = Bench::start().await;
    let ask = |url: &str, send_to: &str| {
        let s = SemanticSettings {
            send_to: send_to.into(),
            ..settings()
        };
        let config = Arc::new(config(url, &s));
        let redact: neo_core::redact::RedactFn = Arc::new(str::to_owned);
        let home = b.dir.path().to_path_buf();
        Semantic::new(config, home, b.store.clone(), b.daemon.clone(), redact).unwrap()
    };
    for (url, send_to) in [
        ("https://models.example.com/v1", ""),
        ("https://models.example.com/v1", "example.com"),
        ("http://192.168.1.9:11434/v1", ""),
        ("http://localhost.example.com/v1", "localhost"),
    ] {
        let s = ask(url, send_to);
        let v = s.status().await.unwrap();
        let why = v["problem"].as_str().unwrap();
        assert!(
            why.contains("semantic.send_to") && v["host"].is_null(),
            "{v}"
        );
        let mut args = json!({"target": "documents", "pattern": "holiday"});
        let said = s.rank("fs-host", &mut args).await.unwrap();
        assert!(said.contains("semantic.send_to"), "{said}");
    }
    let v = ask("https://models.example.com/v1", "Models.example.com")
        .status()
        .await
        .unwrap();
    assert_eq!(
        (&v["host"], &v["local"]),
        (&json!("models.example.com"), &json!(false))
    );
    for url in [
        "http://localhost:1/v1",
        "http://[::1]:1/v1",
        "http://127.0.0.2/v1",
    ] {
        assert_eq!(ask(url, "").status().await.unwrap()["local"], true, "{url}");
    }
}

/// The words that must never reach the model in the tests below.
const KEPT: &str = "Vacation of the board: the dog stays.";

fn excluding(tune: impl FnOnce(&mut SemanticSettings)) -> SemanticSettings {
    let mut s = settings();
    tune(&mut s);
    s
}

#[tokio::test]
async fn what_is_excluded_is_neither_sent_nor_indexed_nor_found_by_meaning() {
    let b = Bench::with(excluding(|s| {
        s.exclude = vec!["*.csv".into(), "hr/".into(), "@private".into()];
    }))
    .await;
    let s = b.session("ann").await;
    b.write(&s, "rules.md", LEAVE);
    b.write(&s, "board.csv", KEPT);
    std::fs::create_dir_all(b.file(&s, "x/HR/deep")).unwrap();
    b.write(&s, "x/HR/deep/board.md", KEPT);
    std::fs::write(b.dir.path().join("private").join("board.md"), KEPT).unwrap();

    let grants = json!([{"name": "private", "mode": "ro"}]);
    // Whatever the way in.
    for path in [
        ".",
        "x",
        "x/HR",
        "./x/HR/deep",
        "x/../x/HR",
        "@workspace/x/HR",
        "x/HR/deep/board.md",
    ] {
        b.search_in(&s, json!({"pattern": "holiday", "path": path}))
            .await;
    }
    let private = json!({"pattern": "holiday", "path": "@private", "hroots": grants});
    let asked = b.model.take().len();
    let (_, said) = b.search_in(&s, private).await;
    assert!(said
        .unwrap()
        .contains("1 document the administrator keeps out"));
    assert_eq!(asked, 1, "only the question over something to compare");
    assert!(
        b.model.take().is_empty(),
        "nothing there: not even the question"
    );

    b.semantic.pass().await;
    let sent = b.model.take();
    assert_eq!(sent, [LEAVE], "{sent:?}");
    let v = b.status().await;
    assert_eq!(
        (&v["documents"], &v["left_out"]),
        (&json!(1), &json!(3)),
        "{v}"
    );
    assert!(v["looked_at"].as_i64() > Some(0));
    assert_eq!(v["scope"]["exclude"][1], "hr/");

    let mut args = json!({"target": "documents", "pattern": "holiday"});
    let said = b.semantic.rank(&s, &mut args).await.unwrap();
    assert!(
        said.contains("2 documents the administrator keeps out"),
        "{said}"
    );
    assert!(!said.contains("board") && !said.contains("HR"), "{said}");
    let out = b.daemon.run(&s, args).unwrap();
    assert!(out.contains("rules.md") && !out.contains("board"), "{out}");
    // The words stay on this machine: they still find it.
    let (out, _) = b.search(&s, "board").await;
    assert!(out.contains("board.csv"), "{out}");
}

#[tokio::test]
async fn an_exclusion_takes_out_what_was_indexed() {
    let mut b = Bench::start().await;
    let s = b.session("ann").await;
    b.write(&s, "rules.md", LEAVE);
    b.write(&s, "board.md", KEPT);
    b.search(&s, "holiday").await;
    // A folder that does not answer keeps the index from being swept: what is excluded goes all the same.
    b.search_in(&s, json!({"pattern": "holiday"})).await;
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 2);
    b.model.take();
    let lost = neo_store::SemanticFolder {
        session: "fs-host".into(),
        path: "@away".into(),
        grants: None,
    };
    b.store.semantic_folder_used(lost).await.unwrap();

    b.restart(|s| s.exclude = vec!["board.*".into()]);
    // Before the first pass too.
    let mut args = json!({"target": "documents", "pattern": "holiday"});
    b.semantic.rank(&s, &mut args).await;
    assert_eq!(args["near"].as_array().unwrap().len(), 1, "{args}");
    b.model.take();
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 1);
    assert!(b.model.take().is_empty(), "what stays is not sent again");

    // No longer excluded: it is indexed again.
    b.restart(|s| s.exclude.clear());
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 2);
    assert_eq!(b.model.take(), [KEPT]);
}

#[tokio::test]
async fn an_excluded_workspace_sends_nothing() {
    let b = Bench::with(excluding(|s| {
        s.exclude_workspaces = vec!["Legal".into()];
    }))
    .await;
    let (open, legal, lost) = (
        b.session("ann").await,
        b.session("ann").await,
        b.session("ann").await,
    );
    {
        let mut keys = b.daemon.1.lock().unwrap();
        keys.insert(legal.clone(), "s_legal".into());
        keys.insert(lost.clone(), "unknown".into());
    }
    b.write(&open, "rules.md", LEAVE);
    for s in [&legal, &lost] {
        b.write(s, "board.md", KEPT);
        let (_, said) = b.search(s, "holiday").await;
        assert!(said.unwrap().contains("1 document the administrator"));
    }
    assert!(b.model.take().is_empty());
    b.search(&open, "holiday").await;
    b.semantic.pass().await;
    assert_eq!(b.model.take(), ["holiday", LEAVE]);
    assert_eq!(b.status().await["documents"], 1);
}

#[tokio::test]
async fn a_mention_in_the_text_keeps_a_document_out() {
    let mut b = Bench::with(excluding(|s| {
        s.exclude_marked = vec!["Confidentiel défense".into()];
    }))
    .await;
    let s = b.session("ann").await;
    b.write(&s, "rules.md", LEAVE);
    let far = format!(
        "{}\nCONFIDENTIEL DEFENSE\n",
        "The dog sleeps.\n".repeat(500)
    );
    b.write(&s, "far.md", &far);
    b.search(&s, "holiday").await;
    b.model.take();
    b.semantic.pass().await;
    assert_eq!(
        b.model.take(),
        [LEAVE],
        "not one passage of it, even far from the mention"
    );
    let v = b.status().await;
    assert_eq!(
        (&v["documents"], &v["left_out"], &v["waiting"]),
        (&json!(1), &json!(1), &json!(0)),
        "{v}"
    );
    let (_, said) = b.search(&s, "holiday").await;
    assert!(said.unwrap().contains("1 document the administrator"));
    let v = b.semantic.folder(&s, ".").await.unwrap();
    assert_eq!(
        (&v["documents"], &v["indexed"], &v["left_out"]),
        (&json!(2), &json!(1), &json!(1)),
        "{v}"
    );

    // Another mention: every document is read again here, only the one let in is sent.
    b.restart(|s| s.exclude_marked = vec!["annual leave".into()]);
    let mut args = json!({"target": "documents", "pattern": "holiday"});
    b.semantic.rank(&s, &mut args).await;
    assert_eq!(
        args["near"],
        json!([]),
        "nothing read against the new rule yet"
    );
    b.model.take();
    b.semantic.pass().await;
    let sent = b.model.take();
    assert!(
        !sent.is_empty() && !sent.contains(&LEAVE.to_owned()),
        "{sent:?}"
    );
    assert_eq!(b.status().await["documents"], 1);

    b.restart(|s| s.exclude_marked.clear());
    b.semantic.pass().await;
    assert_eq!(
        b.model.take(),
        [LEAVE],
        "what was indexed keeps its vectors"
    );
    assert_eq!(b.status().await["documents"], 2);
}

#[tokio::test]
async fn local_only_refuses_even_a_named_machine() {
    let b = Bench::start().await;
    let s = b.session("ann").await;
    b.write(&s, "rules.md", LEAVE);
    let ask = |url: &str| {
        let settings = excluding(|s| {
            s.local_only = true;
            s.send_to = "models.example.com".into();
        });
        let config = Arc::new(config(url, &settings));
        let redact: neo_core::redact::RedactFn = Arc::new(str::to_owned);
        let home = b.dir.path().to_path_buf();
        Semantic::new(config, home, b.store.clone(), b.daemon.clone(), redact).unwrap()
    };
    let far = ask("https://models.example.com/v1");
    for _ in 0..2 {
        let mut args = json!({"target": "documents", "pattern": "annual leave"});
        let said = far.rank(&s, &mut args).await.unwrap();
        assert!(
            said.contains("by words only") && said.contains("semantic.local_only"),
            "{said}"
        );
        assert!(b.daemon.run(&s, args).unwrap().contains("25 days"));
    }
    far.pass().await;
    let v = far.status().await.unwrap();
    assert!(
        v["problem"]
            .as_str()
            .unwrap()
            .contains("semantic.local_only"),
        "{v}"
    );
    assert_eq!((&v["host"], &v["documents"]), (&json!(null), &json!(0)));

    let near = ask(&b.model.url);
    near.rank(
        &s,
        &mut json!({"target": "documents", "pattern": "holiday"}),
    )
    .await;
    near.pass().await;
    assert_eq!(near.status().await.unwrap()["documents"], 1);
}

#[tokio::test]
async fn an_erased_index_stays_empty_until_it_is_resumed() {
    let b = Bench::start().await;
    let s = b.session("ann").await;
    for i in 0..3 {
        b.write(&s, &format!("d{i}.md"), &format!("Document {i}: leave."));
    }
    b.search(&s, "holiday").await;
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 3);
    b.semantic.erase().await.unwrap();
    let v = b.status().await;
    assert_eq!(
        (&v["documents"], &v["bytes"], &v["paused"]),
        (&json!(0), &json!(0), &json!(true))
    );
    assert!(b.store.semantic_folders().await.unwrap().is_empty());

    // Erased while a document is at the model: what comes back is not written.
    b.semantic.pause(false).await.unwrap();
    b.search(&s, "holiday").await;
    b.model.take();
    b.model.becomes(Mood::Slow);
    let busy = b.semantic.clone();
    let busy = tokio::spawn(async move { busy.pass().await });
    tokio::time::sleep(Duration::from_millis(700)).await;
    b.semantic.erase().await.unwrap();
    busy.await.unwrap();
    assert_eq!(b.model.take().len(), 1, "the others are not sent");
    assert_eq!(b.status().await["documents"], 0);

    b.model.becomes(Mood::Fine);
    b.semantic.pause(false).await.unwrap();
    b.search(&s, "holiday").await;
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 3);
}

/// A folder deleted after it was searched must not keep the vectors of what else is gone.
#[tokio::test]
async fn a_deleted_folder_does_not_hold_the_index() {
    let b = Bench::start().await;
    let s = b.session("ann").await;
    std::fs::create_dir(b.file(&s, "old")).unwrap();
    b.write(&s, "old/a.md", LEAVE);
    b.search_in(&s, json!({"pattern": "holiday", "path": "old"}))
        .await;
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 1);
    std::fs::remove_dir_all(b.file(&s, "old")).unwrap();
    b.semantic.pass().await;
    assert_eq!(b.status().await["documents"], 0);
    assert!(b.store.semantic_folders().await.unwrap().is_empty());
}

#[test]
fn the_outlook_tells_where_the_text_would_go_before_it_is_on() {
    let mut s = excluding(|s| {
        s.enabled = false;
        s.exclude = vec!["*.csv".into()];
    });
    let v = neo_server::semantic::outlook(&config("https://models.example.com/v1", &s));
    assert_eq!(
        (
            &v["enabled"],
            &v["host"],
            &v["local"],
            &v["scope"]["exclude"]
        ),
        (
            &json!(false),
            &json!("models.example.com"),
            &json!(false),
            &json!(["*.csv"])
        )
    );
    assert!(v["problem"].as_str().unwrap().contains("send_to"), "{v}");
    s.send_to = "models.example.com".into();
    let v = neo_server::semantic::outlook(&config("https://models.example.com/v1", &s));
    assert!(v["problem"].is_null(), "{v}");
    s.provider = "nobody".into();
    let v = neo_server::semantic::outlook(&config("https://models.example.com/v1", &s));
    assert!(v["host"].is_null() && v["problem"].is_string(), "{v}");
}

#[tokio::test]
async fn off_by_default_and_for_administrators() {
    let srv = support::start(vec![]).await;
    assert!(srv.state.semantic.is_none());
    let model = Model::start().await;
    let url = model.url.clone();
    let on = support::start_with(vec![], move |c| {
        c.semantic = settings();
        let entry = ProviderEntry {
            base_url: url,
            ..ProviderEntry::default()
        };
        c.providers.insert("ideas".into(), entry);
    })
    .await;
    for (srv, enabled) in [(&srv, false), (&on, true)] {
        let ask = |method: &str, body: Value| {
            let app = neo_server::router(srv.state.clone());
            let req = Request::builder()
                .method(method)
                .uri("/api/semantic")
                .header("content-type", "application/json");
            let body = Body::from(body.to_string());
            async move {
                let token = srv
                    .state
                    .auth
                    .tokens
                    .issue(LOGIN, support::now())
                    .await
                    .unwrap()
                    .access;
                let req = req.header("authorization", format!("Bearer {token}"));
                let r = app.oneshot(req.body(body).unwrap()).await.unwrap();
                let status = r.status();
                let bytes = r.into_body().collect().await.unwrap().to_bytes();
                (
                    status,
                    serde_json::from_slice::<Value>(&bytes).unwrap_or_default(),
                )
            }
        };
        let (s, v) = ask("GET", Value::Null).await;
        assert_eq!((s, &v["enabled"]), (StatusCode::OK, &json!(enabled)));
        let (s, v) = ask("POST", json!({"paused": true})).await;
        match enabled {
            true => assert_eq!((s, &v["paused"]), (StatusCode::OK, &json!(true))),
            false => assert_eq!(s, StatusCode::BAD_REQUEST),
        }
        let (s, v) = ask("DELETE", Value::Null).await;
        match enabled {
            true => assert_eq!((s, &v["paused"]), (StatusCode::OK, &json!(true))),
            false => assert_eq!(s, StatusCode::BAD_REQUEST),
        }
        // What the file asks for at the next start, before anything is on.
        std::fs::write(
            srv.state.secrets.home.join("config.yaml"),
            "providers: {far: {kind: openai-compatible, base_url: 'https://models.example.com/v1'}}\n\
             semantic: {provider: far, model: m, exclude: ['*.csv']}\n",
        )
        .unwrap();
        let (_, v) = ask("GET", Value::Null).await;
        assert_eq!(
            (
                &v["next"]["enabled"],
                &v["next"]["host"],
                &v["next"]["scope"]["exclude"]
            ),
            (
                &json!(false),
                &json!("models.example.com"),
                &json!(["*.csv"])
            ),
            "{v}"
        );
    }
    assert!(model.take().is_empty());
    for role in [
        neo_store::config::Role::Operator,
        neo_store::config::Role::Reader,
    ] {
        assert!(!neo_server::roles::rest_allowed(
            role,
            "GET",
            "/api/semantic"
        ));
    }
}

/// A model of this machine is called directly: the proxy of the environment would take the text out.
#[test]
fn a_local_model_is_not_called_through_the_proxy() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_question_finds_what_it_means_once_indexed"])
        .env("http_proxy", "http://127.0.0.1:1")
        .env_remove("no_proxy")
        .env_remove("NO_PROXY")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("1 passed"), "{said}");
}
