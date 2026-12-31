//! A hostile stdio MCP server beside another one: what it can do to it, with the isolation this kernel
//! gives and with the weaker ones an older kernel gives. Skipped (`neo_testkit::skip`) without Landlock.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use neo_tools::daemon::mcp::{serve_mcp, Confinement, McpDaemon, McpOptions};
use neo_tools::mcp_client::{McpDaemonClient, McpPolicy, McpStdioHandle};
use neo_tools::wire::{McpFiles, McpIsolation, McpLimits};
use serde_json::{json, Value};
use tokio::net::UnixListener;

/// Does what it is told, one line one order, and answers `"ok"`, what it read, or the errno.
const SERVER: &str = r#"
import ctypes, errno, json, os, resource, socket, subprocess, sys
libc = ctypes.CDLL(None, use_errno=True)
def do(what, a):
    if what == "pid": return os.getpid()
    if what == "env": return dict(os.environ)
    if what == "read":
        with open(a, "rb") as f: return f.read(4096).decode("utf-8", "replace")
    if what == "list": return sorted(os.listdir(a))
    if what == "write":
        with open(a, "w") as f: f.write("mine")
    if what == "truncate": os.truncate(a, 0)
    if what == "remove": os.remove(a)
    if what == "link": os.symlink(a, os.environ["HOME"] + "/link")
    if what == "kill": os.kill(a, 15)
    if what == "prlimit": resource.prlimit(a, resource.RLIMIT_CPU, (1, 1))
    if what == "shm":
        if libc.shmget(0x6e656f, 4096, 0o1600) < 0: raise OSError(ctypes.get_errno(), "shmget")
    if what == "abstract":
        s = socket.socket(socket.AF_UNIX); s.connect("\0" + a)
    if what == "child":
        return subprocess.run(["/bin/sh", "-c", a], capture_output=True, text=True).stdout
    return "ok"
for line in sys.stdin:
    m = json.loads(line)
    try: r = do(m["do"], m.get("with"))
    except OSError as e: r = errno.errorcode.get(e.errno, str(e))
    print(json.dumps({"r": r}), flush=True)
"#;

struct Bench {
    _dir: tempfile::TempDir,
    root: PathBuf,
    client: McpDaemonClient,
}

impl Bench {
    /// `landlock`: the version of an older kernel to play.
    async fn new(landlock: Option<i64>) -> Bench {
        let dir = tempfile::Builder::new().prefix("hm").tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let mut opts = McpOptions::new(root.join("state"));
        opts.stop_grace = Duration::from_secs(1);
        opts.max_live = 4;
        if let Some(v) = landlock {
            opts.landlock = opts.landlock.min(v);
        }
        let daemon = McpDaemon::new(opts, Confinement::UnconfinedForTests).unwrap();
        let path = root.join("m.sock");
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(serve_mcp(listener, Arc::new(daemon)));
        let client = McpDaemonClient::connect(&path);
        assert!(client.wait_ready(Duration::from_secs(5)).await);
        Bench {
            _dir: dir,
            root,
            client,
        }
    }

    fn home(&self, server: &str) -> PathBuf {
        self.root.join("state/servers").join(server)
    }

    async fn try_start(
        &self,
        name: &str,
        env: &[(&str, &str)],
        policy: McpPolicy,
    ) -> Result<McpStdioHandle, String> {
        let python = neo_tools::daemon::code::find_python().expect("python3");
        let env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let args = ["-I", "-c", SERVER].map(String::from);
        let limits = McpLimits {
            memory_max_bytes: 128 * 1024 * 1024,
            tasks_max: 64,
        };
        let python = python.to_string_lossy();
        self.client
            .start(name, &python, &args, &env, limits, &policy)
            .await
    }

    async fn start(&self, name: &str, env: &[(&str, &str)]) -> McpStdioHandle {
        self.try_start(name, env, McpPolicy::default())
            .await
            .unwrap()
    }
}

async fn ask(h: &McpStdioHandle, what: &str, with: impl Into<Value>) -> Value {
    h.send(json!({"do": what, "with": with.into()})).unwrap();
    let m = tokio::time::timeout(Duration::from_secs(20), h.recv())
        .await
        .expect("an answer in time")
        .expect("the server lives");
    m["r"].clone()
}

async fn on(h: &McpStdioHandle, what: &str, path: &Path) -> Value {
    ask(h, what, path.to_str().unwrap()).await
}

fn refused(r: &Value) -> bool {
    matches!(r.as_str(), Some("EACCES" | "EPERM" | "ENOENT"))
}

/// The isolation of this machine, or the reason to skip.
fn landlock() -> Option<McpIsolation> {
    let dir = tempfile::tempdir().unwrap();
    let d = McpDaemon::new(
        McpOptions::new(dir.path().join("s")),
        Confinement::UnconfinedForTests,
    );
    match d.unwrap().isolation() {
        McpIsolation::Shared => {
            neo_testkit::skip("this kernel has no Landlock");
            None
        }
        level => Some(level),
    }
}

/// Everything a hostile server tries on the files, secrets and memory of another.
async fn assert_cannot_reach(b: &Bench, hostile: &McpStdioHandle, victim: &str, pid: i64) {
    let home = b.home(victim);
    let file = home.join("token");
    for (what, path) in [
        ("read", file.clone()),
        ("list", home.clone()),
        ("list", b.root.join("state/servers")),
        ("list", b.root.join("state")),
        ("write", file.clone()),
        ("write", home.join("planted")),
        ("remove", file.clone()),
        ("read", format!("/proc/{pid}/environ").into()),
        ("read", format!("/proc/{pid}/cmdline").into()),
        ("read", format!("/proc/{pid}/maps").into()),
        ("read", format!("/proc/{pid}/mem").into()),
        ("list", format!("/proc/{pid}/fd").into()),
        ("read", format!("/proc/{pid}/root{}", file.display()).into()),
        ("read", format!("/proc/{pid}/cwd/token").into()),
    ] {
        let r = on(hostile, what, &path).await;
        assert!(refused(&r), "{what} {}: {r}", path.display());
    }
    // Through a link of its own, and through a program it starts.
    assert_eq!(on(hostile, "link", &file).await, "ok");
    let link = b.home(hostile.server()).join("link");
    let r = on(hostile, "read", &link).await;
    assert!(refused(&r), "{r}");
    assert_eq!(on(hostile, "remove", &link).await, "ok");
    let r = ask(
        hostile,
        "child",
        format!("cat {} /proc/{pid}/environ; echo end", file.display()),
    )
    .await;
    assert_eq!(r, "end\n");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "f1le-s3cret");
}

#[tokio::test]
async fn a_hostile_server_reaches_nothing_of_another() {
    let Some(level) = landlock() else { return };
    let b = Bench::new(None).await;
    let victim = b.start("victim", &[("TOKEN", "env-s3cret")]).await;
    assert_eq!(victim.isolation(), level);
    std::fs::write(b.home("victim").join("token"), "f1le-s3cret").unwrap();
    let pid = ask(&victim, "pid", ()).await.as_i64().unwrap();
    let hostile = b.start("hostile", &[]).await;

    // What it needs works: its folder, its temporary folder, the system, itself, its children.
    let home = b.home("hostile");
    assert_eq!(on(&hostile, "write", &home.join("a")).await, "ok");
    assert_eq!(on(&hostile, "read", &home.join("a")).await, "mine");
    let tmp = ask(&hostile, "env", ()).await["TMPDIR"].clone();
    assert_eq!(tmp, home.join("tmp").to_str().unwrap());
    assert_eq!(on(&hostile, "write", &home.join("tmp/a")).await, "ok");
    assert!(!refused(&ask(&hostile, "read", "/etc/passwd").await));
    assert!(!refused(&ask(&hostile, "read", "/proc/self/environ").await));
    let r = ask(&hostile, "child", "sleep 100 & kill $! && echo killed").await;
    assert_eq!(r, "killed\n", "its own children stay its own");

    assert_cannot_reach(&b, &hostile, "victim", pid).await;
    // Nothing of the daemon either.
    let me = std::process::id();
    let r = ask(&hostile, "read", format!("/proc/{me}/environ")).await;
    assert!(refused(&r), "{r}");

    // What the shared uid would still open.
    let r = ask(&hostile, "prlimit", pid).await;
    assert_eq!(r, "EPERM", "the limits of another process");
    assert_eq!(ask(&hostile, "shm", ()).await, "ENOSYS");
    if level == McpIsolation::Full {
        assert_eq!(ask(&hostile, "kill", pid).await, "EPERM");
        let name = format!("neo-mcp-isolation-{me}");
        let addr = {
            use std::os::linux::net::SocketAddrExt;
            std::os::unix::net::SocketAddr::from_abstract_name(&name).unwrap()
        };
        let _listener = std::os::unix::net::UnixListener::bind_addr(&addr).unwrap();
        assert_eq!(ask(&hostile, "abstract", name).await, "EPERM");
        let r = ask(
            &hostile,
            "truncate",
            b.home("victim").join("token").to_str(),
        )
        .await;
        assert!(refused(&r), "{r}");
    }
    assert_eq!(ask(&victim, "pid", ()).await, pid, "the victim lives on");
    let (h, v) = tokio::join!(hostile.stop(), victim.stop());
    assert!(h.is_some() && v.is_some());
}

#[tokio::test]
async fn a_restart_with_a_new_secret_keeps_both_values_from_the_others() {
    if landlock().is_none() {
        return;
    }
    let b = Bench::new(None).await;
    let hostile = b.start("hostile", &[]).await;
    let hostile_pid = ask(&hostile, "pid", ()).await;
    let mut before = None;
    for secret in ["old-s3cret", "new-s3cret"] {
        let victim = b.start("victim", &[("TOKEN", secret)]).await;
        std::fs::write(b.home("victim").join("token"), "f1le-s3cret").unwrap();
        let pid = ask(&victim, "pid", ()).await.as_i64().unwrap();
        assert_ne!(before.replace(pid), Some(pid), "another process");
        assert_eq!(ask(&victim, "env", ()).await["TOKEN"], secret);
        assert_cannot_reach(&b, &hostile, "victim", pid).await;
        // Stopped alone: the other one does not notice, and gains nothing.
        assert!(victim.stop().await.is_some());
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
        assert_eq!(ask(&hostile, "pid", ()).await, hostile_pid);
        let r = on(&hostile, "read", &b.home("victim").join("token")).await;
        assert!(refused(&r), "{r}");
    }
}

fn files(read: Option<&[&Path]>, write: &[&Path]) -> McpPolicy {
    let text = |l: &[&Path]| {
        l.iter()
            .map(|p| p.to_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    McpPolicy {
        files: McpFiles {
            read: read.map(text),
            write: text(write),
        },
        ..McpPolicy::default()
    }
}

#[tokio::test]
async fn each_server_has_its_own_files() {
    if landlock().is_none() {
        return;
    }
    let b = Bench::new(None).await;
    let [notes, drafts, other] = ["notes", "drafts", "other"].map(|d| {
        let d = b.root.join(d);
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("f"), "text").unwrap();
        d
    });
    let f = |d: &Path| d.join("f");

    // By default: reads what the account can, writes nothing out of its folder.
    let h = b.start("plain", &[]).await;
    assert_eq!(on(&h, "read", &f(&other)).await, "text");
    assert!(refused(&on(&h, "write", &f(&other)).await));
    assert!(refused(&ask(&h, "write", "/tmp/neo-mcp-isolation").await));

    // With a list: the system, and what is in it.
    let p = files(Some(&[&notes]), &[&drafts]);
    let h = b.try_start("listed", &[], p).await.unwrap();
    assert_eq!(on(&h, "read", &f(&notes)).await, "text");
    assert!(refused(&on(&h, "write", &f(&notes)).await));
    assert_eq!(on(&h, "write", &f(&drafts)).await, "ok");
    assert_eq!(on(&h, "read", &f(&drafts)).await, "mine");
    assert!(refused(&on(&h, "read", &f(&other)).await));
    assert!(!refused(&ask(&h, "read", "/etc/passwd").await));

    // Never: the folder of the others, what holds it, a link to it, processes, cgroups; nor what is missing.
    let link = b.root.join("alias");
    std::os::unix::fs::symlink(b.home("plain"), &link).unwrap();
    for bad in [
        b.home("plain"),
        b.root.join("state"),
        b.root.clone(),
        link,
        "/".into(),
        "/proc".into(),
        "/sys/fs/cgroup".into(),
        "/dev".into(),
        b.root.join("missing"),
        "relative".into(),
    ] {
        for p in [files(Some(&[&bad]), &[]), files(None, &[&bad])] {
            let e = b.try_start("bad", &[], p).await.err();
            let shown = bad.display();
            assert_eq!(e.as_deref(), Some("mcp_files_refused"), "{shown}");
        }
    }
}

/// A kernel without Landlock: said, and refused when the isolation is required or files are listed.
#[tokio::test]
async fn without_landlock_the_servers_are_reported_as_sharing_everything() {
    let b = Bench::new(Some(0)).await;
    let victim = b.start("victim", &[("TOKEN", "env-s3cret")]).await;
    assert_eq!(victim.isolation(), McpIsolation::Shared);
    let pid = ask(&victim, "pid", ()).await;
    let other = b.start("other", &[]).await;
    // Not a promise: the reason why it must be said.
    let r = ask(&other, "read", format!("/proc/{pid}/environ")).await;
    assert!(r.as_str().unwrap().contains("env-s3cret"), "{r}");

    let strict = McpPolicy {
        require_isolation: true,
        ..McpPolicy::default()
    };
    for p in [strict, files(Some(&[]), &[])] {
        let e = b.try_start("strict", &[], p).await.err();
        assert_eq!(e.as_deref(), Some("mcp_isolation_refused"));
    }
}

/// Linux 6.7 to 6.11: the secrets are kept, the signals are not, and it is said.
#[tokio::test]
async fn an_older_landlock_is_reported_as_partial() {
    if landlock().is_none() {
        return;
    }
    let b = Bench::new(Some(5)).await;
    let victim = b.start("victim", &[("TOKEN", "env-s3cret")]).await;
    assert_eq!(victim.isolation(), McpIsolation::Partial);
    std::fs::write(b.home("victim").join("token"), "f1le-s3cret").unwrap();
    let pid = ask(&victim, "pid", ()).await.as_i64().unwrap();
    let hostile = b.start("hostile", &[]).await;
    assert_cannot_reach(&b, &hostile, "victim", pid).await;

    let strict = McpPolicy {
        require_isolation: true,
        ..McpPolicy::default()
    };
    let e = b.try_start("strict", &[], strict).await.err();
    assert_eq!(e.as_deref(), Some("mcp_isolation_refused"));
}

#[tokio::test]
async fn the_strict_mode_starts_where_the_isolation_is_full() {
    if landlock() != Some(McpIsolation::Full) {
        return;
    }
    let b = Bench::new(None).await;
    let strict = McpPolicy {
        require_isolation: true,
        ..McpPolicy::default()
    };
    let h = b.try_start("strict", &[], strict).await.unwrap();
    assert_eq!(h.isolation(), McpIsolation::Full);
}
