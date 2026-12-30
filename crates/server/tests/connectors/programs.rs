//! The API of neo (`/v1`), called by the programs of others as they are installed: only the address, the key and the
//! name of the model change. `contract`: neo answers with a fake model. `live`: with a real one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use neo_server::openai_api::new_key;
use neo_store::NewApiKey;
use neo_testkit::Scripted;
use serde_json::{json, Value};

use crate::bench::{check, settings, Step, Suite};
use crate::support::{call, can_write, connect, ran, text, writes_a_file, Srv, LOGIN};

/// The name of the program, what runs it, and its script.
const PROGRAMS: [(&str, &str, &str); 4] = [
    ("OpenAI for Python", "python3", "client.py"),
    ("OpenAI for JavaScript", "node", "client.mjs"),
    ("AI SDK", "node", "ai-sdk.mjs"),
    ("llm (command line)", "python3", "llm-cli.py"),
];

/// The conversation of the question that needs an approval (`X-Neo-Conversation`).
const WRITE: &str = "write";

/// A real provider of models.
struct Model {
    url: String,
    name: String,
    key: String,
}

struct Bench {
    srv: Srv,
    key: String,
    key_id: String,
}

async fn neo(routes: Vec<(&str, Vec<Scripted>)>, model: Option<&Model>, per_minute: u32) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    if let Some(m) = model {
        std::fs::write(
            dir.path().join(".env"),
            format!("NEO_TEST_MODEL_KEY={}\n", m.key),
        )
        .unwrap();
    }
    let tune = |c: &mut neo_store::config::Config| {
        c.api.enabled = true;
        c.api.max_per_minute = per_minute;
        if let Some(m) = model {
            c.llm.base_url = m.url.clone();
            c.llm.model = m.name.clone();
            c.llm.api_key_env = "NEO_TEST_MODEL_KEY".into();
        }
    };
    let srv = crate::support::start_in(dir, routes, tune).await;
    can_write(&srv);
    let (key, hash) = new_key().unwrap();
    let new = NewApiKey {
        owner: LOGIN.into(),
        name: "program".into(),
        hash,
        agents: vec!["default".into()],
        wait_cards: true,
        memory: false,
        expires_at: None,
    };
    let key_id = srv.state.store.api_key_create(new).await.unwrap().id;
    Bench { srv, key, key_id }
}

/// Where the clients are installed (`scripts/openai-clients/README.md`).
fn clients() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/openai-clients")
}

impl Bench {
    /// Runs the program to its end. Its output holds the step that failed, never an answer.
    async fn program(&self, runs: &str, script: &str, step: &str, real: bool) -> Step {
        let asked = match real {
            true => json!({
                "whole": "Answer with one word: hello",
                "stream": "Answer with one word: hello",
                "write": "Use the tool write_file to write the word ok in the file a.txt. Then answer with one word: done",
            }),
            false => {
                json!({"whole": "whole", "stream": "stream", "write": "write", "fails": "fails"})
            }
        };
        let out = tokio::process::Command::new(runs)
            .arg(script)
            .current_dir(clients())
            .env("NEO_URL", format!("http://{}/v1", self.srv.addr))
            .env("NEO_KEY", &self.key)
            .env("NEO_ASK", asked.to_string())
            .env("NEO_STEP", step)
            .env("NEO_REAL", if real { "1" } else { "0" })
            .env("NO_PROXY", "127.0.0.1")
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| format!("{runs} is installed"))?;
        if out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "ok" {
            return Ok(());
        }
        // With a real model, what a library says of an error may repeat an answer: only the kind of error is shown.
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        let kind = said
            .lines()
            .rev()
            .find(|l| l.contains("Error"))
            .unwrap_or("no reason given");
        let kind = if real {
            kind.split(':').next().unwrap_or_default()
        } else {
            kind
        };
        Err(format!("{script} goes to its end ({})", kind.trim()))
    }

    /// The person approves the card of the program, in neo.
    async fn person(&self) {
        let store = &self.srv.state.store;
        let id = loop {
            if let Some(id) = store.api_conversation(&self.key_id, WRITE).await.unwrap() {
                break id;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let mut c = connect(&self.srv).await;
        // A real model may ask more than once.
        for n in 0i64.. {
            let r = call(
                &mut c,
                100 + 2 * n,
                "session.resume",
                json!({"session_id": id.0}),
            )
            .await;
            let r = &r["result"];
            let card: &Value = &r["pending_approval"]["request_id"];
            if card.is_string() {
                let yes =
                    json!({"session_id": r["session_id"], "choice": "once", "request_id": card});
                call(&mut c, 101 + 2 * n, "approval.respond", yes).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn whole_way(&self, runs: &str, script: &str, real: bool) -> Step {
        tokio::select! {
            got = self.program(runs, script, "", real) => got?,
            () = self.person() => {}
        }
        let wrote = ran(&self.srv, "write_file");
        check(
            if real { wrote >= 1 } else { wrote == 1 },
            "the approved action runs once",
        )
    }
}

pub async fn contract() {
    let suite = Suite::new("programs", "contract");
    let hello = || vec![Scripted::Text(vec!["Hello".into(), " there".into()])];
    for (name, runs, script) in PROGRAMS {
        let body = async {
            let routes = vec![
                ("whole", hello()),
                ("stream", hello()),
                ("write", writes_a_file()),
                // One failure, then an answer: a client that asked again would get it.
                ("fails", vec![Scripted::Status(400), text("Asked again.")]),
            ];
            let b = neo(routes, None, 600).await;
            b.whole_way(runs, script, false).await?;
            // Whole, streamed, approved (two calls), failed: nothing was sent twice.
            check(b.srv.fake.requests().len() == 5, "nothing is asked twice")
        };
        suite.run(name, &[], body).await;
        let limit = async {
            let b = neo(vec![("whole", hello())], None, 1).await;
            b.program(runs, script, "limit", false).await?;
            check(
                b.srv.fake.requests().len() == 1,
                "a call past the limit asks nothing of the model",
            )
        };
        suite.run(&format!("{name}: rate limit"), &[], limit).await;
    }
    suite.finish();
}

pub async fn live() {
    let suite = Suite::new("programs", "live");
    let needed = [
        "NEO_LIVE_MODEL_URL",
        "NEO_LIVE_MODEL_NAME",
        "NEO_LIVE_MODEL_KEY",
    ];
    let Some(s) = settings(&suite, &needed) else {
        return;
    };
    let get = |i: usize| s[needed[i]].trim().to_owned();
    let mut model = Model {
        url: get(0),
        name: get(1),
        key: get(2),
    };
    for (name, runs, script) in PROGRAMS {
        suite
            .run(name, &[], async {
                neo(vec![], Some(&model), 600)
                    .await
                    .whole_way(runs, script, true)
                    .await
            })
            .await;
    }
    // A key the provider does not know: the program gets an error, without the key.
    model.key = "sk-0-not-a-key".into();
    let refused = async {
        let b = neo(vec![], Some(&model), 600).await;
        let r = reqwest::Client::new()
            .post(format!("http://{}/v1/chat/completions", b.srv.addr))
            .bearer_auth(&b.key)
            .header("content-type", "application/json")
            .body(
                json!({"model": "neo/default", "messages": [{"role": "user", "content": "hello"}]})
                    .to_string(),
            )
            .send()
            .await
            .map_err(|_| "neo answers")?;
        check(r.status().is_server_error(), "the turn fails")?;
        let said = r.text().await.unwrap_or_default();
        check(
            !said.contains(&model.key),
            "the error does not hold the key",
        )
    };
    suite.run("wrong key of the provider", &[], refused).await;
    suite.finish();
}
