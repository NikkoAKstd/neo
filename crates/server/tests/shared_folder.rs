//! The data folder several servers share (high availability): what the real server does when it is not there.
#![cfg(unix)]

use std::process::{Command, Stdio};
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
