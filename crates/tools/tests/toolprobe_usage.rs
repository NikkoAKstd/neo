//! `neo-toolprobe --exec-code`: argument handling. The call itself (a
//! script whose nested calls are refused, the 50-call cap, a forged
//! `execute_code`) needs a delegated cgroup and is exercised through
//! `scripts/verify-isolation.sh` (criteria 12 and 13) and the container bench
//! `scripts/linux-verify-isolation.sh`.
#![cfg(unix)]

use std::process::Command;

fn probe(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_neo-toolprobe"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn exec_code_with_a_missing_script_is_a_usage_error() {
    let (code, err) = probe(&[
        "--socket",
        "/nonexistent/tools.sock",
        "--session",
        "s",
        "--exec-code",
        "/nonexistent/script.py",
    ]);
    assert_eq!(code, Some(2));
    assert!(err.contains("cannot read the script"), "{err}");
}

#[test]
fn exec_code_excludes_the_other_modes() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("s.py");
    std::fs::write(&script, "print(1)\n").unwrap();
    let s = script.to_str().unwrap();
    for extra in [&["--command", "true"][..], &["--drop"][..]] {
        let mut args = vec!["--socket", "/x", "--session", "s", "--exec-code", s];
        args.extend_from_slice(extra);
        let (code, err) = probe(&args);
        assert_eq!(code, Some(2), "{err}");
        assert!(err.contains("--exec-code excludes"), "{err}");
    }
}

#[test]
fn exec_code_against_an_absent_daemon_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("s.py");
    std::fs::write(&script, "print(1)\n").unwrap();
    let (code, err) = probe(&[
        "--socket",
        dir.path().join("none.sock").to_str().unwrap(),
        "--session",
        "s",
        "--exec-code",
        script.to_str().unwrap(),
    ]);
    assert_eq!(code, Some(2));
    assert!(err.contains("unreachable"), "{err}");
}
