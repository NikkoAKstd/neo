//! `execute_code` keeps state between calls (C-3): variables that pickle, imports, top-level
//! functions and classes. These tests run the REAL bootstrap and state helper under `python3 -I`
//! with the callback channel on descriptor 3, without the daemon (no cgroup is needed to check
//! what is saved, restored, sealed and refused). Skipped without `python3`.
#![cfg(unix)]

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use neo_tools::daemon::code::{find_python, BOOTSTRAP, MODULE_SOURCE, STATE_SOURCE};
use serde_json::json;

const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// Runs `code` as one call that keeps state; returns its output (stdout and stderr).
fn call(home: &Path, key: &str, code: &str, reset: bool) -> String {
    let py = find_python().expect("python3");
    let (ours, theirs) = UnixStream::pair().unwrap();
    let theirs_fd = theirs.as_raw_fd();
    let mut cmd = Command::new(py);
    cmd.arg("-I")
        .arg("-u")
        .arg("-c")
        .arg(BOOTSTRAP)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/local/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: dup2 is async-signal-safe; the child's descriptor 3 is the channel.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(theirs_fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().unwrap();
    drop(theirs);
    let init = json!({"module": MODULE_SOURCE, "script": code, "state_key": key,
                      "reset": reset, "state_module": STATE_SOURCE});
    let mut line = serde_json::to_vec(&init).unwrap();
    line.push(b'\n');
    (&ours).write_all(&line).unwrap();
    let (mut out, mut err) = (String::new(), String::new());
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    child.wait().unwrap();
    format!("{out}{err}")
}

fn have_python() -> bool {
    if find_python().is_none() {
        eprintln!("python3 not found: skipped");
        return false;
    }
    true
}

#[test]
fn variables_imports_functions_and_classes_survive_from_one_call_to_the_next() {
    if !have_python() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let first = call(
        home.path(),
        KEY,
        "import math\nfrom collections import OrderedDict\nx = 41\nnames = ['a', 'b']\n\
         def bump(n):\n    return n + 1\nclass Box:\n    kind = 'box'\n    def hi(self):\n        return 'hi ' + self.kind\n\
         print('first', bump(x))",
        false,
    );
    assert!(first.contains("first 42"), "{first}");
    assert!(first.contains("[state kept:"), "{first}");
    let second = call(
        home.path(),
        KEY,
        "x += 1\nnames.append('c')\nprint(x, names, bump(x), Box().hi(), math.floor(2.7), OrderedDict(a=1))",
        false,
    );
    assert!(
        second.contains("42 ['a', 'b', 'c'] 43 hi box 2 OrderedDict"),
        "{second}"
    );
    // And the change itself persists.
    let third = call(home.path(), KEY, "print(x, names)", false);
    assert!(third.contains("42 ['a', 'b', 'c']"), "{third}");
}

#[test]
fn what_cannot_be_saved_is_named_and_does_not_break_the_call() {
    if !have_python() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let out = call(
        home.path(),
        KEY,
        "import threading\nlock = threading.Lock()\nf = open('/dev/null')\nkept = 1\ngen = (i for i in range(3))\nprint('ok')",
        false,
    );
    assert!(out.contains("ok"), "{out}");
    assert!(out.contains("not kept (cannot be saved):"), "{out}");
    for n in ["lock", "f", "gen"] {
        assert!(out.contains(n), "{n}: {out}");
    }
    let next = call(
        home.path(),
        KEY,
        "print('kept' in dir(), 'lock' in dir())",
        false,
    );
    assert!(next.contains("True False"), "{next}");
}

#[test]
fn reset_forgets_everything_and_a_failed_call_still_saves_what_it_did() {
    if !have_python() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    call(home.path(), KEY, "a = 1", false);
    // An exception does not lose the state reached before it.
    let boom = call(home.path(), KEY, "b = 2\nraise ValueError('x')", false);
    assert!(boom.contains("ValueError"), "{boom}");
    let both = call(home.path(), KEY, "print(a, b)", false);
    assert!(both.contains("1 2"), "{both}");
    let r = call(home.path(), KEY, "print('a' in dir(), 'b' in dir())", true);
    assert!(
        r.contains("[state forgotten]") && r.contains("False False"),
        "{r}"
    );
    let after = call(home.path(), KEY, "print('a' in dir())", false);
    assert!(after.contains("False"), "{after}");
}

#[test]
fn a_snapshot_not_sealed_with_the_daemons_key_is_never_loaded() {
    if !have_python() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    call(home.path(), KEY, "secret = 'real'", false);
    // Another key (a restarted daemon, or anyone else): no state, and it says so.
    let other = "ff".repeat(32);
    let out = call(home.path(), &other, "print('secret' in dir())", false);
    assert!(out.contains("not valid") && out.contains("False"), "{out}");
    // A file planted by another tool (a pickle that would run code when loaded) is ignored too.
    let planted = home.path().join(".neo-kernel");
    std::fs::create_dir_all(&planted).unwrap();
    let evil = home.path().join("EVIL_RAN");
    let payload = format!(
        "import pickle, os\nclass E:\n    def __reduce__(self):\n        return (os.system, ('touch {}',))\n\
         open('{}/.neo-kernel/state.bin','wb').write(b'\\0'*32 + pickle.dumps(E()))",
        evil.display(),
        home.path().display()
    );
    let status = Command::new(find_python().unwrap())
        .arg("-c")
        .arg(payload)
        .status()
        .unwrap();
    assert!(status.success());
    let out = call(home.path(), KEY, "print('hello')", false);
    assert!(out.contains("hello") && out.contains("not valid"), "{out}");
    assert!(!evil.exists(), "a planted snapshot must never run code");
}

#[test]
fn without_state_nothing_is_written_and_nothing_is_restored() {
    if !have_python() {
        return;
    }
    let home = tempfile::tempdir().unwrap();
    // Same bootstrap, no `state_key` in the init line.
    let py = find_python().unwrap();
    let (ours, theirs) = UnixStream::pair().unwrap();
    let fd = theirs.as_raw_fd();
    let mut cmd = Command::new(py);
    cmd.arg("-I")
        .arg("-u")
        .arg("-c")
        .arg(BOOTSTRAP)
        .env_clear()
        .env("HOME", home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // SAFETY: as above.
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(fd, 3) < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut child = cmd.spawn().unwrap();
    drop(theirs);
    let mut line =
        serde_json::to_vec(&json!({"module": MODULE_SOURCE, "script": "x = 1\nprint('plain')"}))
            .unwrap();
    line.push(b'\n');
    (&ours).write_all(&line).unwrap();
    let mut out = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut out)
        .unwrap();
    child.wait().unwrap();
    assert!(out.contains("plain"));
    assert!(!home.path().join(".neo-kernel").exists());
}
