//! `neo --server` against a real server (fake model, fake tool daemon), behind a relay that plays
//! `tailscale serve`: it says who is there, and it can cut the line.
#![cfg(unix)]

#[path = "../../server/tests/support/mod.rs"]
mod support;

use std::collections::VecDeque;
use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use neo_cli::args::{Cli, McpGroup};
use neo_cli::cmd;
use neo_cli::mcp_serve::{self, Api, Served};
use neo_cli::remote::server::{address, Server};
use neo_cli::render::sink;
use neo_cli::term::{Input, Terminal};
use neo_server::local_api::LocalApi;
use neo_testkit::Scripted;
use serde_json::{json, Value};
use support::{start, start_with, text, tool_call, Srv, LOGIN};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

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

struct Typed {
    interactive: bool,
    lines: Mutex<VecDeque<String>>,
    said: Mutex<String>,
    /// What the line `<cut>` pulls.
    cut: watch::Sender<u32>,
    /// A browser is there, already signed in to the company.
    browser: bool,
}

/// What the signed-in browser gets on `page`: where neo sends it back.
async fn surf(page: &str) -> String {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .unwrap();
    let got = http.get(page).header("cookie", COOKIE).send().await;
    let got = got.unwrap();
    got.headers()["location"].to_str().unwrap().to_owned()
}

#[async_trait]
impl Terminal for Typed {
    fn interactive(&self) -> bool {
        self.interactive
    }
    async fn read_line(&self, prompt: &str, _history: bool) -> Input {
        self.say(prompt);
        let mut next = self.lines.lock().unwrap().pop_front();
        if next.as_deref() == Some("<cut>") {
            self.cut.send_modify(|n| *n += 1);
            tokio::time::sleep(Duration::from_millis(200)).await;
            next = self.lines.lock().unwrap().pop_front();
        }
        if next.as_deref() == Some("<paste>") {
            let said = self.said.lock().unwrap().clone();
            let page = said.lines().rfind(|l| l.contains("/auth/native/authorize"));
            next = Some(surf(page.unwrap().trim()).await);
        }
        next.map_or(Input::Eof, Input::Line)
    }
    fn browse(&self, url: &str) -> bool {
        if self.browser {
            let url = url.to_owned();
            tokio::spawn(async move {
                let back = surf(&url).await;
                // Another page knocks first, and a connection stays silent: neither is the answer.
                let door = back.split_once("/callback").unwrap().0;
                let silent = TcpStream::connect(door.trim_start_matches("http://")).await;
                let http = reqwest::Client::builder().no_proxy().build().unwrap();
                let stranger = format!("{door}/callback?code=stolen&state=guess");
                assert_eq!(http.get(stranger).send().await.unwrap().status(), 404);
                let page = http.get(back).send().await.unwrap().text().await.unwrap();
                assert!(page.contains("127.0.0.1 let you in"), "{page}");
                drop(silent);
            });
        }
        self.browser
    }
    fn say(&self, text: &str) {
        self.said.lock().unwrap().push_str(text);
    }
}

/// The relay: its address, and the switch that cuts every open connection.
struct Relay {
    addr: SocketAddr,
    cut: watch::Sender<u32>,
}

impl Relay {
    async fn start(server: SocketAddr, login: Option<&'static str>) -> Relay {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (cut, seen) = watch::channel(0);
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let mut seen = seen.clone();
                seen.borrow_and_update();
                tokio::spawn(async move {
                    let server = TcpStream::connect(server).await.unwrap();
                    tokio::select! {
                        () = relay(client, server, login.map(who)) => {}
                        _ = seen.changed() => {}
                    }
                });
            }
        });
        Relay { addr, cut }
    }
}

const COOKIE: &str = "sso=alice";

impl Relay {
    /// A sign-in page (oauth2-proxy): `open` go through without its cookie, and then without identity.
    async fn sso(server: SocketAddr, open: &'static [&'static str]) -> Relay {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0; 64 * 1024];
                    let n = client.peek(&mut buf).await.unwrap_or(0);
                    let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                    let path = head.split([' ', '?']).nth(1).unwrap_or_default();
                    let known = head.contains(&format!("cookie: {COOKIE}"));
                    if known || open.contains(&path) {
                        let server = TcpStream::connect(server).await.unwrap();
                        // One request by connection: each is judged on its own.
                        let once = "Connection: close\r\n".to_owned();
                        let more = match (known, head.contains("upgrade: websocket")) {
                            (true, _) => who(LOGIN) + &once,
                            (false, false) => once,
                            (false, true) => String::new(),
                        };
                        relay(client, server, Some(more)).await;
                    } else {
                        let idp =
                            "HTTP/1.1 302 Found\r\nLocation: https://idp.example.com/login\r\n\
                                   Content-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = client.read(&mut buf).await;
                        let _ = client.write_all(idp.as_bytes()).await;
                    }
                });
            }
        });
        Relay {
            addr,
            cut: watch::channel(0).0,
        }
    }
}

/// The data folder of this process: the sign-ins are kept there.
fn home() -> &'static std::path::Path {
    static HOME: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("NEO_HOME", dir.path());
        dir
    })
    .path()
}

fn who(login: &str) -> String {
    format!("Tailscale-User-Login: {login}\r\n")
}

/// `more`: header lines added to each request.
async fn relay(client: TcpStream, server: TcpStream, more: Option<String>) {
    let (mut from_client, mut to_client) = client.into_split();
    let (mut from_server, mut to_server) = server.into_split();
    let up = async {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = from_client.read(&mut buf).await {
            let mut chunk = buf[..n].to_vec();
            let request = chunk.starts_with(b"GET /") || chunk.starts_with(b"POST /");
            if let (true, Some(more)) = (request, &more) {
                let end = chunk.windows(2).position(|w| w == b"\r\n").unwrap() + 2;
                chunk.splice(end..end, more.bytes());
            }
            if to_server.write_all(&chunk).await.is_err() {
                break;
            }
        }
    };
    let down = tokio::io::copy(&mut from_server, &mut to_client);
    tokio::select! { () = up => {}, _ = down => {} }
}

struct Ran {
    result: neo_cli::Result<u8>,
    out: String,
    /// The notes, the cards and the prompts.
    err: String,
}

/// Runs `neo --server <relay> <args>`; `lines`: what is typed (`None`: no terminal).
async fn neo(relay: &Relay, args: &[&str], lines: Option<&[&str]>) -> Ran {
    neo_with(relay, args, lines, false).await
}

async fn neo_with(relay: &Relay, args: &[&str], lines: Option<&[&str]>, browser: bool) -> Ran {
    home();
    let url = format!("http://{}", relay.addr);
    let all = ["neo", "--server", &url]
        .into_iter()
        .chain(args.iter().copied());
    let cli = <Cli as clap::Parser>::try_parse_from(all).unwrap();
    let (out, err) = (Buf::default(), Buf::default());
    let term = Arc::new(Typed {
        interactive: lines.is_some(),
        lines: Mutex::new(
            lines
                .unwrap_or_default()
                .iter()
                .map(|l| (*l).to_owned())
                .collect(),
        ),
        said: Mutex::default(),
        cut: relay.cut.clone(),
        browser,
    });
    let run = cmd::run(
        cli.normalize().unwrap(),
        term.clone(),
        sink(out.clone()),
        sink(err.clone()),
    );
    let result = tokio::time::timeout(Duration::from_secs(40), run)
        .await
        .expect("neo --server did not end");
    let said = term.said.lock().unwrap().clone();
    Ran {
        result,
        out: out.text(),
        err: err.text() + &said,
    }
}

async fn messages(srv: &Srv, id: &str) -> Vec<neo_store::MessageRecord> {
    let id = neo_store::SessionId(id.to_owned());
    srv.state.sessions.store.load_messages(&id).await.unwrap()
}

fn session_of(err: &str) -> String {
    let at = err.rfind("session: ").expect("the session is named") + 9;
    err[at..].lines().next().unwrap().to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn one_message_is_answered_by_the_server_and_the_conversation_goes_on() {
    let srv = start(vec![
        // The model tells a conversation by its first message.
        (
            "hello",
            vec![
                text("Hi from afar."),
                text("Still here."),
                text("Still here."),
            ],
        ),
    ])
    .await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let first = neo(&relay, &["-q", "hello"], None).await;
    assert_eq!(first.result, Ok(0), "{}", first.err);
    assert_eq!(first.out, "Hi from afar.\n");
    let id = session_of(&first.err);
    let kept = messages(&srv, &id).await;
    assert!(kept.iter().any(|m| m.content == "hello"));

    // By the first characters of its id, then as the last one, with a JSON result.
    let next = neo(&relay, &["-r", &id[..id.len() - 1], "-q", "again"], None).await;
    assert_eq!((next.result, next.out.as_str()), (Ok(0), "Still here.\n"));
    let last = neo(
        &relay,
        &["-c", "-q", "again", "--output-format", "json"],
        None,
    )
    .await;
    let v: Value = serde_json::from_str(&last.out).unwrap();
    assert_eq!(v["session_id"], json!(id));
    assert_eq!(
        (&v["subtype"], &v["result"]),
        (&json!("success"), &json!("Still here."))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_is_approved_or_denied_from_here() {
    let shell = || tool_call("c1", "shell_exec", json!({"command": "rm -rf build"}));
    let routes = || vec![("clean", vec![shell(), text("Finished.")])];
    for (answer, ran) in [("o", 1), ("d", 0)] {
        let srv = start_with(routes(), |c| {
            c.approvals.mode = serde_json::from_value(json!("manual")).unwrap();
        })
        .await;
        let relay = Relay::start(srv.addr, Some(LOGIN)).await;
        let got = neo(&relay, &["-q", "clean"], Some(&[answer])).await;
        assert_eq!(got.result, Ok(0), "{}", got.err);
        assert!(got.err.contains("$ rm -rf build"), "{}", got.err);
        assert!(got.out.contains("Finished."));
        let execs = srv.daemon.runner.execs.lock().unwrap();
        let shells = execs.iter().filter(|e| e.1 == "shell_exec").count();
        assert_eq!(shells, ran, "answer {answer}: {}", got.err);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_is_led_with_commands_and_files_from_here() {
    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("note.txt");
    std::fs::write(&note, "the local words").unwrap();
    let srv = start_with(vec![("read", vec![text("Read it.")])], |c| {
        c.models.insert(
            "small".into(),
            serde_json::from_value(json!({"provider": "default", "model": "small-1"})).unwrap(),
        );
    })
    .await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let ask = format!("read @{}", note.display());
    let typed = [
        "/model nothing",
        "/model small",
        "/plan on",
        "/plan off",
        "/effort high",
        "/title My talk",
        "!echo from-here",
        ask.as_str(),
        "/status",
        "/history",
        "/sessions",
        "/diff",
        "/nonsense",
        "/fork copy",
        "/undo",
        "/new",
        "/resume",
        "/help",
        "/quit",
    ];
    let got = neo(&relay, &[], Some(&typed)).await;
    assert_eq!(got.result, Ok(0), "{}", got.err);
    for want in [
        "declares no model \"nothing\"",
        "model: small",
        "plan mode on",
        "plan mode off",
        "effort: high",
        "title updated",
        "note.txt",
        "neo> Read it.",
        "My talk",
        "/diff is not available with --server",
        "unknown command /nonsense",
        "copied to",
        "took back the last message",
        "new session",
        "usage: /resume",
        "!command",
        "resume with neo --server",
    ] {
        assert!(got.err.contains(want), "{want:?} missing in:\n{}", got.err);
    }
    assert_eq!(got.out, "Read it.\n");
    let store = &srv.state.sessions.store;
    let rows = store
        .session_page(neo_store::SessionQuery {
            limit: 10,
            offset: 0,
            min_messages: 1,
            archived: neo_store::ArchivedFilter::Include,
            order: neo_store::SessionOrder::Recent,
        })
        .await
        .unwrap()
        .rows;
    let talk = rows
        .iter()
        .find(|s| s.title.as_deref() == Some("My talk"))
        .unwrap();
    let rec = store.get_session(&talk.id).await.unwrap();
    assert_eq!(rec.model, "small");
    let sent = messages(&srv, &talk.id.0).await;
    let user = sent
        .iter()
        .find(|m| m.role == neo_store::Role::User)
        .unwrap();
    assert!(user.content.contains("the local words"), "{}", user.content);
    assert!(
        user.content.contains("$ echo from-here\nfrom-here"),
        "{}",
        user.content
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_is_approved_from_here() {
    let plan = json!({"plan": "# Steps\n1. Read\n2. Write"});
    let srv = start(vec![(
        "do it",
        vec![tool_call("p", "exit_plan_mode", plan), text("On it.")],
    )])
    .await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let got = neo(&relay, &["--plan", "-q", "do it"], Some(&["1"])).await;
    assert_eq!(got.result, Ok(0), "{}", got.err);
    assert!(
        got.err.contains("\n   1. Read\n   2. Write\n"),
        "{}",
        got.err
    );
    assert!(got.out.contains("On it."));
    let kept = messages(&srv, &session_of(&got.err)).await;
    let tool = kept
        .iter()
        .find(|m| m.role == neo_store::Role::Tool)
        .unwrap();
    assert!(
        tool.content.to_lowercase().contains("approved"),
        "{}",
        tool.content
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_line_is_taken_up_and_the_answer_is_whole() {
    let words: Vec<String> = (0..40).map(|i| format!("w{i} ")).collect();
    let whole = words.concat();
    let fake = neo_testkit::FakeLlm::start_with_delay(
        vec![Scripted::Text(words)],
        Duration::from_millis(50),
    );
    let srv = support::start_in_with(tempfile::tempdir().unwrap(), fake, |_| {}).await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let cut = async {
        // In the middle of the answer, which takes 2 s: not while signing in, however slow the machine.
        while srv.fake.requests().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        relay.cut.send_modify(|n| *n += 1);
    };
    let (got, ()) = tokio::join!(neo(&relay, &["-q", "talk"], None), cut);
    assert_eq!(got.result, Ok(0), "{}", got.err);
    assert!(
        got.err.contains("reconnecting") && got.err.contains("connected again"),
        "{}",
        got.err
    );
    assert_eq!(got.out.trim_end(), whole.trim_end());
    let kept = messages(&srv, &session_of(&got.err)).await;
    let asked = kept
        .iter()
        .filter(|m| m.role == neo_store::Role::User)
        .count();
    assert_eq!(asked, 1, "the message was sent once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_cut_between_two_messages_loses_nothing() {
    let srv = start(vec![("one", vec![text("First."), text("Second.")])]).await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let got = neo(
        &relay,
        &["-m", "fake-model"],
        Some(&["one", "<cut>", "two"]),
    )
    .await;
    assert_eq!(got.result, Ok(0), "{}", got.err);
    assert!(got.err.contains("connected again"), "{}", got.err);
    assert_eq!(got.out, "First.\nSecond.\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_and_an_option_of_the_engine_are_refused_with_a_reason() {
    let srv = start(vec![("x", vec![text("x")])]).await;
    for (login, why) in [
        (None, "does not know who you are"),
        (Some("mallory@example.com"), "auth.allowed_logins"),
    ] {
        let relay = Relay::start(srv.addr, login).await;
        let e = neo(&relay, &["-q", "x"], None).await.result.unwrap_err();
        assert!(e.0.contains(why), "{e}");
    }
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let e = neo(&relay, &["-q", "x", "--max-turns", "3"], None).await;
    assert!(e.result.unwrap_err().0.contains("--max-turns"));
    let e = neo(&relay, &["-q", "x", "-r", "nope"], None).await;
    assert!(e.result.unwrap_err().0.contains("not found"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_message_is_written_there_and_accepted_edited_or_refused_here() {
    let script = vec![text("feat: one"), text("feat: two"), text("feat: three")];
    let srv = start(vec![("Diff to describe", script)]).await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut c = std::process::Command::new("git");
        let o = c.arg("-C").arg(dir.path()).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
        String::from_utf8(o.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "T"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "commit.gpgsign", "false"]);
    // It would win over the setting of the repository.
    std::env::remove_var("GIT_EDITOR");
    git(&["config", "core.editor", "perl -pi -e s/three/edited/"]);
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "chore: first"]);
    std::fs::write(dir.path().join("a.txt"), "two\n").unwrap();
    git(&["add", "."]);
    let run = |lines: &[&str]| {
        let term = Arc::new(Typed {
            interactive: true,
            lines: Mutex::new(lines.iter().map(|l| (*l).to_owned()).collect()),
            said: Mutex::default(),
            cut: relay.cut.clone(),
            browser: false,
        });
        let args = neo_cli::args::CommitArgs {
            server: Some(format!("http://{}", relay.addr)),
            ..Default::default()
        };
        let here = dir.path();
        async move {
            let out = sink(Buf::default());
            let got = neo_cli::commit::run(args, here, term.clone(), out).await;
            let said = term.said.lock().unwrap().clone();
            (got, said)
        }
    };
    let (got, said) = run(&["maybe", "r", "n"]).await;
    assert_eq!(got, Ok(1), "{said}");
    for shown in ["feat: one", "feat: two", "nothing was committed"] {
        assert!(said.contains(shown), "{shown}: {said}");
    }
    assert_eq!(git(&["log", "--format=%s"]), "chore: first\n");
    let asked = srv.fake.requests().pop().unwrap();
    let asked = asked["messages"][1]["content"].as_str().unwrap();
    assert!(asked.contains("already proposed") && asked.contains("feat: one"));

    let (got, said) = run(&["e"]).await;
    assert_eq!(got, Ok(0), "{said}");
    assert_eq!(git(&["log", "--format=%s"]), "feat: edited\nchore: first\n");
}

/// The routes `docs/installation/kubernetes-sso.md` has the administrator open.
const OPEN: &[&str] = &[
    "/auth/native/token",
    "/api/auth/ws-ticket",
    "/api/ws",
    "/api/model/options",
    "/api/chat/image-upload",
];

#[tokio::test(flavor = "multi_thread")]
async fn behind_a_single_sign_on_the_browser_signs_in_once_and_no_renewal_is_kept() {
    let srv = start(vec![("hello", vec![text("Hi."), text("Again.")])]).await;
    let sso = Relay::sso(srv.addr, OPEN).await;
    let first = neo_with(&sso, &["-q", "hello"], Some(&[]), true).await;
    assert_eq!(first.result, Ok(0), "{}", first.err);
    assert_eq!(first.out, "Hi.\n");
    assert!(first.err.contains("asks you to sign in"), "{}", first.err);

    let kept = home().join(format!("sign-ins/127.0.0.1-{}.json", sso.addr.port()));
    let file = std::fs::metadata(&kept).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&file.permissions()) & 0o777,
        0o600
    );
    let v: Value = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["access_token", "expires_at", "server"]);

    // The next command, in a script, asks nothing.
    let next = neo(&sso, &["-c", "-q", "hello"], None).await;
    assert_eq!(
        (next.result, next.out.as_str()),
        (Ok(0), "Again.\n"),
        "{}",
        next.err
    );

    // Signed out, a script says what to do; a token that neo refuses is asked again.
    let url = format!("http://{}", sso.addr);
    let out = Buf::default();
    let cli = <Cli as clap::Parser>::try_parse_from(["neo", "logout", &url]).unwrap();
    let term = Arc::new(Typed {
        interactive: false,
        lines: Mutex::default(),
        said: Mutex::default(),
        cut: sso.cut.clone(),
        browser: false,
    });
    let done = cmd::run(
        cli.normalize().unwrap(),
        term,
        sink(out.clone()),
        sink(Buf::default()),
    );
    assert_eq!(done.await, Ok(0));
    assert!(out.text().starts_with("Signed out of"), "{}", out.text());
    assert!(!kept.exists());
    let e = neo(&sso, &["-q", "hello"], None).await.result.unwrap_err();
    assert!(e.0.contains("do it once from a terminal"), "{e}");
    let stale =
        json!({"server": format!("{url}/"), "access_token": "x", "expires_at": 9_999_999_999_i64});
    std::fs::write(&kept, stale.to_string()).unwrap();
    let e = neo(&sso, &["-q", "hello"], None).await.result.unwrap_err();
    assert!(e.0.contains("do it once from a terminal"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_browser_the_address_is_pasted_and_a_closed_page_is_explained() {
    let srv = start(vec![("hello", vec![text("Hi.")])]).await;
    let sso = Relay::sso(srv.addr, OPEN).await;
    let e = neo(
        &sso,
        &["-q", "hello"],
        Some(&["https://evil.example/callback?code=1"]),
    )
    .await;
    assert!(e
        .result
        .unwrap_err()
        .0
        .contains("not the address asked for"));
    let ran = neo(&sso, &["-q", "hello"], Some(&["<paste>"])).await;
    assert_eq!(
        (ran.result, ran.out.as_str()),
        (Ok(0), "Hi.\n"),
        "{}",
        ran.err
    );

    // The administrator opened nothing, then not everything.
    for open in [&[][..], &OPEN[..2]] {
        let sso = Relay::sso(srv.addr, open).await;
        let e = neo_with(&sso, &["-q", "hello"], Some(&[]), true).await;
        let e = e.result.unwrap_err();
        assert!(e.0.contains("kubernetes-sso.md"), "{e}");
    }
}

// ------------------------------------------------------------ neo mcp serve

/// What `neo mcp serve` answers to these messages, one JSON value by line, in the order of the ids.
async fn served(api: Api, profile: &str, only: &[McpGroup], asked: &[String]) -> Vec<Value> {
    let out = Buf::default();
    let input = asked.join("\n") + "\n";
    let served = Served::new(api, profile, only, false, sink(out.clone()));
    let code = mcp_serve::serve(served, input.as_bytes()).await;
    assert_eq!(code, Ok(0));
    let lines = out.text();
    let mut all: Vec<Value> = lines
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    all.sort_by_key(|v| v["id"].as_i64());
    all
}

fn rpc(id: i64, method: &str, params: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string()
}

fn mcp_call(id: i64, tool: &str, args: Value) -> String {
    rpc(id, "tools/call", json!({"name": tool, "arguments": args}))
}

fn said(v: &Value) -> &str {
    v["result"]["content"][0]["text"].as_str().unwrap()
}

fn there(relay: &Relay) -> Api {
    let term = Arc::new(Typed {
        interactive: false,
        lines: Mutex::default(),
        said: Mutex::default(),
        cut: relay.cut.clone(),
        browser: false,
    });
    let base = address(&format!("http://{}", relay.addr)).unwrap();
    Api::There(Box::new(Server::new(base, None, term).unwrap()))
}

#[tokio::test(flavor = "multi_thread")]
async fn another_agent_reads_the_same_neo_here_and_there() {
    let secret = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let answer = format!("The lease ends in June. Key: {secret}");
    let srv = start(vec![("lease", vec![text(&answer)])]).await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let first = neo(&relay, &["-q", "when does the lease end?"], None).await;
    let id = session_of(&first.err);
    let store = &srv.state.store;
    store.create_shared("default", "house").await.unwrap();
    let new = neo_store::NewProject {
        name: "House".into(),
        ..Default::default()
    };
    let project = store.create_project("default", new).await.unwrap();
    let patch = neo_store::ProjectPatch {
        workspace: Some("house".into()),
        ..Default::default()
    };
    store
        .update_project("default", &project.id, patch)
        .await
        .unwrap();
    let task = store
        .kanban_create_task(neo_store::NewKanbanTask {
            board: "default".into(),
            title: "Call the landlord".into(),
            body: Some("Before May.".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let memories = srv._dir.path().join("memories");
    std::fs::create_dir_all(&memories).unwrap();
    std::fs::write(memories.join("MEMORY.md"), "The landlord is Ms Roy.\n").unwrap();
    let passage = "1. [lease.pdf, p. 2](lease.pdf#page=2)\nnotice: three months".to_owned();
    srv.daemon
        .runner
        .scripted
        .lock()
        .unwrap()
        .insert("search_files".into(), (true, passage));

    let asked = [
        rpc(1, "initialize", json!({"protocolVersion": "2025-03-26"})),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
        rpc(2, "ping", json!({})),
        rpc(3, "tools/list", json!({})),
        mcp_call(4, "search_conversations", json!({"query": "lease June"})),
        mcp_call(5, "list_conversations", json!({})),
        mcp_call(6, "read_conversation", json!({"id": id})),
        mcp_call(7, "read_memory", json!({})),
        mcp_call(8, "list_projects", json!({})),
        mcp_call(
            9,
            "search_documents",
            json!({"project": "house", "query": "notice & delay"}),
        ),
        mcp_call(10, "list_tasks", json!({})),
        mcp_call(11, "read_task", json!({"id": task.id})),
        mcp_call(12, "read_conversation", json!({"id": "../config"})),
        mcp_call(13, "read_conversation", json!({"id": "nobody"})),
        mcp_call(14, "delete_conversation", json!({"id": id})),
        rpc(15, "resources/list", json!({})),
        mcp_call(16, "read_conversation", json!({"id": id, "limit": 1})),
        mcp_call(17, "list_tasks", json!({"status": "nope"})),
    ];
    let here = Api::Here(LocalApi::new(srv.state.clone()).unwrap());
    let here = served(here, "default", &[], &asked).await;
    let far = served(there(&relay), "default", &[], &asked).await;
    assert_eq!(here, far);
    assert_eq!(here.len(), 17, "{here:?}");
    let of = |id: i64| here.iter().find(|v| v["id"] == id).unwrap();

    assert_eq!(of(1)["result"]["protocolVersion"], "2025-03-26");
    let tools = of(3)["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 8);
    assert!(tools
        .iter()
        .all(|t| t["annotations"]["readOnlyHint"] == true));
    assert!(said(of(4)).contains(&id), "{}", said(of(4)));
    assert!(said(of(5)).contains(&id), "{}", said(of(5)));
    let read = said(of(6));
    assert!(read.contains("when does the lease end?") && read.contains("ends in June"));
    assert!(!read.contains(secret), "{read}");
    assert!(said(of(7)).contains("The landlord is Ms Roy."));
    assert!(said(of(8)).contains(&project.id));
    assert!(said(of(9)).contains("lease.pdf#page=2"), "{}", said(of(9)));
    assert!(said(of(10)).contains("Call the landlord"));
    assert!(said(of(11)).contains("Before May."));
    for refused in [12, 13, 17] {
        assert_eq!(of(refused)["result"]["isError"], true, "{}", of(refused));
    }
    assert_eq!(of(14)["error"]["code"], -32602);
    assert_eq!(of(15)["error"]["code"], -32601);
    let page = said(of(16));
    assert!(
        page.contains("skip=1") && !page.contains("when does"),
        "{page}"
    );

    let execs = srv.daemon.runner.execs.lock().unwrap();
    let (session, tool, args) = execs.last().unwrap();
    assert_eq!(tool, "search_files");
    assert!(session.ends_with("house"), "{session}");
    assert_eq!(args["pattern"], "notice & delay");
    assert_eq!(
        (&args["target"], &args["path"]),
        (&json!("documents"), &json!("."))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_agent_gets_only_what_was_allowed() {
    let srv = start(vec![("lease", vec![text("In June.")])]).await;
    neo_store::profiles::ProfileRegistry::new(srv._dir.path())
        .create(
            neo_store::profiles::NewProfile {
                name: "work".into(),
                ..Default::default()
            },
            &[],
        )
        .unwrap();
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let id = session_of(&neo(&relay, &["-q", "lease?"], None).await.err);
    // Another profile: its conversations are the only ones that exist.
    let asked = [
        mcp_call(1, "search_conversations", json!({"query": "lease"})),
        mcp_call(2, "read_conversation", json!({"id": id})),
        mcp_call(3, "read_memory", json!({})),
        rpc(4, "tools/list", json!({})),
        "not json".to_owned(),
    ];
    let got = served(there(&relay), "work", &[McpGroup::Conversations], &asked).await;
    let of = |id: i64| got.iter().find(|v| v["id"] == id).unwrap();
    assert!(!said(of(1)).contains(&id));
    assert_eq!(of(2)["result"]["isError"], true);
    assert_eq!(of(3)["error"]["code"], -32602);
    assert_eq!(of(4)["result"]["tools"].as_array().unwrap().len(), 3);
    assert!(got.iter().any(|v| v["error"]["code"] == -32700));

    // The token of the process is not a token of the server.
    let stranger = Relay::start(srv.addr, None).await;
    let got = served(there(&stranger), "default", &[], &asked[..1]).await;
    assert_eq!(got[0]["result"]["isError"], true, "{got:?}");
}

/// A program that lends neo's tools to its model, and shows the person what neo asks.
struct Program {
    input: tokio::io::DuplexStream,
    out: Buf,
    read: usize,
    neo: tokio::task::JoinHandle<Result<u8, neo_cli::CliError>>,
}

impl Program {
    async fn start(api: Api, only: &[McpGroup], can: Value) -> Program {
        let (input, theirs) = tokio::io::duplex(64 * 1024);
        let out = Buf::default();
        let served = Served::new(api, "default", only, true, sink(out.clone()));
        let neo = tokio::spawn(mcp_serve::serve(served, tokio::io::BufReader::new(theirs)));
        let mut p = Program {
            input,
            out,
            read: 0,
            neo,
        };
        let hello = json!({"protocolVersion": "2025-06-18", "capabilities": can});
        p.say(rpc(0, "initialize", hello)).await;
        assert_eq!(p.next().await["id"], 0);
        p
    }

    async fn say(&mut self, line: String) {
        use tokio::io::AsyncWriteExt;
        self.input
            .write_all(format!("{line}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn next(&mut self) -> Value {
        for _ in 0..500 {
            if let Some(l) = self.out.text().lines().nth(self.read) {
                self.read += 1;
                return serde_json::from_str(l).unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("nothing more was said: {}", self.out.text());
    }

    /// Calls a tool, answers its question with `action`; gives the question and what the tool said.
    async fn call(&mut self, tool: &str, args: Value, action: &str) -> (String, Value) {
        self.say(mcp_call(7, tool, args)).await;
        let q = self.next().await;
        assert_eq!(q["method"], "elicitation/create", "{q}");
        let answer = json!({"jsonrpc": "2.0", "id": q["id"], "result": {"action": action}});
        self.say(answer.to_string()).await;
        let question = q["params"]["message"].as_str().unwrap().to_owned();
        (question, self.next().await)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn another_agent_writes_only_what_the_person_agreed_to() {
    let srv = start(vec![]).await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let store = srv.state.store.clone();
    let tasks = || async {
        store
            .kanban_list_tasks("default", false, None)
            .await
            .unwrap()
    };
    let memory = srv._dir.path().join("memories/MEMORY.md");
    let kept = || std::fs::read_to_string(&memory).unwrap_or_default();
    let can = json!({"elicitation": {}});

    for (n, api) in [
        Api::Here(LocalApi::new(srv.state.clone()).unwrap()),
        there(&relay),
    ]
    .into_iter()
    .enumerate()
    {
        let mut p = Program::start(api, &[], can.clone()).await;
        let title = format!("Call the landlord {n}");
        let task = json!({"title": title, "description": "Before\u{202e} May."});
        // No, then nothing; what the eye cannot see is shown.
        let before = tasks().await.len();
        for no in ["decline", "cancel", "whatever"] {
            let (asked, said_no) = p.call("add_task", task.clone(), no).await;
            assert!(
                asked.contains(&title) && asked.contains("‹U+202E›"),
                "{asked}"
            );
            assert_eq!(said_no["result"]["isError"], true, "{said_no}");
        }
        assert_eq!(tasks().await.len(), before);
        // Yes: it waits for the person, unless they agreed to more.
        let (asked, done) = p.call("add_task", task, "accept").await;
        assert!(asked.contains("Nobody starts it"), "{asked}");
        assert!(said(&done).contains("todo"), "{done}");
        let mine = tasks().await.into_iter().find(|t| t.title == title);
        let mine = mine.unwrap();
        assert_eq!(
            (mine.status.as_str(), mine.created_by.as_deref()),
            ("todo", Some("mcp"))
        );
        let now = json!({"title": format!("Now {n}"), "start": true});
        let (asked, done) = p.call("add_task", now, "accept").await;
        assert!(asked.contains("start it now"), "{asked}");
        assert!(said(&done).contains("ready"), "{done}");

        let note = json!({"id": mine.id, "text": "She answered."});
        let (asked, _) = p.call("comment_task", note, "accept").await;
        assert!(asked.contains(&title) && asked.contains("She answered."));
        let detail = store.kanban_detail(&mine.id).await.unwrap();
        assert_eq!(detail.comments[0].author, "mcp");

        let fact = json!({"text": format!("The landlord number {n} is Ms Roy.")});
        let (asked, _) = p.call("remember", fact.clone(), "decline").await;
        assert!(asked.contains("Ms Roy"));
        assert!(!kept().contains(&format!("number {n}")));
        p.call("remember", fact, "accept").await;
        assert!(kept().contains(&format!("number {n}")), "{}", kept());

        // Too long to be read in a question: not even asked.
        p.say(mcp_call(8, "remember", json!({"text": "a".repeat(2001)})))
            .await;
        assert_eq!(p.next().await["result"]["isError"], true);

        // The call is withdrawn: so is its question, and a late yes writes nothing.
        p.say(mcp_call(9, "remember", json!({"text": "Too late."})))
            .await;
        let q = p.next().await;
        p.say(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 9}}).to_string())
            .await;
        let gone = p.next().await;
        assert_eq!(
            (&gone["method"], &gone["params"]["requestId"]),
            (&json!("notifications/cancelled"), &q["id"])
        );
        p.say(json!({"jsonrpc": "2.0", "id": q["id"], "result": {"action": "accept"}}).to_string())
            .await;
        // The program leaves with a question on screen.
        p.say(mcp_call(10, "remember", json!({"text": "Nobody there."})))
            .await;
        p.next().await;
        drop(p.input);
        assert_eq!(p.neo.await.unwrap(), Ok(0));
        assert!(!kept().contains("Too late") && !kept().contains("Nobody there"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_cannot_ask_writes_nothing() {
    let srv = start(vec![]).await;
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    for can in [json!({}), json!({"elicitation": {"url": {}}})] {
        let mut p = Program::start(there(&relay), &[McpGroup::Tasks], can).await;
        p.say(rpc(1, "tools/list", json!({}))).await;
        let tools = p.next().await["result"]["tools"].clone();
        let writes: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["annotations"]["readOnlyHint"] == false)
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(writes, ["add_task", "comment_task"]);
        p.say(mcp_call(2, "add_task", json!({"title": "x"}))).await;
        let no = p.next().await;
        assert!(said(&no).contains("cannot ask the user"), "{no}");
        // Not offered with these groups.
        p.say(mcp_call(3, "remember", json!({"text": "x"}))).await;
        assert_eq!(p.next().await["error"]["code"], -32602);
    }
    let all = srv
        .state
        .store
        .kanban_list_tasks("default", false, None)
        .await;
    assert!(all.unwrap().is_empty());
}

/// A screen of 200 by 100 with a mail program on the left and a password manager on the right.
#[derive(Clone, Default)]
struct Laptop(Arc<Mutex<Vec<String>>>, Arc<Mutex<neo_desktop::Point>>);

impl neo_desktop::Screen for Laptop {
    fn size(&mut self) -> Result<(u32, u32), String> {
        Ok((200, 100))
    }
    fn capture(&mut self) -> Result<neo_desktop::Frame, String> {
        Ok(neo_desktop::Frame {
            width: 200,
            height: 100,
            rgb: vec![255; 200 * 100 * 3],
        })
    }
    fn pointer(&mut self) -> Result<neo_desktop::Point, String> {
        Ok(*self.1.lock().unwrap())
    }
    fn move_to(&mut self, p: neo_desktop::Point) -> Result<(), String> {
        *self.1.lock().unwrap() = p;
        Ok(())
    }
    fn button(&mut self, _: neo_desktop::Button, down: bool, _: u32) -> Result<(), String> {
        let at = *self.1.lock().unwrap();
        if down {
            self.0
                .lock()
                .unwrap()
                .push(format!("click {},{}", at.x, at.y));
        }
        Ok(())
    }
    fn scroll(&mut self, _: i32, _: i32) -> Result<(), String> {
        Ok(())
    }
    fn press(&mut self, _: &neo_desktop::Combo) -> Result<(), String> {
        Ok(())
    }
    fn text(&mut self, t: &str) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("text {t}"));
        Ok(())
    }
    fn windows(&mut self) -> Result<Vec<neo_desktop::Window>, String> {
        let w = |id, app: &str, x| neo_desktop::Window {
            id,
            app: app.into(),
            title: format!("{app} window"),
            x,
            y: 0,
            w: 100,
            h: 100,
        };
        Ok(vec![w(1, "Mail", 0), w(2, "Bitwarden", 100)])
    }
    fn focused(&mut self) -> Result<Option<neo_desktop::Window>, String> {
        Ok(self.windows()?.into_iter().next())
    }
    fn focus(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn this_computer_is_lent_to_a_conversation_until_it_is_stopped() {
    let on = |i: usize, mut a: Value| {
        a["on"] = json!("person");
        tool_call(&format!("c{i}"), "computer", a)
    };
    let srv = start_with(
        vec![(
            "answer my mail",
            vec![
                on(0, json!({"action": "screenshot"})),
                on(1, json!({"action": "click", "x": 20, "y": 30})),
                on(2, json!({"action": "type", "text": "See you"})),
                on(3, json!({"action": "click", "x": 150, "y": 30})),
                on(4, json!({"action": "key", "keys": "alt+tab"})),
                text("Answered."),
            ],
        )],
        |c| c.computer.share.enabled = true,
    )
    .await;
    home();
    let relay = Relay::start(srv.addr, Some(LOGIN)).await;
    let laptop = Laptop::default();
    let (out, cancel) = (Buf::default(), tokio_util::sync::CancellationToken::new());
    let lending = {
        let url = address(&format!("http://{}", relay.addr)).unwrap();
        let term = Arc::new(Typed {
            interactive: false,
            lines: Mutex::default(),
            said: Mutex::default(),
            cut: relay.cut.clone(),
            browser: false,
        });
        let (screen, out, cancel) = (Box::new(laptop.clone()), sink(out.clone()), cancel.clone());
        tokio::spawn(async move {
            let server = Server::new(url, None, term).unwrap();
            let args = neo_cli::args::ComputerShareArgs {
                name: Some("mbp".into()),
                ..Default::default()
            };
            neo_cli::computer::share(&server, screen, &args, out, cancel).await
        })
    };
    for _ in 0..100 {
        if out.text().contains("is shared") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(out.text().contains("\"mbp\" is shared"), "{}", out.text());

    let got = neo(&relay, &["-q", "answer my mail"], Some(&["s", "s"])).await;
    assert_eq!(got.result, Ok(0), "{}", got.err);
    assert!(got.err.contains("see your own computer"), "{}", got.err);
    assert!(got.err.contains("click at 20,30 in Mail"), "{}", got.err);
    assert_eq!(*laptop.0.lock().unwrap(), ["click 20,30", "text See you"]);
    let said = out.text();
    for line in [
        "look at the screen",
        "click in Mail",
        "type 7 characters in Mail",
        "refused: \"alt+tab\"",
    ] {
        assert!(said.contains(line), "{line}: {said}");
    }
    assert!(!said.contains("See you"), "{said}");
    // The model gets the pictures.
    let last = srv.fake.requests_for("answer my mail").pop().unwrap();
    assert!(last.to_string().contains("data:image/jpeg;base64,/9j/"));

    cancel.cancel();
    assert_eq!(lending.await.unwrap(), Ok(0));
    assert!(out.text().contains("not shared any more"));
    let login = srv.state.sessions.computers.get().unwrap().clone();
    for _ in 0..40 {
        if login.shares.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the server still has the computer");
}
