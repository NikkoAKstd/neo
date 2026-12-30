//! `neo --tools local`: a real folder, real commands, no daemon; a scripted terminal and a fake model.
#![cfg(unix)]

use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_cli::args::ChatArgs;
use neo_cli::chat::{Chat, ChatOpts, TurnEnd};
use neo_cli::engine::{Engine, Tools};
use neo_cli::render::sink;
use neo_cli::term::{Input, Terminal};
use neo_cli::{cmd, local, repl};
use neo_store::config::Config;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

/// Answers each card in turn, then `last` for ever.
struct Term {
    answers: Mutex<VecDeque<&'static str>>,
    last: Option<&'static str>,
    said: Mutex<String>,
    /// Cards on the screen without an answer.
    open: Mutex<(usize, usize)>,
}

#[async_trait::async_trait]
impl Terminal for Term {
    fn interactive(&self) -> bool {
        true
    }
    async fn read_line(&self, prompt: &str, _history: bool) -> Input {
        self.say(prompt);
        {
            let mut o = self.open.lock().unwrap();
            o.0 += 1;
            o.1 = o.1.max(o.0);
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        self.open.lock().unwrap().0 -= 1;
        let next = self.answers.lock().unwrap().pop_front().or(self.last);
        next.map_or(Input::Eof, |a| Input::Line(a.into()))
    }
    fn say(&self, text: &str) {
        self.said.lock().unwrap().push_str(text);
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

impl Buf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

struct Env {
    engine: Arc<Engine>,
    term: Arc<Term>,
    fake: FakeLlm,
    root: PathBuf,
    out: Buf,
    err: Buf,
    _dir: tempfile::TempDir,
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

async fn env(fake: FakeLlm, answers: &[&'static str], last: Option<&'static str>) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let root = dir.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    let mut cfg = Config::default_for(&home);
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    cfg.llm.api_key_env = "LOCAL_TOOLS_TEST_KEY".into();
    let term = Arc::new(Term {
        answers: Mutex::new(answers.iter().copied().collect()),
        last,
        said: Mutex::default(),
        open: Mutex::default(),
    });
    let tools = Tools::Local(local::terminal(&cfg));
    let engine = Engine::with_tools(cfg, &home, term.clone(), tools);
    Env {
        engine: Arc::new(engine.await.unwrap()),
        term,
        fake,
        root: root.canonicalize().unwrap(),
        out: Buf::default(),
        err: Buf::default(),
        _dir: dir,
    }
}

impl Env {
    async fn chat(&self) -> Chat {
        let opts = ChatOpts {
            cwd: Some(self.root.display().to_string()),
            folder: Some(self.root.clone()),
            ..ChatOpts::default()
        };
        let (out, err) = (sink(self.out.clone()), sink(self.err.clone()));
        let chat = Chat::start(self.engine.clone(), self.term.clone(), out, err, opts);
        chat.await.unwrap()
    }

    fn said(&self) -> String {
        self.term.said.lock().unwrap().clone()
    }

    /// What the model was told by the tool, in its last request.
    fn last_result(&self) -> String {
        let requests = self.fake.requests();
        let messages = requests.last().unwrap()["messages"].as_array().unwrap();
        let tool = messages.iter().rev().find(|m| m["role"] == "tool").unwrap();
        tool["content"].as_str().unwrap().to_owned()
    }
}

fn alive(pid: i32) -> bool {
    let pid = pid.to_string();
    let ps = std::process::Command::new("ps");
    let out = { ps }.args(["-o", "stat=", "-p", &pid]).output().unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    !state.is_empty() && !state.starts_with('Z')
}

fn numbers(file: &Path) -> Vec<i32> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    text.lines().filter_map(|l| l.parse().ok()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_shows_its_diff_and_a_command_runs_in_the_folder() {
    std::env::set_var("LOCAL_TOOLS_TEST_KEY", "sk-secret");
    std::env::set_var("NEO_LOCAL_TOOLS_TEST", "x");
    let patch = json!({"path": "a.txt", "old_string": "two", "new_string": "three"});
    let shell = json!({"command": "pwd; cat a.txt; env | grep -c -e sk-secret -e ^NEO_"});
    let script = vec![
        call("c1", "read_file", json!({"path": "a.txt"})),
        call("c2", "patch_file", patch),
        call("c3", "shell_exec", shell),
        text("done"),
    ];
    let e = env(FakeLlm::start(script), &["o", "o"], None).await;
    let mut chat = e.chat().await;
    let end = chat.send_with("go", CancellationToken::new()).await;
    assert!(matches!(end.unwrap(), TurnEnd::Completed { .. }));
    let said = e.said();
    assert!(!said.contains("(checkpoint)"), "{said}");
    assert!(
        said.contains("-two\n") && said.contains("+three\n"),
        "{said}"
    );
    assert!(said.contains("on your machine, as you, without"), "{said}");
    let result = e.last_result();
    let folder = e.root.display().to_string();
    assert!(
        result.contains(&format!("{folder}\none\nthree\n0\n")),
        "{result}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_write_changes_nothing_and_the_outside_is_closed() {
    let script = vec![
        call(
            "c1",
            "write_file",
            json!({"path": "new.txt", "content": "x"}),
        ),
        text("ok"),
        call("c2", "read_file", json!({"path": "../home/config.yaml"})),
        text("ok"),
    ];
    let e = env(FakeLlm::start(script), &["d"], None).await;
    let mut chat = e.chat().await;
    chat.send_with("go", CancellationToken::new())
        .await
        .unwrap();
    assert!(!e.root.join("new.txt").exists());
    chat.send_with("go", CancellationToken::new())
        .await
        .unwrap();
    assert!(e.last_result().contains("outside the project folder"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_card_can_be_read_to_its_end_before_answering() {
    let long: String = (0..90).map(|i| format!("line {i}\n")).collect();
    let script = vec![
        call(
            "c1",
            "write_file",
            json!({"path": "new.txt", "content": long}),
        ),
        text("ok"),
    ];
    let e = env(FakeLlm::start(script), &["v", "o"], None).await;
    let mut chat = e.chat().await;
    chat.send_with("go", CancellationToken::new())
        .await
        .unwrap();
    let said = e.said();
    let (before, after) = said.split_once("[v]iew all").unwrap();
    assert!(!before.contains("+line 89"), "{before}");
    assert!(after.contains("+line 89"), "{after}");
    assert!(e.root.join("new.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_asks_then_each_of_its_calls_asks() {
    if neo_tools::local::Scripts::find(vec![]).is_none() {
        return neo_testkit::skip("python3 is missing");
    }
    let code = "import neo_tools\nprint(neo_tools.read_file('a.txt'))\nneo_tools.write_file('b.txt', 'made')";
    let script = vec![
        call("c1", "execute_code", json!({"code": code})),
        text("ok"),
    ];
    let e = env(FakeLlm::start(script), &["o", "o"], None).await;
    let mut chat = e.chat().await;
    // Even with yolo, a script is asked: what it does cannot be read in a command.
    chat.set_yolo(true);
    chat.send_with("go", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(e.term.answers.lock().unwrap().len(), 1, "{}", e.said());
    chat.set_yolo(false);
    assert_eq!(
        std::fs::read_to_string(e.root.join("b.txt")).unwrap(),
        "made"
    );
    assert!(e.last_result().contains("1|one"), "{}", e.last_result());
}

fn agents() -> Vec<(&'static str, Vec<Scripted>)> {
    let handle = |name: &str| {
        let write = json!({"path": format!("{name}.txt"), "content": name});
        let run = format!("echo $$ >> pids; [ ! -e stay ] || sleep 300; cat {name}.txt");
        vec![
            call("w", "write_file", write),
            call("r", "shell_exec", json!({"command": run})),
            text(&format!("{name} is done")),
        ]
    };
    let plan = json!({"title": "Audit", "phases": [
        {"name": "do", "goal": "Handle {item}", "items": ["one", "two"]},
        {"name": "report", "goal": "Write the synthesis"},
    ]});
    vec![
        ("Handle one", handle("one")),
        ("Handle two", handle("two")),
        ("Write the synthesis", vec![text("Both are done.")]),
        (
            "go",
            vec![
                call("c1", "fan_out", plan),
                text("Launched."),
                text("All is well."),
            ],
        ),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn matrix_mode_works_from_its_command_to_its_report_one_card_at_a_time() {
    let e = env(FakeLlm::start_routed(agents()), &[], Some("o")).await;
    let mut chat = e.chat().await;
    chat.listen();
    repl::command(&mut chat, "/matrix on").await.unwrap();
    assert!(e.err.text().contains("mode on"), "{}", e.err.text());
    let end = chat.turn("go", CancellationToken::new()).await.unwrap();
    assert!(matches!(end, TurnEnd::Completed { .. }));
    assert!(e.out.text().contains("All is well."), "{}", e.out.text());
    for n in ["one", "two"] {
        let made = std::fs::read_to_string(e.root.join(format!("{n}.txt")));
        assert_eq!(made.unwrap(), n);
    }
    assert_eq!(numbers(&e.root.join("pids")).len(), 2);
    assert_eq!(e.term.open.lock().unwrap().1, 1, "two cards at once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interrupted_matrix_leaves_no_command() {
    let e = env(FakeLlm::start_routed(agents()), &[], Some("o")).await;
    std::fs::write(e.root.join("stay"), "").unwrap();
    let mut chat = e.chat().await;
    chat.listen();
    repl::command(&mut chat, "/matrix on").await.unwrap();
    let cancel = CancellationToken::new();
    let pids = e.root.join("pids");
    let stop = async {
        let start = Instant::now();
        while numbers(&pids).len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(30), "{}", e.said());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(numbers(&pids).iter().all(|p| alive(*p)));
        cancel.cancel();
    };
    let (end, ()) = tokio::join!(chat.turn("go", cancel.clone()), stop);
    assert_eq!(end.unwrap(), TurnEnd::Interrupted);
    for p in numbers(&pids) {
        assert!(!alive(p), "{p} still runs");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_terminal_says_that_nothing_is_isolated() {
    let e = env(FakeLlm::start(vec![text("hi"), text("hi")]), &[], None).await;
    let run = |query: Option<&str>, yolo: bool| {
        let args = ChatArgs {
            query: query.map(Into::into),
            yolo,
            cwd: Some(e.root.display().to_string()),
            ..ChatArgs::default()
        };
        let (out, err) = (sink(e.out.clone()), sink(e.err.clone()));
        let (engine, term) = (e.engine.clone(), e.term.clone());
        async move { cmd::run_chat(&args, engine, term, out, err).await.unwrap() }
    };
    run(Some("hello"), false).await;
    let said = e.err.text();
    assert!(said.contains("nothing is isolated"), "{said}");
    assert!(said.contains("neo asks before each change"), "{said}");
    // The prompt, left at once, on a run without cards.
    run(None, true).await;
    let said = e.err.text()[said.len()..].to_owned();
    assert_eq!(said.matches("nothing is isolated").count(), 1, "{said}");
    assert!(said.contains("are not asked first"), "{said}");
}

#[test]
fn the_whole_disk_is_not_a_folder_to_work_in() {
    assert!(local::folder(Some("/")).is_err());
    assert!(local::folder(Some("/nowhere/at/all")).is_err());
    assert!(local::folder(None).unwrap().is_absolute());
}

#[tokio::test]
async fn a_neo_elsewhere_does_not_take_the_tools_of_this_machine() {
    use clap::Parser;
    let args = ["neo", "--server", "http://127.0.0.1:9", "--tools", "local"];
    let cli = neo_cli::args::Cli::try_parse_from(args).unwrap();
    let none = || sink(std::io::sink());
    let term = Arc::new(Term {
        answers: Mutex::default(),
        last: None,
        said: Mutex::default(),
        open: Mutex::default(),
    });
    let refused = cmd::run(cli.normalize().unwrap(), term, none(), none()).await;
    assert!(refused
        .unwrap_err()
        .0
        .contains("--tools does not go with --server"));
}
