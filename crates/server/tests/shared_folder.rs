//! The data folder several servers share (high availability): what the real server does when it is not there.
#![cfg(unix)]

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn a_shared_folder_that_is_not_mounted_is_not_a_first_launch() {
    let home = tempfile::tempdir().unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_neo-server"))
        .env("NEO_HOME", home.path())
        .env("HOME", home.path())
        .env("NEO_DATABASE_URL", "postgres://neo:private@127.0.0.1:1/neo")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let begun = Instant::now();
    while server.try_wait().unwrap().is_none() {
        if begun.elapsed() > Duration::from_secs(20) {
            server.kill().unwrap();
            panic!("the server went on without its data folder");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = server.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{said}");
    assert!(
        said.contains("is the shared data folder mounted?"),
        "{said}"
    );
    assert!(!said.contains("private"), "{said}");
    let left: Vec<_> = std::fs::read_dir(home.path()).unwrap().collect();
    assert!(left.is_empty(), "something was written: {left:?}");
}

/// A server that reaches the shared folder through `home`, a link of its own: its mount point.
fn server(home: &Path, url: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_neo-server"))
        .env("NEO_HOME", home)
        .env("HOME", home.parent().unwrap())
        .env("NEO_DATABASE_URL", url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

/// The two servers of the test run on one machine: each reads its own port in the file when it starts.
fn configure(shared: &Path) -> u16 {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let text = format!(
        "auth:\n  allowed_logins: [\"a@example.com\"]\nserver:\n  listen: 127.0.0.1:{port}\n\
         database:\n  url_env: NEO_DATABASE_URL\n"
    );
    std::fs::write(shared.join("config.yaml"), text).unwrap();
    port
}

fn point(link: &Path, to: &Path) {
    let _ = std::fs::remove_file(link);
    std::os::unix::fs::symlink(to, link).unwrap();
}

/// The HTTP status of `/api/status`: 200 when active, 503 in standby, 0 without an answer.
fn status(port: u16) -> u16 {
    use std::io::{Read, Write};
    let Ok(mut c) = std::net::TcpStream::connect(("127.0.0.1", port)) else {
        return 0;
    };
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = c.write_all(b"GET /api/status HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n");
    let mut said = String::new();
    let _ = c.read_to_string(&mut said);
    said.get(9..12).and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !ready() {
        assert!(begun.elapsed() < Duration::from_secs(60), "timeout: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Stop(Child);
impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The active server loses the folder: it gives up its role, the other one takes over with what was written, and the
/// first one only comes back once its folder has.
#[test]
fn a_server_that_loses_the_shared_folder_hands_over_to_the_other() {
    let Ok(admin) = std::env::var("NEO_TEST_POSTGRES_URL") else {
        return;
    };
    let name = format!("neo_shared_folder_{}", std::process::id());
    // In a schema of its own: tables left in `public` would be seen by the other tests.
    let store = neo_store::Store::open_postgres_in(&admin, Some(&name)).unwrap();
    store
        .exec_for_tests(&format!("CREATE DATABASE {name}"), &[])
        .unwrap();
    let mut url = url::Url::parse(&admin).unwrap();
    url.set_path(&name);

    let root = tempfile::tempdir().unwrap();
    let (shared, nothing) = (root.path().join("shared"), root.path().join("nothing"));
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::create_dir_all(&nothing).unwrap();
    let (one, two) = (root.path().join("one"), root.path().join("two"));
    point(&one, &shared);
    point(&two, &shared);

    let port = configure(&shared);
    let mut first = Stop(server(&one, url.as_str()));
    wait_for("the first server", || status(port) == 200);
    let second_port = configure(&shared);
    let second = Stop(server(&two, url.as_str()));
    wait_for("the standby", || status(second_port) == 503);

    point(&one, &nothing);
    let mut code = None;
    wait_for("the first server gives up", || {
        code = first.0.try_wait().unwrap();
        code.is_some()
    });
    assert_eq!(code.unwrap().code(), Some(76));
    wait_for("the second server takes over", || {
        status(second_port) == 200
    });

    // Without its folder, the first one does not come back, and leaves nothing behind.
    let mut again = Stop(server(&one, url.as_str()));
    wait_for("the refusal", || again.0.try_wait().unwrap().is_some());
    assert_eq!(std::fs::read_dir(&nothing).unwrap().count(), 0);

    // With it, the first one is the standby, then takes over in its turn.
    point(&one, &shared);
    let port = configure(&shared);
    let back = Stop(server(&one, url.as_str()));
    wait_for("the first server in standby", || status(port) == 503);
    drop(second);
    wait_for("the first server is active again", || status(port) == 200);
    drop(back);
    let _ = store.exec_for_tests(&format!("DROP DATABASE {name} WITH (FORCE)"), &[]);
}
