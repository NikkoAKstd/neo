//! A confined command: its folder and the system, no network, nothing of this process. Skipped with
//! a note where the machine cannot confine a command (no Landlock, or no user namespaces), unless
//! `NEO_REQUIRE_SANDBOX` is set, as in the CI step that allows them.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;

use neo_tools::sandbox::Sandbox;

fn sh(sandbox: &Sandbox, cwd: &Path, script: &str) -> (bool, String) {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", script]).current_dir(cwd);
    sandbox.apply(&mut command).unwrap();
    let out = command.output().unwrap();
    (
        out.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn a_confined_command_has_its_folder_and_nothing_else() {
    if let Err(why) = Sandbox::check() {
        assert!(std::env::var_os("NEO_REQUIRE_SANDBOX").is_none(), "{why}");
        eprintln!("skipped: {why}");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (work, outside) = (dir.path().join("work"), dir.path().join("outside"));
    for d in [&work, &outside] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::write(outside.join("secret"), "s3cret").unwrap();
    let sandbox = Sandbox::new().write(&work);
    let run = |script: &str| sh(&sandbox, &work, script);

    // What it needs works.
    let (ok, out) = run("echo hi > a && cat a && ls /usr/bin > /dev/null && rm a");
    assert!(ok && out.starts_with("hi"), "{out}");

    let secret = outside.join("secret");
    let (ok, out) = run(&format!("cat {}", secret.display()));
    assert!(!ok && !out.contains("s3cret"), "{out}");
    let (ok, _) = run(&format!("echo x > {}", outside.join("new").display()));
    assert!(!ok && !outside.join("new").exists());
    let (ok, _) = run(&format!("rm {}", secret.display()));
    assert!(!ok && secret.exists());
    // Through a link made inside, too.
    let (ok, out) = run(&format!("ln -s {} l && cat l", secret.display()));
    assert!(!ok && !out.contains("s3cret"), "{out}");

    // No network, not even a server of this machine.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let connect = format!("exec 3<>/dev/tcp/127.0.0.1/{port}");
    let mut bash = Command::new("/bin/bash");
    bash.args(["-c", &connect]).current_dir(&work);
    assert!(bash.status().unwrap().success(), "the server is there");
    let mut bash = Command::new("/bin/bash");
    bash.args(["-c", &connect])
        .current_dir(&work)
        .stderr(std::process::Stdio::null());
    sandbox.apply(&mut bash).unwrap();
    assert!(!bash.status().unwrap().success(), "connected from inside");

    // Nothing of the process that started it.
    let me = std::process::id();
    let (ok, out) = run(&format!("cat /proc/{me}/environ"));
    assert!(!ok, "{out}");
}
