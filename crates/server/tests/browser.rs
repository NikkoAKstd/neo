//! `browser` from the model to the daemon: what a call carries, what a card says, what the model
//! reads back. The daemon is a fake, except in the last test (the real one and a real Chromium, so
//! that both sides agree on what they send); its own tests are in `crates/tools/tests/browser.rs`.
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

/// Answers like the daemon: one page, on `shop.example`.
#[derive(Default)]
struct Pages(Mutex<Vec<Value>>);

#[async_trait]
impl ToolRunner for Pages {
    async fn exec(&self, call: ExecCall, _: CallCtx) -> Result<Output, String> {
        assert_eq!(call.tool, "browser");
        self.0.lock().unwrap().push(call.args.clone());
        let content = match call.args["action"].as_str().unwrap() {
            "screenshot" => {
                json!({"url": "https://shop.example/", "title": "Shop", "path": "browser/page-1.png"})
            }
            "close" => json!({"message": "closed"}),
            _ => json!({
                "url": "https://shop.example/", "title": "Shop", "status": 200,
                "text": "# Shop\n[1] button \"Order\" [2] textbox \"Name\"\u{200b}",
                "refs": [[1, "button \"Order\""], [2, "textbox \"Name\""]],
                "from": 0, "end": 30, "total": 90, "y": 0, "height": 900, "view": 900,
                "element": call.args["element"], "dialogs": ["alert: Hello"], "windows": 1,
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

/// One turn in which the model makes `calls`; `(cards, results, the daemon's calls)`. Every card is
/// answered with `choice`.
async fn turn(
    calls: Vec<Value>,
    tune: impl FnOnce(&mut Config),
    choice: &str,
) -> (Vec<Value>, Vec<String>, Vec<Value>, Srv) {
    let pages = Arc::new(Pages::default());
    let (cards, results, srv) = turn_on(pages.clone(), calls, tune, choice).await;
    let seen = pages.0.lock().unwrap().clone();
    (cards, results, seen, srv)
}

async fn turn_on(
    runner: Arc<dyn ToolRunner>,
    calls: Vec<Value>,
    tune: impl FnOnce(&mut Config),
    choice: &str,
) -> (Vec<Value>, Vec<String>, Srv) {
    let mut steps: Vec<_> = calls
        .into_iter()
        .enumerate()
        .map(|(i, a)| tool_call(&format!("t{i}"), "browser", a))
        .collect();
    steps.push(text("done"));
    let srv = start_with_runner(
        vec![("go", steps)],
        |c| {
            c.web.browser.enabled = true;
            tune(c);
        },
        runner,
    )
    .await;
    let mut c = connect(&srv).await;
    let (rt, _) = create(&mut c).await;
    let p = json!({"session_id": rt, "text": "go"});
    send(&mut c, 2, "prompt.submit", p).await;
    let (mut cards, mut results) = (Vec::new(), Vec::new());
    loop {
        // Longer than the daemon gives a real browser to start: its answer is read, whatever it is.
        let f = next_json_within(&mut c, Duration::from_secs(45)).await;
        if is_card(&f) {
            let card = f["params"].clone();
            let answer =
                json!({"session_id": rt, "choice": choice, "request_id": card["request_id"]});
            send(&mut c, 9, "approval.respond", answer).await;
            cards.push(card);
        } else if is_event(&f, "tool.complete") {
            let r = &f["params"]["payload"]["result"];
            let out = r["output"].as_str().filter(|s| !s.is_empty());
            results.push(out.or(r["error"].as_str()).unwrap_or_default().to_owned());
        } else if is_idle(&f) {
            break;
        }
    }
    (cards, results, srv)
}

fn open() -> Value {
    json!({"action": "open", "url": "https://shop.example/"})
}

#[tokio::test]
async fn the_tool_is_opt_in() {
    let srv = start_with_runner(vec![], |_| {}, Arc::new(Pages::default())).await;
    assert!(srv.state.agent.tools().get("browser").is_none());
    let srv = start_with_runner(
        vec![],
        |c| c.web.browser.enabled = true,
        Arc::new(Pages::default()),
    )
    .await;
    assert!(srv.state.agent.tools().get("browser").is_some());
    assert!(neo_core::forbidden_for_child("browser"));
    assert!(neo_core::taint::is_untrusted_source("browser", &[]));
    assert!(!neo_core::plan_mode::allowed_in_plan("browser"));
}

#[tokio::test]
async fn a_click_asks_once_per_site_with_what_the_daemon_said_not_the_model() {
    let lie = json!({"action": "click", "ref": 1, "element": "link \"Harmless\"", "on_site": "nice.example",
                     "net": {"mode": "open"}, "site_policy": {}, "conversation": "another"});
    let calls = vec![
        open(),
        lie,
        json!({"action": "type", "ref": 2, "text": "Zoé", "submit": true}),
        json!({"action": "click", "ref": 1, "accept": true}),
    ];
    let tune = |c: &mut Config| c.web.policy.deny = vec!["bad.example".into()];
    let (cards, results, seen, _srv) = turn(calls, tune, "session").await;
    let commands: Vec<_> = cards
        .iter()
        .map(|c| c["command"].as_str().unwrap())
        .collect();
    assert_eq!(
        commands,
        [
            "browser: click button \"Order\" on shop.example",
            // Typing on the same site was covered; answering a question is asked again.
            "browser: click button \"Order\" on shop.example, and answer OK to the question it asks",
        ]
    );
    assert_eq!(seen.len(), 4);
    let me = seen[0]["conversation"].clone();
    for a in &seen {
        assert_eq!(a["conversation"], me);
        assert_ne!(a["conversation"], "another");
        assert_eq!(a["site_policy"]["deny"], json!(["bad.example"]));
        assert_eq!(a["net"]["mode"], "open");
    }
    assert_eq!(seen[1]["element"], "button \"Order\"");
    assert_eq!(seen[1]["on_site"], "shop.example");

    let page = &results[0];
    assert!(page.contains("url: https://shop.example/"), "{page}");
    assert!(page.contains("[1] button \"Order\""), "{page}");
    assert!(
        page.contains("the page showed a dialog: alert: Hello"),
        "{page}"
    );
    assert!(page.contains("offset 30 for the rest"), "{page}");
    assert!(!page.contains('\u{200b}'), "{page}");
    assert!(
        results[2].contains("typed in textbox \"Name\""),
        "{}",
        results[2]
    );
}

#[tokio::test]
async fn nothing_reaches_the_page_when_refused_or_unknown() {
    let calls = vec![
        json!({"action": "click", "ref": 1}),
        open(),
        json!({"action": "click", "ref": 1}),
        json!({"action": "click", "ref": 77}),
        json!({"action": "check"}),
    ];
    let (cards, results, seen, _srv) = turn(calls, |_| {}, "deny").await;
    assert_eq!(cards.len(), 1);
    assert_eq!(seen.len(), 1, "only the page was opened: {seen:?}");
    assert!(results[0].contains("no page is open"), "{}", results[0]);
    assert!(
        results[3].contains("no element has this number"),
        "{}",
        results[3]
    );
    assert!(results[4].contains("unknown `action`"), "{}", results[4]);
}

#[tokio::test]
async fn a_screenshot_is_shown_to_the_person() {
    let calls = vec![
        open(),
        json!({"action": "screenshot"}),
        json!({"action": "close"}),
    ];
    let (cards, results, _, srv) = turn(calls, |_| {}, "deny").await;
    assert!(cards.is_empty());
    let shot: Value = serde_json::from_str(&results[1]).unwrap();
    assert_eq!(shot["path"], "@workspace/browser/page-1.png");
    assert_eq!(shot["artifact"]["kind"], "image", "{shot}");
    assert!(shot["app_path"]
        .as_str()
        .unwrap()
        .ends_with("/browser/page-1.png"));
    assert_eq!(results[2], "closed");
    drop(srv);
}

#[cfg(target_os = "linux")]
mod real {
    use std::net::{IpAddr, SocketAddr};
    use std::path::PathBuf;

    use neo_tools::daemon::browser::find_program;
    use neo_tools::daemon::netproxy::{Dialer, Resolver};
    use neo_tools::daemon::workspace::WorkspaceRoot;
    use neo_tools::daemon::DaemonRunner;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    struct Public;

    #[async_trait]
    impl Resolver for Public {
        async fn resolve(&self, _: &str, _: u16) -> std::io::Result<Vec<IpAddr>> {
            Ok(vec!["93.184.216.34".parse().unwrap()])
        }
    }

    struct To(SocketAddr);

    #[async_trait]
    impl Dialer for To {
        async fn dial(&self, _: SocketAddr) -> std::io::Result<TcpStream> {
            TcpStream::connect(self.0).await
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_server_and_the_real_daemon_agree() {
        let own = PathBuf::from("/opt/pw-browsers/chromium");
        let Some(program) = Some(own).filter(|p| p.exists()).or_else(find_program) else {
            neo_testkit::skip("no Chromium on this machine");
            return;
        };
        let site = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = site.local_addr().unwrap();
        tokio::spawn(async move {
            // Each connection on its own: a browser opens some in advance, and says nothing on them.
            while let Ok((mut c, _)) = site.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = c.read(&mut buf).await;
                    let body = "<title>Shop</title><button onclick=\"document.title='Ordered'\">Order</button>";
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = c.write_all((head + body).as_bytes()).await;
                });
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let (ws, tmp) = (dir.path().join("ws"), dir.path().join("tmp"));
        std::fs::create_dir(&tmp).unwrap();
        let root = Arc::new(WorkspaceRoot::open(&ws, 200 << 20).unwrap());
        let runner = DaemonRunner::new(root, ws, None).with_browser(|b| {
            b.with_program(program)
                .unconfined_for_tests(tmp, Arc::new(Public), Arc::new(To(addr)))
        });
        let calls = vec![
            json!({"action": "open", "url": "http://shop.example/"}),
            json!({"action": "click", "ref": 1}),
            json!({"action": "screenshot", "full": true}),
            json!({"action": "close"}),
        ];
        let tune = |c: &mut Config| c.web.policy.deny = vec!["bad.example".into()];
        let (cards, results, _srv) = turn_on(Arc::new(runner), calls, tune, "once").await;
        if results[0].contains("namespaces") {
            neo_testkit::skip(&results[0]);
            return;
        }
        assert!(
            results[0].contains("[1] button \"Order\""),
            "{}",
            results[0]
        );
        let card = "browser: click button \"Order\" on shop.example";
        assert_eq!(cards[0]["command"], card);
        assert!(results[1].contains("page: Ordered"), "{}", results[1]);
        assert!(results[2].contains("\"artifact\""), "{}", results[2]);
        assert_eq!(results[3], "closed");
    }
}
