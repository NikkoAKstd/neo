//! `neo acp` with the tools of the editor: a scripted model, and an editor that answers for its files and its
//! terminals. The sandboxed variant is in `e2e.rs`.
#![cfg(unix)]

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use neo_cli::acp::Client;
use neo_cli::engine::{Engine, Tools};
use neo_cli::render::{sink, Sink};
use neo_cli::term::{Input, Terminal};
use neo_store::config::Config;
use neo_testkit::{FakeLlm, Scripted, ScriptedToolCall};
use neo_tools::daemon::files::FilePolicy;
use neo_tools::local::Local;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

struct NoTerm;

#[async_trait::async_trait]
impl Terminal for NoTerm {
    fn interactive(&self) -> bool {
        false
    }
    async fn read_line(&self, _prompt: &str, _history: bool) -> Input {
        Input::Eof
    }
    fn say(&self, _text: &str) {}
}

/// stdout of the agent, cut in messages.
struct Lines(Vec<u8>, mpsc::UnboundedSender<Value>);

impl Write for Lines {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.extend_from_slice(b);
        while let Some(i) = self.0.iter().position(|c| *c == b'\n') {
            let line: Vec<u8> = self.0.drain(..=i).collect();
            let v = serde_json::from_slice(&line).expect("stdout carries only JSON");
            let _ = self.1.send(v);
        }
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The editor: its open buffers, what it answers to a card, all it was sent.
struct Editor {
    engine: Arc<Engine>,
    fake: FakeLlm,
    tx: tokio::io::DuplexStream,
    rx: mpsc::UnboundedReceiver<Value>,
    next: u64,
    buffers: HashMap<PathBuf, String>,
    /// The option picked on every card.
    picks: &'static str,
    /// Cards are answered once this many wait together.
    together: usize,
    waiting: Vec<Value>,
    /// A terminal never ends by itself.
    stuck: bool,
    seen: Vec<Value>,
    root: PathBuf,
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

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

async fn editor(script: Vec<Scripted>, caps: Value, change: impl FnOnce(&mut Config)) -> Editor {
    editor_on(FakeLlm::start(script), caps, change).await
}

async fn editor_on(fake: FakeLlm, caps: Value, change: impl FnOnce(&mut Config)) -> Editor {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let root = dir.path().join("project");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    let root = root.canonicalize().unwrap();
    let mut cfg = Config::default_for(&home);
    cfg.llm.base_url = format!("{}/v1", fake.base_url);
    cfg.llm.model = "fake-model".into();
    change(&mut cfg);
    let (sent, rx) = mpsc::unbounded_channel();
    let out: Sink = sink(Lines(Vec::new(), sent));
    let client = Client::new(out, Default::default());
    let local = Local::new(client.clone(), 60, FilePolicy::default());
    local.allow_delegation();
    if let Some(scripts) = neo_tools::local::Scripts::find(vec![]) {
        local.allow_scripts(scripts);
    }
    let engine = Engine::with_tools(cfg, &home, Arc::new(NoTerm), Tools::Local(local));
    let engine = Arc::new(engine.await.unwrap());
    let (tx, input) = tokio::io::duplex(1 << 20);
    let input = tokio::io::BufReader::new(input);
    let e = engine.clone();
    tokio::spawn(async move {
        let err = sink(std::io::sink());
        neo_cli::acp::serve(e, Arc::new(NoTerm), input, client, err, Default::default())
            .await
            .unwrap()
    });
    let mut ed = Editor {
        engine,
        fake,
        tx,
        rx,
        next: 0,
        buffers: HashMap::new(),
        picks: "once",
        together: 1,
        waiting: Vec::new(),
        stuck: false,
        seen: Vec::new(),
        root,
        _dir: dir,
    };
    let params = json!({"protocolVersion": 1, "clientCapabilities": caps});
    ed.request("initialize", params).await.unwrap();
    ed
}

fn all_caps() -> Value {
    json!({"fs": {"readTextFile": true, "writeTextFile": true}, "terminal": true})
}

impl Editor {
    async fn send(&mut self, v: Value) {
        self.tx
            .write_all(format!("{v}\n").as_bytes())
            .await
            .unwrap();
    }

    /// Sends a request and plays the editor until its answer.
    async fn request(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        self.next += 1;
        let id = self.next;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let v = self.receive().await;
            if v["id"] == id && v.get("method").is_none() {
                return match v.get("error") {
                    Some(e) => Err(e.clone()),
                    None => Ok(v["result"].clone()),
                };
            }
        }
    }

    async fn receive(&mut self) -> Value {
        let v = tokio::time::timeout(Duration::from_secs(20), self.rx.recv());
        let v = v.await.expect("the agent went silent").unwrap();
        self.seen.push(v.clone());
        if v["method"] == "session/request_permission" && self.together > 1 {
            self.waiting.push(v["id"].clone());
            if self.waiting.len() == self.together {
                let picked = self.answer("session/request_permission", &v["params"]);
                let picked = picked.unwrap().unwrap();
                for id in std::mem::take(&mut self.waiting) {
                    self.send(json!({"jsonrpc": "2.0", "id": id, "result": picked}))
                        .await;
                }
            }
            return v;
        }
        if let (Some(m), Some(id)) = (v["method"].as_str(), v.get("id")) {
            if let Some(answer) = self.answer(m, &v["params"]) {
                let mut r = json!({"jsonrpc": "2.0", "id": id});
                match answer {
                    Ok(a) => r["result"] = a,
                    Err(e) => r["error"] = json!({"code": -32603, "message": e}),
                }
                self.send(r).await;
            }
        }
        v
    }

    fn answer(&mut self, method: &str, p: &Value) -> Option<Result<Value, String>> {
        let path = || PathBuf::from(p["path"].as_str().unwrap());
        Some(match method {
            "session/request_permission" => {
                Ok(json!({"outcome": {"outcome": "selected", "optionId": self.picks}}))
            }
            "fs/read_text_file" => match self.buffers.get(&path()) {
                Some(t) => Ok(json!({"content": t})),
                None => std::fs::read_to_string(path())
                    .map(|t| json!({"content": t}))
                    .map_err(|e| e.to_string()),
            },
            "fs/write_text_file" => {
                self.buffers
                    .insert(path(), p["content"].as_str().unwrap().into());
                Ok(json!({}))
            }
            "terminal/create" => Ok(json!({"terminalId": "term-1"})),
            "terminal/wait_for_exit" if self.stuck => return None,
            "terminal/wait_for_exit" => Ok(json!({"exitCode": 3, "signal": null})),
            "terminal/output" => Ok(json!({"output": "from the editor\n", "truncated": false})),
            "terminal/kill" | "terminal/release" => Ok(json!({})),
            "_neo/ask" if p["multiSelect"] == true => Ok(json!({"answer": "a, b"})),
            "_neo/ask" => Ok(json!({"outcome": "cancelled"})),
            other => Err(format!("unexpected {other}")),
        })
    }

    async fn open(&mut self) -> String {
        let p = json!({"cwd": self.root, "mcpServers": []});
        let v = self.request("session/new", p).await.unwrap();
        v["sessionId"].as_str().unwrap().to_owned()
    }

    async fn say(&mut self, sid: &str, t: &str) -> Result<Value, Value> {
        let p = json!({"sessionId": sid, "prompt": [{"type": "text", "text": t}]});
        self.request("session/prompt", p).await
    }

    fn updates(&self, kind: &str) -> Vec<Value> {
        self.seen
            .iter()
            .filter(|v| v["method"] == "session/update")
            .map(|v| v["params"]["update"].clone())
            .filter(|u| u["sessionUpdate"] == kind)
            .collect()
    }

    /// The commands offered: sent after the answer that opens the session, at a moment of its own.
    async fn commands(&mut self) -> String {
        loop {
            if let Some(u) = self.updates("available_commands_update").first() {
                return u["availableCommands"].to_string();
            }
            self.receive().await;
        }
    }

    fn asked(&self, method: &str) -> Vec<Value> {
        self.seen
            .iter()
            .filter(|v| v["method"] == method)
            .map(|v| v["params"].clone())
            .collect()
    }

    /// Results of tools as the model got them, the last request to it.
    fn told(&self) -> String {
        self.fake.requests().last().unwrap().to_string()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_is_read_and_changed_in_the_editor_after_a_diff() {
    let edit = json!({"path": "a.txt", "old_string": "zwei", "new_string": "deux"});
    let script = vec![
        call("c1", "read_file", json!({"path": "a.txt"})),
        call("c2", "patch_file", edit),
        text("done"),
    ];
    let mut e = editor(script, all_caps(), |_| ()).await;
    let file = e.root.join("a.txt");
    // What the person typed and has not saved.
    e.buffers.insert(file.clone(), "one\nzwei\n".into());
    let sid = e.open().await;
    let r = e.say(&sid, "translate").await.unwrap();
    assert_eq!(r["stopReason"], "end_turn");
    assert!(e.told().contains("zwei"), "{}", e.told());
    assert_eq!(e.buffers[&file], "one\ndeux\n");
    // The editor writes it; the disk is its business.
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\ntwo\n");
    let cards = e.asked("session/request_permission");
    assert_eq!(cards.len(), 1, "reading needs no card");
    let card = &cards[0]["toolCall"];
    assert_eq!(card["toolCallId"], "c2", "the card is on the call itself");
    let diff =
        json!({"type": "diff", "path": file, "oldText": "one\nzwei\n", "newText": "one\ndeux\n"});
    assert_eq!(card["content"], json!([diff]));
    let changes = e.updates("tool_call_update");
    let shown: Vec<_> = changes.iter().filter(|u| u["toolCallId"] == "c2").collect();
    assert!(shown.iter().any(|u| u["content"][0]["type"] == "diff"));
    let last = shown.last().unwrap();
    assert_eq!(last["status"], "completed");
    assert!(last["content"].is_null(), "the diff stays: {last}");
    let starts = e.updates("tool_call");
    assert_eq!(starts[0]["locations"][0]["path"], json!(file));
    assert!(!e.updates("usage_update").is_empty());
    assert_eq!(e.updates("session_info_update")[0]["title"], "translate");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_change_is_not_made_and_accept_edits_asks_only_for_commands() {
    let write = |id: &str| call(id, "write_file", json!({"path": "n/b.txt", "content": "b"}));
    let script = vec![
        write("c1"),
        text("ok"),
        write("c2"),
        call("c3", "shell_exec", json!({"command": "make"})),
        text("ok"),
    ];
    let mut e = editor(script, all_caps(), |_| ()).await;
    let sid = e.open().await;
    e.picks = "deny";
    e.say(&sid, "write").await.unwrap();
    assert!(e.buffers.is_empty() && !e.root.join("n").exists());
    let mode = json!({"sessionId": sid, "modeId": "accept-edits"});
    e.request("session/set_mode", mode).await.unwrap();
    e.say(&sid, "again").await.unwrap();
    assert_eq!(e.buffers[&e.root.join("n/b.txt")], "b");
    let cards = e.asked("session/request_permission");
    let on: Vec<_> = cards.iter().map(|c| &c["toolCall"]["toolCallId"]).collect();
    assert_eq!(on, ["c1", "c3"]);
    assert!(e.asked("terminal/create").is_empty(), "denied");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_runs_in_the_terminal_of_the_editor_and_a_stuck_one_is_killed() {
    let run = |id: &str, t: u64| {
        let args = json!({"command": "echo \"$HOME\"", "timeout_s": t});
        call(id, "shell_exec", args)
    };
    let script = vec![run("c1", 60), text("ok"), run("c2", 1), text("ok")];
    let mut e = editor(script, all_caps(), |_| ()).await;
    let sid = e.open().await;
    e.say(&sid, "run").await.unwrap();
    assert!(
        e.told().contains("from the editor\\\\n[exit code 3]")
            || e.told().contains("[exit code 3]")
    );
    let made = &e.asked("terminal/create")[0];
    assert_eq!(made["command"], "/bin/sh");
    assert_eq!(made["args"], json!(["-c", "echo \"$HOME\""]));
    assert_eq!(made["cwd"], json!(e.root));
    let on = e.updates("tool_call_update");
    assert!(on
        .iter()
        .any(|u| u["content"][0] == json!({"type": "terminal", "terminalId": "term-1"})));
    assert_eq!(e.asked("terminal/release").len(), 1);
    e.stuck = true;
    e.say(&sid, "run").await.unwrap();
    assert!(e.told().contains("time limit of 1 s"), "{}", e.told());
    assert_eq!(e.asked("terminal/kill").len(), 1);
    assert_eq!(e.asked("terminal/release").len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_asks_and_what_it_writes_goes_through_the_editor() {
    if neo_tools::local::Scripts::find(vec![]).is_none() {
        return neo_testkit::skip("python3 is missing");
    }
    let code = "import neo_tools\nneo_tools.write_file('b.txt', 'made')";
    let script = vec![
        call("c1", "execute_code", json!({"code": code})),
        text("ok"),
    ];
    let mut e = editor(script, all_caps(), |_| ()).await;
    let sid = e.open().await;
    e.say(&sid, "go").await.unwrap();
    assert_eq!(e.buffers[&e.root.join("b.txt")], "made", "{}", e.told());
    assert_eq!(e.asked("session/request_permission").len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editor_with_no_files_nor_terminal_gets_the_disk() {
    let script = vec![
        call("c1", "write_file", json!({"path": "b.txt", "content": "b"})),
        call("c2", "shell_exec", json!({"command": "cat b.txt a.txt"})),
        text("ok"),
    ];
    let mut e = editor(script, json!({}), |_| ()).await;
    let sid = e.open().await;
    e.say(&sid, "go").await.unwrap();
    assert_eq!(std::fs::read_to_string(e.root.join("b.txt")).unwrap(), "b");
    assert!(
        e.told().contains("bone\\\\ntwo") || e.told().contains("bone\\ntwo"),
        "{}",
        e.told()
    );
    let bad = json!({"cwd": "relative", "mcpServers": []});
    assert_eq!(
        e.request("session/new", bad).await.unwrap_err()["code"],
        -32602
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_is_listed_replayed_closed_and_deleted() {
    let script = vec![
        call("c1", "read_file", json!({"path": "a.txt"})),
        text("first answer"),
        text("second answer"),
    ];
    let mut e = editor(script, all_caps(), |_| ()).await;
    let sid = e.open().await;
    e.say(&sid, "question").await.unwrap();
    let here = json!({"cwd": e.root});
    let l = e.request("session/list", here.clone()).await.unwrap();
    assert_eq!(l["sessions"][0]["sessionId"], json!(sid));
    assert_eq!(l["sessions"][0]["title"], "question");
    let elsewhere = e
        .request("session/list", json!({"cwd": "/elsewhere"}))
        .await;
    assert_eq!(elsewhere.unwrap()["sessions"], json!([]));
    let this = json!({"sessionId": sid});
    e.request("session/close", this.clone()).await.unwrap();
    assert_eq!(e.say(&sid, "x").await.unwrap_err()["code"], -32602);

    e.seen.clear();
    let load = json!({"sessionId": sid, "cwd": e.root, "mcpServers": []});
    let v = e.request("session/load", load.clone()).await.unwrap();
    assert_eq!(v["modes"]["currentModeId"], "default");
    assert_eq!(
        e.updates("user_message_chunk")[0]["content"]["text"],
        "question"
    );
    let said = e.updates("agent_message_chunk");
    assert_eq!(said[0]["content"]["text"], "first answer");
    assert_eq!(e.updates("tool_call")[0]["title"], "Read a.txt");
    assert_eq!(e.updates("tool_call_update")[0]["status"], "completed");
    e.say(&sid, "more").await.unwrap();
    assert!(e.told().contains("first answer"), "the model has the past");

    e.request("session/close", this.clone()).await.unwrap();
    e.seen.clear();
    e.request("session/resume", load.clone()).await.unwrap();
    assert!(e.updates("user_message_chunk").is_empty(), "no replay");
    e.request("session/delete", this).await.unwrap();
    assert!(e.request("session/load", load).await.is_err());
    let l = e.request("session/list", here).await.unwrap();
    assert_eq!(l["sessions"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commands_and_settings_are_offered_and_work() {
    let mut e = editor(vec![text("reviewed")], all_caps(), |_| ()).await;
    let p = json!({"cwd": e.root, "mcpServers": []});
    let v = e.request("session/new", p).await.unwrap();
    let sid = v["sessionId"].as_str().unwrap().to_owned();
    let effort = v["configOptions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "effort");
    assert_eq!(effort.unwrap()["currentValue"], "auto");
    let set = json!({"sessionId": sid, "configId": "effort", "value": "high"});
    let v = e.request("session/set_config_option", set).await.unwrap();
    assert!(v["configOptions"]
        .to_string()
        .contains("\"currentValue\":\"high\""));
    let bad = json!({"sessionId": sid, "configId": "model", "value": "nope"});
    assert!(e.request("session/set_config_option", bad).await.is_err());

    let names = e.commands().await;
    assert!(names.contains("\"compact\"") && !names.contains("\"quit\""));
    // A command of neo answers by itself.
    e.say(&sid, "/title Hello").await.unwrap();
    assert_eq!(e.fake.requests().len(), 0);
    assert!(e.updates("agent_message_chunk")[0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("title updated"));
    assert_eq!(e.updates("session_info_update")[0]["title"], "Hello");
    // One that is a request goes to the model.
    e.say(&sid, "/review").await.unwrap();
    assert_eq!(e.fake.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_needs_a_model_that_sees() {
    let image = json!([{"type": "text", "text": "what is it"},
        {"type": "image", "mimeType": "image/png", "data": PNG}]);
    let mut e = editor(vec![], all_caps(), |_| ()).await;
    let sid = e.open().await;
    let p = json!({"sessionId": sid, "prompt": image});
    let r = e.request("session/prompt", p).await.unwrap_err();
    assert!(r["message"].as_str().unwrap().contains("routing.vision"));

    let mut e = editor(vec![text("a dot")], all_caps(), |c| {
        let m = neo_store::config::ModelEntry {
            provider: "default".into(),
            model: "fake-model".into(),
            supports_vision: Some(true),
            ..Default::default()
        };
        c.models.insert("eyes".into(), m);
        c.routing.vision = Some("eyes".into());
    })
    .await;
    let sid = e.open().await;
    let p = json!({"sessionId": sid, "prompt": image});
    e.request("session/prompt", p).await.unwrap();
    let told = e.told();
    assert!(
        told.contains("vision_analyze tool using image_url: /uploads/"),
        "{told}"
    );
    let kept = neo_server::uploads::images_dir(&e.engine.config.data_dir);
    assert_eq!(std::fs::read_dir(kept).unwrap().count(), 1);
}

#[tokio::test]
async fn an_editor_gets_code_intelligence_when_the_setting_is_on() {
    let script = vec![
        call(
            "c1",
            "code_intel",
            json!({"action": "definition", "symbol": "greet"}),
        ),
        text("found it"),
    ];
    let mut ed = editor(script, all_caps(), |c| c.tools.code_intel.enabled = true).await;
    std::fs::write(ed.root.join("lib.rs"), "pub fn greet() {}\n").unwrap();
    let session = ed
        .request("session/new", json!({"cwd": ed.root, "mcpServers": []}))
        .await
        .unwrap();
    let prompt = json!({
        "sessionId": session["sessionId"],
        "prompt": [{"type": "text", "text": "Where is greet?"}]
    });
    ed.request("session/prompt", prompt).await.unwrap();
    // No card: it only reads.
    assert!(
        ed.seen
            .iter()
            .all(|m| m["method"] != "session/request_permission"),
        "{:?}",
        ed.seen
    );
    let requests = ed.fake.requests();
    let told = requests.last().unwrap().to_string();
    assert!(told.contains("pub fn greet()"), "{told}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_editor_that_takes_questions_gets_them_and_others_only_single_choices() {
    let ask = json!({"questions": [
        {"question": "Which ones?", "choices": ["a", "b"], "multi_select": true},
    ]});
    let script = || vec![call("q1", "clarify", ask.clone()), text("noted")];
    let caps = json!({"_meta": {"neo": {"ask": true}}});
    let mut e = editor(script(), caps, |_| ()).await;
    let sid = e.open().await;
    e.say(&sid, "ask me").await.unwrap();
    let asked = e.seen.iter().find(|v| v["method"] == "_neo/ask").unwrap();
    assert_eq!(asked["params"]["choices"], json!(["a", "b"]));
    assert_eq!(e.updates("tool_call")[0]["title"], "Ask: Which ones?");
    assert!(e.fake.requests()[1].to_string().contains("a, b"));
    assert!(e.commands().await.contains("matrix"));

    let mut e = editor(script(), all_caps(), |_| ()).await;
    let sid = e.open().await;
    e.say(&sid, "ask me").await.unwrap();
    assert!(!e.seen.iter().any(|v| v["method"] == "_neo/ask"));
}

fn agents_at_work() -> Vec<(&'static str, Vec<Scripted>)> {
    let handle = |n: &str, more: Scripted| {
        let write = json!({"path": format!("{n}.txt"), "content": n});
        vec![call("w", "write_file", write), more, text("done")]
    };
    let read = call("r", "read_file", json!({"path": "a.txt"}));
    let run = call("r", "shell_exec", json!({"command": "make"}));
    let plan = json!({"title": "Audit", "phases": [
        {"name": "do", "goal": "Handle {item}", "items": ["one", "two"]},
        {"name": "report", "goal": "Write the synthesis"},
    ]});
    vec![
        ("Handle one", handle("one", read)),
        ("Handle two", handle("two", run)),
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

/// Matrix mode on the folder of the editor, with no tool daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn agents_work_side_by_side_in_the_folder_and_each_card_shows_its_own_diff() {
    let fake = FakeLlm::start_routed(agents_at_work());
    let mut e = editor_on(fake, all_caps(), |_| ()).await;
    let sid = e.open().await;
    let on = json!({"sessionId": sid, "configId": "matrix", "value": "on"});
    e.request("session/set_config_option", on).await.unwrap();
    // Both writes are on the screen before either is answered; the command comes after.
    e.together = 2;
    let go = json!({"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]});
    e.next += 1;
    let id = e.next;
    e.send(json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": go}))
        .await;
    while e.asked("session/request_permission").len() < 2 {
        e.receive().await;
    }
    e.together = 1;
    let done = loop {
        let v = e.receive().await;
        if v["id"] == id && v.get("method").is_none() {
            break v;
        }
    };
    assert_eq!(done["result"]["stopReason"], "end_turn");
    let cards: Vec<Value> = e
        .asked("session/request_permission")
        .iter()
        .map(|c| c["toolCall"].clone())
        .collect();
    assert_eq!(cards.len(), 3, "two writes and a command: {cards:?}");
    let mut ids: Vec<_> = cards.iter().map(|c| c["toolCallId"].to_string()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3, "an editor keeps one card per id: {ids:?}");
    for card in &cards[..2] {
        let diff = &card["content"][0];
        let name = diff["newText"].as_str().unwrap();
        assert_eq!(diff["path"], json!(e.root.join(format!("{name}.txt"))));
    }
    assert_ne!(cards[0]["content"], cards[1]["content"]);
    for n in ["one", "two"] {
        assert_eq!(e.buffers[&e.root.join(format!("{n}.txt"))], n);
    }
    assert_eq!(e.asked("terminal/create").len(), 1);
    // Nothing is said of calls the editor was never told of.
    let known: Vec<_> = e
        .updates("tool_call")
        .iter()
        .map(|u| u["toolCallId"].clone())
        .collect();
    for u in e.updates("tool_call_update") {
        assert!(known.contains(&u["toolCallId"]), "{u}");
    }
    let said: String = e
        .updates("agent_message_chunk")
        .iter()
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    assert!(said.ends_with("All is well."), "{said}");
    // The agents are told where they are.
    let requests = e.fake.requests();
    let child = requests
        .iter()
        .find(|r| r.to_string().contains("Handle one"))
        .unwrap()
        .to_string();
    assert!(child.contains("in the folder they opened"));
}

/// The folder of a closed conversation is no one's: its agents stop, and what was done is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_a_conversation_stops_its_agents() {
    let fake = FakeLlm::start_routed(agents_at_work());
    let mut e = editor_on(fake, all_caps(), |_| ()).await;
    let sid = e.open().await;
    let on = json!({"sessionId": sid, "configId": "matrix", "value": "on"});
    e.request("session/set_config_option", on).await.unwrap();
    // Nobody answers the two cards.
    e.together = 9;
    let go = json!({"sessionId": sid, "prompt": [{"type": "text", "text": "go"}]});
    e.send(json!({"jsonrpc": "2.0", "id": 99, "method": "session/prompt", "params": go}))
        .await;
    while e.asked("session/request_permission").len() < 2 {
        e.receive().await;
    }
    e.request("session/close", json!({"sessionId": sid}))
        .await
        .unwrap();
    let runs = e.engine.state.sessions.fan_out().unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while runs.running(&sid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the agents stopped");
    assert!(e.buffers.is_empty(), "{:?}", e.buffers);
}
