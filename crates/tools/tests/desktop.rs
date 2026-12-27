//! The isolated desktop with a real display (Xvfb), real programs, in its real network namespace behind the real
//! proxy; only the names and the connections are the test's. Without Xvfb, or on a kernel that refuses the
//! namespaces, a test SAYS so and stops.
#![cfg(target_os = "linux")]

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use neo_tools::daemon::cgroup::{Delegation, CGROUP_MOUNT};
use neo_tools::daemon::desktop::DesktopRunner;
use neo_tools::daemon::netproxy::{Dialer, Resolver};
use neo_tools::daemon::server::{CallCtx, CallbackPort, ExecCall};
use neo_tools::daemon::workspace::{Stop, WorkspaceRoot};
use neo_tools::daemon::Output;
use neo_tools::wire::Limits;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

struct Dns;

#[async_trait::async_trait]
impl Resolver for Dns {
    async fn resolve(&self, host: &str, _port: u16) -> io::Result<Vec<IpAddr>> {
        match host {
            "shop.example" => Ok(vec!["93.184.216.34".parse().unwrap()]),
            "internal.example" => Ok(vec!["10.0.0.7".parse().unwrap()]),
            _ => Err(io::Error::other("NXDOMAIN")),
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

/// Answers every request with a page, and remembers the hosts asked.
async fn site(seen: Arc<Mutex<Vec<String>>>) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let mut buf = vec![0u8; 8192];
            let n = c.read(&mut buf).await.unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let host = head.lines().find_map(|l| l.strip_prefix("Host: "));
            seen.lock().unwrap().push(host.unwrap_or("").to_string());
            let _ = c
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
                .await;
        }
    });
    addr
}

struct Rig {
    dir: tempfile::TempDir,
    root: Arc<WorkspaceRoot>,
    runner: DesktopRunner,
    seen: Arc<Mutex<Vec<String>>>,
}

/// A program: a terminal whose command is `run`, with `%f` as its first argument.
fn program(apps: &Path, id: &str, run: &str) {
    let bin = apps.join(format!("{id}.sh"));
    std::fs::write(
        &bin,
        format!("#!/bin/sh\nexec /usr/bin/xterm -T {id} -e /bin/sh -c '{run}' sh \"$1\"\n"),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        apps.join(format!("{id}.desktop")),
        format!(
            "[Desktop Entry]\nType=Application\nName=The {id}\nExec={} %f\n",
            bin.display()
        ),
    )
    .unwrap();
}

async fn rig(cgroups: Option<Delegation>) -> Option<Rig> {
    if !["/usr/bin/Xvfb", "/usr/bin/xterm"]
        .iter()
        .all(|p| Path::new(p).exists())
    {
        neo_testkit::skip("Xvfb and xterm are needed");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let (homes, apps) = (dir.path().join("homes"), dir.path().join("apps"));
    std::fs::create_dir(&homes).unwrap();
    std::fs::create_dir(&apps).unwrap();
    program(&apps, "notes", "stty -echo; cat > typed.txt");
    program(
        &apps,
        "reader",
        "cp \"$1\" copy.txt; env > env.txt; ls -a ~ > home.txt; sleep 60",
    );
    program(
        &apps,
        "fetcher",
        "for u in http://shop.example/ http://internal.example/ http://127.0.0.1:22/; do \
         curl -s -o /dev/null -w \"%{http_code} \" $u; done > codes.txt; \
         curl -s --noproxy \"*\" --max-time 3 http://93.184.216.34/ || echo closed >> codes.txt; sleep 60",
    );
    let root = Arc::new(WorkspaceRoot::open(&dir.path().join("ws"), 200 << 20).unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let addr = site(seen.clone()).await;
    let runner = DesktopRunner::new(root.clone(), cgroups).unconfined_for_tests(
        homes,
        apps,
        Arc::new(Dns),
        Arc::new(To(addr)),
    );
    let r = Rig {
        dir,
        root,
        runner,
        seen,
    };
    let first = r.raw(json!({"op": "check"})).await;
    if first.content.contains("namespaces") {
        neo_testkit::skip(&first.content);
        return None;
    }
    assert!(first.ok, "{}", first.content);
    Some(r)
}

impl Rig {
    async fn raw(&self, mut args: Value) -> Output {
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        if args["conversation"].is_null() {
            args["conversation"] = json!("c1");
        }
        let call = ExecCall {
            call_id: "1".into(),
            session_id: "s1".into(),
            tool: "desktop".into(),
            args,
            limits: Limits {
                timeout_s: 60,
                max_output: 1 << 20,
            },
            env_secrets: Default::default(),
            env_vars: Default::default(),
            connection: 1,
        };
        let ctx = CallCtx {
            cancel: CancellationToken::new(),
            progress: tx,
            callbacks: CallbackPort::detached(),
        };
        self.runner.exec(call, ctx).await.unwrap()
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

    /// A file of the workspace, once it holds `part`.
    async fn file(&self, path: &str, part: &str) -> String {
        let mut last = String::new();
        for _ in 0..100 {
            last = std::fs::read_to_string(self.dir.path().join("ws/s1").join(path))
                .unwrap_or_default();
            if last.contains(part) {
                return last;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{path} never held {part:?}: {last:?}");
    }

    fn homes(&self) -> usize {
        std::fs::read_dir(self.dir.path().join("homes"))
            .unwrap()
            .count()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_is_opened_looked_at_and_used() {
    let Some(r) = rig(None).await else { return };
    assert!(r
        .err(json!({"op": "screenshot"}))
        .await
        .contains("open a program first"));
    assert!(r
        .err(json!({"op": "open", "app": "gimp"}))
        .await
        .contains("no program"));
    assert_eq!(r.ok(json!({"op": "frame"})).await, json!({"open": false}));
    let apps = r.ok(json!({"op": "apps"})).await;
    assert_eq!(apps["apps"][0]["name"], "The fetcher");

    let v = r.ok(json!({"op": "open", "app": "notes"})).await;
    assert_eq!(v["size"], json!([1280, 800]));
    assert!(v["image"].as_str().unwrap().len() > 1000);
    assert_eq!(
        (v["windows"][0]["title"].as_str(), &v["windows"][0]["front"]),
        (Some("notes"), &json!(true))
    );

    // Who watches gets the picture once, then only what changed.
    let f = r.ok(json!({"op": "frame"})).await;
    assert_eq!(
        (&f["open"], &f["size"]),
        (&json!(true), &json!([1280, 800]))
    );
    r.ok(json!({"op": "act", "act": {"action": "click", "x": 300, "y": 200}}))
        .await;
    let f = r.ok(json!({"op": "frame"})).await;
    assert_eq!(f["pointer"], json!([300, 200]));

    r.ok(json!({"op": "act", "act": {"action": "type", "text": "déjà vu\n"}}))
        .await;
    // The person helps, without a picture back.
    let q = json!({"op": "act", "quick": true, "act": {"action": "type", "text": "moi\n"}});
    assert_eq!(r.ok(q).await, json!({"message": "done"}));
    assert_eq!(r.file("typed.txt", "moi").await, "déjà vu\nmoi\n");

    let bad = json!({"op": "act", "act": {"action": "click", "x": 1280, "y": 10}});
    assert!(r.err(bad).await.contains("outside"));
    let id = v["windows"][0]["id"].clone();
    assert!(r
        .err(json!({"op": "focus", "window": 1}))
        .await
        .contains("no such window"));
    let v = r.ok(json!({"op": "close_window", "window": id})).await;
    assert_eq!(v["windows"], json!([]));
    assert_eq!(r.ok(json!({"op": "close"})).await["message"], "closed");
    assert_eq!(r.ok(json!({"op": "frame"})).await, json!({"open": false}));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_programs_have_the_workspace_and_nothing_of_the_daemon() {
    let Some(r) = rig(None).await else { return };
    let ws = r.root.workspace("s1").unwrap();
    ws.write_atomic("a b.csv", b"1;2", &Stop::none()).unwrap();
    for bad in ["nope.csv", "../x", "/etc/passwd"] {
        r.err(json!({"op": "open", "app": "reader", "file": bad}))
            .await;
    }
    assert!(
        !r.runner.any_open() || r.homes() == 0,
        "nothing was started"
    );
    r.ok(json!({"op": "open", "app": "reader", "file": "a b.csv"}))
        .await;
    assert_eq!(r.file("copy.txt", "1").await, "1;2");
    let env = r.file("env.txt", "DISPLAY").await;
    assert!(
        env.contains("HTTP_PROXY=") && !env.contains("CARGO"),
        "{env}"
    );
    let home = r.file("home.txt", ".Xauthority").await;
    assert!(home.contains("run") && !home.contains(".bash"), "{home}");

    // Another conversation has its own, and does not see this one.
    let other = json!({"op": "screenshot", "conversation": "c2"});
    assert!(r.err(other).await.contains("no desktop"));
    r.ok(json!({"op": "open", "app": "notes", "conversation": "c2"}))
        .await;
    let third = json!({"op": "open", "app": "notes", "conversation": "c3"});
    assert!(r.err(third).await.contains("already open"));

    r.runner.close_connection(1);
    assert!(!r.runner.any_open());
    for _ in 0..100 {
        if r.homes() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the homes are still there");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_only_way_out_is_the_proxy() {
    if !Path::new("/usr/bin/curl").exists() {
        neo_testkit::skip("no curl");
        return;
    }
    let Some(r) = rig(None).await else { return };
    r.ok(json!({"op": "open", "app": "fetcher"})).await;
    let codes = r.file("codes.txt", "closed").await;
    assert_eq!(codes, "200 403 403 closed\n");
    assert_eq!(*r.seen.lock().unwrap(), ["shop.example"]);
    // Other rules: the desktop started with the former ones is not used any more.
    let deny = json!({"op": "screenshot", "net": {"mode": "deny"}});
    assert!(r.err(deny).await.contains("allows no desktop"));
}

/// The programs people use, not a test's: a table is opened, changed and saved in LibreOffice, a page is read in
/// Chromium. `NEO_DESKTOP_PICTURES=folder` keeps what the model would see.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "slow, needs LibreOffice and Chromium"]
async fn an_office_suite_and_a_browser_work_in_it() {
    let Some(r) = rig(None).await else { return };
    let apps = r.dir.path().join("apps");
    std::fs::copy(
        "/usr/share/applications/libreoffice-calc.desktop",
        apps.join("calc.desktop"),
    )
    .unwrap();
    std::os::unix::fs::symlink("/opt/pw-browsers/chromium", apps.join("chromium")).unwrap();
    std::fs::write(
        apps.join("web.desktop"),
        format!(
            "[Desktop Entry]\nType=Application\nName=Web\nExec={}/chromium --no-sandbox %U\n",
            apps.display()
        ),
    )
    .unwrap();
    let keep = |name: &str, v: &Value| {
        use base64::Engine;
        if let Some(d) = std::env::var_os("NEO_DESKTOP_PICTURES") {
            let b = base64::engine::general_purpose::STANDARD.decode(v["image"].as_str().unwrap());
            std::fs::write(Path::new(&d).join(name), b.unwrap()).unwrap();
        }
    };
    let ws = r.root.workspace("s1").unwrap();
    ws.write_atomic("sales.csv", b"month,total\njan,10\nfeb,20\n", &Stop::none())
        .unwrap();
    let act = |a: Value| r.ok(json!({"op": "act", "act": a}));
    let v = r
        .ok(json!({"op": "open", "app": "calc", "file": "sales.csv"}))
        .await;
    keep("1-import.jpg", &v);
    act(json!({"action": "key", "keys": "enter"})).await;
    let v = r.ok(json!({"op": "wait", "seconds": 6})).await;
    keep("2-table.jpg", &v);
    act(json!({"action": "key", "keys": "ctrl+end"})).await;
    act(json!({"action": "key", "keys": "enter"})).await;
    act(json!({"action": "type", "text": "=SUM(B2:B3)\n"})).await;
    let v = act(json!({"action": "key", "keys": "ctrl+s"})).await;
    keep("3-save.jpg", &v);
    let v = act(json!({"action": "key", "keys": "enter"})).await;
    keep("4-saved.jpg", &v);
    r.file("sales.csv", ",30").await;
    // Closed without a word, it leaves its lock: the file must not be said to be in use the next time.
    assert!(ws.stamp(".~lock.sales.csv#").unwrap().is_some());
    r.ok(json!({"op": "close"})).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let calc = json!({"op": "open", "app": "calc", "file": "sales.csv"});
    r.ok(calc).await;
    let v = r
        .ok(json!({"op": "act", "act": {"action": "key", "keys": "enter"}}))
        .await;
    keep("4-again.jpg", &v);
    assert!(
        !v["windows"].to_string().contains("in Use"),
        "{}",
        v["windows"]
    );

    let v = r.ok(json!({"op": "open", "app": "web"})).await;
    keep("5-web.jpg", &v);
    act(json!({"action": "key", "keys": "ctrl+l"})).await;
    act(json!({"action": "type", "text": "http://shop.example/\n"})).await;
    let v = r.ok(json!({"op": "wait", "seconds": 2})).await;
    keep("6-page.jpg", &v);
    assert!(
        r.seen.lock().unwrap().iter().all(|h| h == "shop.example"),
        "{:?}",
        r.seen
    );
    assert!(!r.seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a delegated cgroup v2"]
async fn a_desktop_lives_and_dies_in_its_cgroup() {
    let me = Path::new(CGROUP_MOUNT).join(format!("neo-test-{}", std::process::id()));
    std::fs::create_dir_all(&me).unwrap();
    std::fs::write(me.join("cgroup.procs"), std::process::id().to_string()).unwrap();
    let d = Delegation::setup_own().expect("cgroup v2 delegation");
    let Some(r) = rig(Some(d.clone())).await else {
        return;
    };
    r.ok(json!({"op": "open", "app": "notes"})).await;
    let mine = || {
        std::fs::read_dir(d.base())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().contains("-desk"))
            .filter(|p| {
                std::fs::read_to_string(p.join("cgroup.procs")).is_ok_and(|t| !t.is_empty())
            })
            .collect::<Vec<_>>()
    };
    let cg = mine().pop().expect("the desktop has a cgroup");
    let max = std::fs::read_to_string(cg.join("memory.max")).unwrap();
    assert_eq!(max.trim(), "2147483648");
    let pids = std::fs::read_to_string(cg.join("cgroup.procs")).unwrap();
    assert!(
        pids.lines().count() > 3,
        "the display and its program: {pids}"
    );
    r.ok(json!({"op": "close"})).await;
    for _ in 0..100 {
        if mine().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the cgroup stayed");
}
