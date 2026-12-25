//! `neo oracle` sur le vrai noyau et un faux LLM routé par conversation : réglages, `say` qui délègue
//! puis attend le rapport et la réponse d'Oracle, tableau, `show`, `close`, notes, passe de nuit.
#![cfg(unix)]

use std::io::Write;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use neo_cli::args::OracleAction;
use neo_cli::engine::Engine;
use neo_cli::oracle::run_on;
use neo_cli::render::{sink, Sink};
use neo_cli::term::{Input, Terminal};
use neo_store::config::Config;
use neo_store::SessionId;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};

struct Mute;

#[async_trait]
impl Terminal for Mute {
    fn interactive(&self) -> bool {
        false
    }
    async fn read_line(&self, _prompt: &str, _history: bool) -> Input {
        Input::Eof
    }
    fn say(&self, _text: &str) {}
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

impl Buf {
    fn take(&self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut *self.0.lock().unwrap())).into_owned()
    }
    fn sink(&self) -> Sink {
        sink(self.clone())
    }
}

fn text(t: &str) -> Scripted {
    Scripted::Text(vec![t.into()])
}

fn call(id: &str, name: &str, args: Value) -> Scripted {
    Scripted::ToolCalls(vec![ScriptedToolCall {
        id: id.into(),
        name: name.into(),
        args_json: args.to_string(),
    }])
}

struct Env {
    engine: Arc<Engine>,
    out: Buf,
    err: Buf,
    _fake: FakeLlm,
    _dir: tempfile::TempDir,
}

impl Env {
    async fn new(routes: Vec<(&str, Vec<Scripted>)>) -> Env {
        let fake = FakeLlm::start_routed(routes);
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default_for(dir.path());
        cfg.llm.base_url = format!("{}/v1", fake.base_url);
        cfg.llm.model = "fake-model".into();
        let engine = Engine::with_config(cfg, dir.path(), Arc::new(Mute))
            .await
            .unwrap();
        Env {
            engine: Arc::new(engine),
            out: Buf::default(),
            err: Buf::default(),
            _fake: fake,
            _dir: dir,
        }
    }

    async fn run(&self, action: OracleAction) -> Result<(u8, String), String> {
        let r = run_on(
            action,
            self.engine.clone(),
            Arc::new(Mute),
            self.out.sink(),
            self.err.sink(),
        )
        .await;
        r.map(|c| (c, self.out.take())).map_err(|e| e.0)
    }
}

fn set(key: &str, value: &str) -> OracleAction {
    OracleAction::Set {
        key: key.into(),
        value: value.into(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn say_delegates_waits_for_the_report_and_prints_oracles_answer() {
    let e = Env::new(vec![
        (
            "go blog",
            vec![
                call(
                    "c1",
                    "oracle_delegate",
                    json!({"title": "Article 3", "prompt": "Write the third blog article"}),
                ),
                text("Lancé : « Article 3 »."),
                text("L'article 3 est écrit."),
            ],
        ),
        (
            "Write the third blog article",
            vec![text("Article written in drafts/3.md.")],
        ),
        (
            "[Passe de nuit]",
            vec![
                call(
                    "n1",
                    "oracle_notes",
                    json!({"action": "replace", "text": "Blog: article 3 done."}),
                ),
                text("Notes rewritten."),
            ],
        ),
    ])
    .await;

    // Off by default: nothing to talk to.
    let (_, status) = e
        .run(OracleAction::Status {
            all: false,
            json: false,
        })
        .await
        .unwrap();
    assert!(status.contains("Oracle off"), "{status}");
    let refused = e.run(OracleAction::Say { text: "hi".into() }).await;
    assert!(refused.unwrap_err().contains("neo oracle on"));

    // Settings are checked like on the server.
    assert!(e.run(set("brief_time", "26:00")).await.is_err());
    assert!(e.run(set("nope", "1")).await.is_err());
    let (_, out) = e.run(set("max_rounds", "3")).await.unwrap();
    assert_eq!(out, "max_rounds = 3\n");
    e.run(set("brief_time", "")).await.unwrap();
    e.run(set("night_time", "")).await.unwrap();
    let (_, out) = e.run(OracleAction::On).await.unwrap();
    assert_eq!(out, "Oracle is on\n");
    let (_, status) = e
        .run(OracleAction::Status {
            all: false,
            json: false,
        })
        .await
        .unwrap();
    assert!(status.contains("agent oracle"), "{status}");
    assert!(status.contains("works in default"), "{status}");

    // `say`: Oracle delegates, the command waits, delivers the report and prints the answer to it.
    let (code, out) = e
        .run(OracleAction::Say {
            text: "go blog".into(),
        })
        .await
        .unwrap();
    assert_eq!(code, 0);
    assert!(out.contains("Lancé : « Article 3 »."), "{out}");
    assert!(out.contains("L'article 3 est écrit."), "{out}");
    let err = e.err.take();
    assert!(err.contains("1 report delivered to Oracle"), "{err}");
    assert_eq!(e.engine.state.oracle.active_count(), 0);

    let store = e.engine.store();
    let work = store.oracle_work_list(false, 10).await.unwrap();
    assert_eq!(work.len(), 1);
    assert_eq!(work[0].status, "answered");
    let conv = e.engine.state.oracle.current_conversation().await.unwrap();
    let msgs = store.load_messages(&SessionId(conv)).await.unwrap();
    assert!(msgs
        .iter()
        .any(|m| m.content.starts_with("[Rapport #1 — « Article 3 »")));

    // The board, one piece of work in full, the JSON status.
    let (_, board) = e.run(OracleAction::Work { all: false }).await.unwrap();
    assert!(board.contains("#1"), "{board}");
    assert!(board.contains("Article 3"));
    assert!(board.contains("answered"));
    assert!(board.contains("Article written in drafts/3.md."));
    let (_, shown) = e.run(OracleAction::Show { id: "#1".into() }).await.unwrap();
    assert!(shown.contains(&work[0].session_id), "{shown}");
    assert!(shown.contains("Article written in drafts/3.md."));
    let (_, json_status) = e
        .run(OracleAction::Status {
            all: false,
            json: true,
        })
        .await
        .unwrap();
    let v: Value = serde_json::from_str(&json_status).unwrap();
    assert_eq!(v["settings"]["enabled"], true);
    assert_eq!(v["settings"]["max_rounds"], 3);
    assert_eq!(v["work"][0]["status"], "answered");

    // Close: Oracle opened the session and nobody wrote in it, so it goes to the archives.
    let (_, closed) = e.run(OracleAction::Close { id: "1".into() }).await.unwrap();
    assert!(closed.contains("closed #1"), "{closed}");
    assert!(closed.contains("archives"));
    let (_, board) = e.run(OracleAction::Work { all: false }).await.unwrap();
    assert!(board.contains("nothing open"), "{board}");
    let (_, board) = e.run(OracleAction::Work { all: true }).await.unwrap();
    assert!(board.contains("closed"), "{board}");

    // Notes by hand.
    e.run(OracleAction::Notes {
        set: Some("Prefers short answers.".into()),
        append: None,
    })
    .await
    .unwrap();
    e.run(OracleAction::Notes {
        set: None,
        append: Some("Blog in drafts/.".into()),
    })
    .await
    .unwrap();
    let (_, notes) = e
        .run(OracleAction::Notes {
            set: None,
            append: None,
        })
        .await
        .unwrap();
    assert!(
        notes.ends_with("Prefers short answers.\nBlog in drafts/.\n"),
        "{notes}"
    );

    // The night pass runs here, in its own hidden session, and rewrites the notes.
    let (code, out) = e.run(OracleAction::Night).await.unwrap();
    assert_eq!(code, 0);
    assert!(out.contains("Notes rewritten."), "{out}");
    assert_eq!(
        e.engine.state.oracle.notes().await.0,
        "Blog: article 3 done."
    );

    // A new conversation.
    let before = e.engine.state.oracle.current_conversation().await.unwrap();
    let (_, out) = e.run(OracleAction::New).await.unwrap();
    let after = e.engine.state.oracle.current_conversation().await.unwrap();
    assert_ne!(before, after);
    assert!(out.contains(&after));

    let (_, out) = e.run(OracleAction::Off).await.unwrap();
    assert_eq!(out, "Oracle is off\n");
}
