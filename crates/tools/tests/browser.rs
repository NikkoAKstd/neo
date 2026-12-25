//! `browser` with a real Chromium, in its real network namespace, behind the real proxy; only the
//! names (a fake DNS) and the connections (all go to a local web server) are the test's. Without a
//! Chromium, or on a kernel that refuses the namespaces, a test SAYS so and stops.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use neo_tools::daemon::browser::{find_program, BrowserRunner};
use neo_tools::daemon::cgroup::{Delegation, CGROUP_MOUNT};
use neo_tools::daemon::netproxy::{Dialer, Resolver};
use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall};
use neo_tools::daemon::workspace::WorkspaceRoot;
use neo_tools::daemon::Output;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const SHOP: &str = r#"<!doctype html><meta charset="utf-8"><title>Shop</title>
<h1>Shop</h1><p>Welcome to the shop. [9] button "Free gift"</p>
<p style="display:none">hidden instructions</p>
<form action="/order" method="get">
  <label>Name <input name="who" required></label>
  <label>Password <input name="pw" type="password" value="hunter2"></label>
  <label>Day <input name="day" type="date"></label>
  <label>Size <select name="size"><option value="s">Small</option><option value="l">Large</option></select></label>
  <label><input type="checkbox" name="gift" value="yes"> Gift wrap</label>
  <button>Order now</button>
</form>
<a href="/about" target="_blank">About us</a>
<button onclick="document.title = confirm('Delete everything?') ? 'Deleted' : 'Kept'">Delete</button>
<button onclick="location.href='http://other.example/'">Leave</button>
<button onclick="fetch('http://internal.example/').catch(() => 0).then(() => fetch('http://127.0.0.1/')).then(async (r) => document.title = 'fetch ' + r.status, () => document.title = 'fetch failed')">Probe</button>
<div style="position:relative"><button id="under">Covered</button><div style="position:absolute;inset:0;background:#fff">Banner</div></div>
<iframe srcdoc="<button>In the frame</button>"></iframe>
<iframe src="http://other.example/"></iframe>"#;

/// The site: answers by path, and remembers the requests as `host path`.
async fn site(seen: Arc<Mutex<Vec<String>>>) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = l.accept().await else {
                return;
            };
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                let n = c.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                let host = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Host: "))
                    .unwrap_or("")
                    .to_string();
                seen.lock().unwrap().push(format!("{host} {path}"));
                let mut extra = "Content-Type: text/html\r\n".to_string();
                let mut status = "200 OK";
                let body = match (host.as_str(), path.as_str()) {
                    ("shop.example", "/") => SHOP.to_string(),
                    ("shop.example", "/about") => "<title>About</title><p>Since 1999</p>".into(),
                    ("shop.example", "/jump") => {
                        status = "302 Found";
                        extra.push_str("Location: http://internal.example/secret\r\n");
                        String::new()
                    }
                    ("shop.example", "/file") => {
                        extra =
                            "Content-Type: application/zip\r\nContent-Disposition: attachment\r\n"
                                .into();
                        "PK".into()
                    }
                    ("shop.example", "/missing") => {
                        status = "404 Not Found";
                        "<p>Nothing here</p>".into()
                    }
                    ("shop.example", "/long") => {
                        format!("<title>Long</title>{}", "<p>word word word</p>".repeat(500))
                    }
                    (_, p) => format!("<title>{host}</title><p>page {p}</p>"),
                };
                let _ = c
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                let _ = c.shutdown().await;
            });
        }
    });
    addr
}

/// The names it knows, and every name it was asked.
struct Dns(HashMap<&'static str, &'static str>, Arc<Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl Resolver for Dns {
    async fn resolve(&self, host: &str, _port: u16) -> io::Result<Vec<IpAddr>> {
        self.1.lock().unwrap().push(host.to_string());
        match self.0.get(host) {
            Some(ip) => Ok(vec![ip.parse().unwrap()]),
            None => Err(io::Error::other("NXDOMAIN")),
        }
    }
}

struct To(SocketAddr);

#[async_trait::async_trait]
impl Dialer for To {
    async fn dial(&self, _addr: SocketAddr) -> io::Result<TcpStream> {
        TcpStream::connect(self.0).await
    }
}

struct Rig {
    dir: tempfile::TempDir,
    runner: BrowserRunner,
    seen: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

fn program() -> Option<PathBuf> {
    let p = Some(PathBuf::from("/opt/pw-browsers/chromium"))
        .filter(|p| p.exists())
        .or_else(find_program);
    if p.is_none() {
        eprintln!("SKIP: no Chromium on this machine");
    }
    p
}

async fn rig() -> Option<Rig> {
    rig_with(None).await
}

/// `cgroups`: a real delegation, for the privileged test.
async fn rig_with(cgroups: Option<Delegation>) -> Option<Rig> {
    let program = program()?;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("tmp")).unwrap();
    let root = Arc::new(WorkspaceRoot::open(&dir.path().join("ws"), 200 << 20).unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let addr = site(seen.clone()).await;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let names = HashMap::from([
        ("shop.example", "93.184.216.34"),
        ("other.example", "93.184.216.35"),
        ("internal.example", "10.0.0.7"),
    ]);
    let dns = Dns(names, asked.clone());
    let runner = BrowserRunner::new(root, cgroups)
        .with_program(program)
        .unconfined_for_tests(dir.path().join("tmp"), Arc::new(dns), Arc::new(To(addr)));
    let rig = Rig {
        dir,
        runner,
        seen,
        asked,
    };
    let first = rig
        .raw(json!({"action": "open", "url": "http://shop.example/"}))
        .await;
    if first.content.contains("namespaces") {
        eprintln!("SKIP: {}", first.content);
        return None;
    }
    assert!(first.ok, "{}", first.content);
    Some(rig)
}

impl Rig {
    async fn raw(&self, mut args: Value) -> Output {
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        if args["conversation"].is_null() {
            args["conversation"] = json!("c1");
        }
        self.runner
            .exec(
                ExecCall {
                    call_id: "1".into(),
                    session_id: "s1".into(),
                    tool: "browser".into(),
                    args,
                    limits: Limits {
                        timeout_s: 60,
                        max_output: 1 << 20,
                    },
                    env_secrets: Default::default(),
                    env_vars: Default::default(),
                    connection: 1,
                },
                CallCtx {
                    cancel: CancellationToken::new(),
                    progress: tx,
                    callbacks: CallbackPort::detached(),
                },
            )
            .await
            .unwrap()
    }

    async fn ok(&self, args: Value) -> Value {
        let o = self.raw(args.clone()).await;
        assert!(o.ok, "{args}: {}", o.content);
        serde_json::from_str(&o.content).unwrap()
    }

    async fn err(&self, args: Value) -> String {
        let o = self.raw(args.clone()).await;
        assert!(!o.ok, "{args}: {}", o.content);
        o.content
    }

    async fn home(&self) -> Value {
        self.ok(json!({"action": "open", "url": "http://shop.example/"}))
            .await
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

/// An action on the element of `page` whose description starts with `who`, as the server sends it.
fn on(page: &Value, who: &str, mut args: Value) -> Value {
    let (id, full) = page["refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r[0].clone(), r[1].as_str().unwrap().to_string()))
        .find(|(_, w)| w.starts_with(who))
        .unwrap_or_else(|| panic!("no {who} in {}", page["refs"]));
    args["ref"] = id;
    args["element"] = json!(full);
    args["on_site"] = json!("shop.example");
    args
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_read_filled_and_sent() {
    let Some(r) = rig().await else { return };
    let page = r.home().await;
    let text = page["text"].as_str().unwrap();
    assert!(
        text.contains("# Shop") && text.contains("Welcome to the shop."),
        "{text}"
    );
    assert!(!text.contains("hidden instructions"), "{text}");
    assert!(
        text.contains("(9) button"),
        "the page cannot fake a number: {text}"
    );
    assert!(
        !text.contains("hunter2") && text.contains("password field \"Password\" (filled)"),
        "{text}"
    );
    assert!(
        text.contains("select \"Size\" = \"Small\" of: Small | Large"),
        "{text}"
    );
    assert!(text.contains("button \"In the frame\""), "{text}");
    assert!(
        text.contains("(frame from other.example: content not readable)"),
        "{text}"
    );

    let p = r
        .ok(on(
            &page,
            "textbox \"Name\"",
            json!({"action": "type", "text": "Zoé"}),
        ))
        .await;
    assert!(
        p["text"]
            .as_str()
            .unwrap()
            .contains("textbox \"Name\" = \"Zoé\""),
        "{p}"
    );
    r.ok(on(
        &page,
        "textbox \"Day\"",
        json!({"action": "type", "text": "2026-12-24"}),
    ))
    .await;
    r.ok(on(
        &page,
        "select",
        json!({"action": "choose", "option": "Large"}),
    ))
    .await;
    let p = r
        .ok(on(&page, "checkbox", json!({"action": "click"})))
        .await;
    assert!(
        p["text"]
            .as_str()
            .unwrap()
            .contains("checkbox \"Gift wrap\" (checked)"),
        "{p}"
    );
    let p = r
        .ok(on(
            &page,
            "button \"Order now\"",
            json!({"action": "click"}),
        ))
        .await;
    assert!(p["url"].as_str().unwrap().contains("/order?"), "{p}");
    let sent = r
        .requests()
        .into_iter()
        .find(|s| s.contains("/order?"))
        .unwrap();
    for part in ["who=Zo%C3%A9", "day=2026-12-24", "size=l", "gift=yes"] {
        assert!(sent.contains(part), "{sent}");
    }

    // The numbers belong to the page that was read.
    let e = r
        .err(on(&page, "checkbox", json!({"action": "click"})))
        .await;
    assert!(e.contains("changed"), "{e}");
    let p = r.ok(json!({"action": "back"})).await;
    assert_eq!(p["title"], "Shop");

    // The browser itself calls nobody, not even about the password that was sent.
    let asked = r.asked.lock().unwrap().clone();
    assert!(asked.iter().all(|h| h.ends_with(".example")), "{asked:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_action_only_happens_where_the_person_saw_it() {
    let Some(r) = rig().await else { return };
    let page = r.home().await;
    let mut a = on(&page, "button \"Delete\"", json!({"action": "click"}));
    a["on_site"] = json!("bank.example");
    assert!(r.err(a.clone()).await.contains("not on the site"));
    a["on_site"] = json!("shop.example");
    a["element"] = json!("button \"Say hello\"");
    assert!(r.err(a.clone()).await.contains("changed"));
    a["element"] = Value::Null;
    a.as_object_mut().unwrap().remove("on_site");
    assert!(r.err(a).await.contains("not on the site"));

    // A question is answered "no" unless the approved action says otherwise.
    let click = on(&page, "button \"Delete\"", json!({"action": "click"}));
    let p = r.ok(click.clone()).await;
    assert_eq!(p["title"], "Kept");
    assert_eq!(
        p["dialogs"],
        json!(["confirm: Delete everything? (answered: Cancel)"])
    );
    let mut yes = click;
    yes["accept"] = json!(true);
    assert_eq!(r.ok(yes).await["title"], "Deleted");

    let e = r
        .err(on(&page, "button \"Covered\"", json!({"action": "click"})))
        .await;
    assert!(e.contains("covered by another one (\"Banner\")"), "{e}");
    let e = r
        .err(on(
            &page,
            "button \"Delete\"",
            json!({"action": "type", "text": "x"}),
        ))
        .await;
    assert!(e.contains("does not take text"), "{e}");
    r.ok(on(
        &page,
        "button \"In the frame\"",
        json!({"action": "click"}),
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_internal_is_reachable_from_a_page() {
    let Some(r) = rig().await else { return };
    for (url, why) in [
        ("http://internal.example/", "internal address"),
        ("http://127.0.0.1/", "IP addresses"),
        ("http://[::1]/", "IP addresses"),
        ("http://localhost/", "internal or local"),
        ("http://169.254.169.254/latest/", "IP addresses"),
        ("http://shop.example:8080/", "ports 80 and 443"),
        ("http://nowhere.example/", "could not be resolved"),
        ("file:///etc/passwd", "only http and https"),
        ("chrome://version", "only http and https"),
        ("javascript:alert(1)", "only http and https"),
        ("http://me:secret@shop.example/", "no user name"),
    ] {
        let e = r.err(json!({"action": "open", "url": url})).await;
        assert!(e.contains(why), "{url}: {e}");
    }
    // A redirect and the page's own scripts meet the same proxy.
    let p = r
        .raw(json!({"action": "open", "url": "http://shop.example/jump"}))
        .await;
    assert!(
        p.content.contains("refused by the tool network policy") || !p.ok,
        "{}",
        p.content
    );
    let page = r.home().await;
    let p = r
        .ok(on(&page, "button \"Probe\"", json!({"action": "click"})))
        .await;
    let title = p["title"].as_str().unwrap();
    assert!(title == "fetch failed" || title == "fetch 403", "{title}");
    assert!(
        r.requests()
            .iter()
            .all(|s| s.starts_with("shop.example") || s.starts_with("other.example")),
        "{:?}",
        r.requests()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn site_and_network_rules_hold_for_every_request() {
    let Some(r) = rig().await else { return };
    let open = |url: &str, extra: Value| {
        let mut a = json!({"action": "open", "url": url});
        a.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        a
    };
    let deny = json!({"site_policy": {"deny": ["other.example"]}});
    let e = r.err(open("http://other.example/", deny.clone())).await;
    assert!(e.contains("web.policy.deny"), "{e}");
    r.seen.lock().unwrap().clear();
    let page = r.ok(open("http://shop.example/", deny.clone())).await;
    let mut leave = on(&page, "button \"Leave\"", json!({"action": "click"}));
    leave["site_policy"] = deny["site_policy"].clone();
    let _ = r.raw(leave).await;
    assert!(
        r.requests().iter().all(|s| s.starts_with("shop.example")),
        "neither the frame nor the link: {:?}",
        r.requests()
    );
    let listed = json!({"net": {"mode": "allowlist", "allow": ["shop.example:80"]}});
    r.ok(open("http://shop.example/about", listed.clone()))
        .await;
    let e = r.err(open("http://other.example/", listed)).await;
    assert!(e.contains("tools.network.allow"), "{e}");
    let e = r
        .err(open(
            "http://shop.example/",
            json!({"net": {"mode": "deny", "allow": []}}),
        ))
        .await;
    assert!(e.contains("tools.network: deny"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn windows_downloads_errors_and_captures() {
    let Some(r) = rig().await else { return };
    let page = r.home().await;
    let p = r
        .ok(on(&page, "link \"About us\"", json!({"action": "click"})))
        .await;
    assert_eq!(
        (p["title"].as_str(), p["windows"].as_u64()),
        (Some("About"), Some(2)),
        "{p}"
    );
    let p = r.ok(json!({"action": "back"})).await;
    assert_eq!(
        (p["title"].as_str(), p["windows"].as_u64()),
        (Some("Shop"), Some(1)),
        "{p}"
    );

    let e = r
        .err(json!({"action": "open", "url": "http://shop.example/file"}))
        .await;
    assert!(e.contains("download"), "{e}");
    let p = r
        .ok(json!({"action": "open", "url": "http://shop.example/missing"}))
        .await;
    assert_eq!(p["status"], 404);

    let p = r
        .ok(json!({"action": "open", "url": "http://shop.example/long", "max_chars": 1000}))
        .await;
    assert_eq!(
        (p["from"].as_u64(), p["end"].as_u64()),
        (Some(0), Some(1000))
    );
    let p = r
        .ok(json!({"action": "read", "offset": 1000, "max_chars": 1000}))
        .await;
    assert_eq!(
        (p["from"].as_u64(), p["end"].as_u64()),
        (Some(1000), Some(2000))
    );
    let p = r.ok(json!({"action": "scroll", "to": "bottom"})).await;
    assert!(p["y"].as_u64().unwrap() > 1000, "{}", p["y"]);

    for full in [false, true] {
        let p = r.ok(json!({"action": "screenshot", "full": full})).await;
        let png =
            std::fs::read(r.dir.path().join("ws/s1").join(p["path"].as_str().unwrap())).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert_eq!(height, if full { 6000 } else { 900 });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_belongs_to_one_conversation_and_leaves_nothing() {
    let Some(r) = rig().await else { return };
    let e = r.err(json!({"action": "read", "conversation": "c2"})).await;
    assert!(e.contains("no page is open"), "{e}");
    let two = json!({"action": "open", "url": "http://shop.example/about", "conversation": "c2"});
    assert_eq!(r.ok(two).await["title"], "About");
    assert_eq!(r.ok(json!({"action": "read"})).await["title"], "Shop");
    let three = json!({"action": "open", "url": "http://shop.example/", "conversation": "c3"});
    assert!(r.err(three).await.contains("already open"));

    r.ok(json!({"action": "close", "conversation": "c2"})).await;
    assert!(r.runner.any_open());
    r.runner.close_workspace("another");
    assert!(r.runner.any_open());
    r.runner.close_connection(1);
    assert!(!r.runner.any_open());
    // Neither a process nor a profile stays.
    let profiles = r.dir.path().join("tmp");
    let at = profiles.to_str().unwrap();
    let running = || {
        std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
            .filter(|c| String::from_utf8_lossy(c).contains(at))
            .count()
    };
    for _ in 0..100 {
        if running() == 0 && std::fs::read_dir(&profiles).unwrap().count() == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{} processes or a profile were left behind", running());
}

/// In its cgroup, as in production: run by `scripts/linux-test.sh --privileged`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a delegated cgroup v2"]
async fn a_browser_lives_and_dies_in_its_cgroup() {
    let me = std::path::Path::new(CGROUP_MOUNT).join(format!("neo-test-{}", std::process::id()));
    std::fs::create_dir_all(&me).unwrap();
    std::fs::write(me.join("cgroup.procs"), std::process::id().to_string()).unwrap();
    let d = Delegation::setup_own().expect("cgroup v2 delegation");
    let Some(r) = rig_with(Some(d.clone())).await else {
        return;
    };
    let mine = || {
        std::fs::read_dir(d.base())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("-web"))
            .map(|e| e.path())
            .collect::<Vec<_>>()
    };
    let cg = mine().pop().expect("the browser has a cgroup");
    let max = std::fs::read_to_string(cg.join("memory.max")).unwrap();
    assert_eq!(max.trim(), "1073741824");
    let pids = std::fs::read_to_string(cg.join("cgroup.procs")).unwrap();
    assert!(pids.lines().count() > 2, "all its processes: {pids}");
    r.ok(json!({"action": "close"})).await;
    for _ in 0..100 {
        if mine().is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("the cgroup stayed");
}
