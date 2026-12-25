//! Le service de provisionnement : garde-fous de la logique (lanceur factice) et du binaire (socket réelle,
//! script factice). Aucun privilège, aucun utilisateur créé.
#![cfg(unix)]

use std::cell::RefCell;
use std::path::Path;

use neo_tools::provision::{Limits, Op, Provisioner, Runner};
use serde_json::{json, Value};

#[derive(Default)]
struct Fake(RefCell<Vec<(Op, String)>>);

impl Runner for &Fake {
    fn run(&self, op: Op, name: &str) -> Result<(), String> {
        self.0.borrow_mut().push((op, name.to_owned()));
        Ok(())
    }
}

const PROFILES: &str = "/var/lib/neo-tools/profiles";

fn ours(name: &str) -> String {
    format!("neo-p-{name}:x:998:998::{PROFILES}/{name}:/usr/sbin/nologin\n")
}

struct Rig {
    dir: tempfile::TempDir,
}

impl Rig {
    fn new(passwd: &str) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("passwd"), passwd).unwrap();
        std::fs::create_dir(dir.path().join("profiles")).unwrap();
        Rig { dir }
    }
    fn prov<'a>(&self, fake: &'a Fake, limits: Limits) -> Provisioner<&'a Fake> {
        Provisioner {
            passwd: self.dir.path().join("passwd"),
            profiles_dir: Path::new(PROFILES).to_path_buf(),
            rate_file: self.dir.path().join("rate"),
            limits,
            runner: fake,
        }
    }
}

fn ask(p: &Provisioner<&Fake>, op: &str, name: &str, now: u64) -> Value {
    p.handle(
        json!({"op": op, "profile": name}).to_string().as_bytes(),
        now,
    )
}

#[test]
fn a_valid_name_is_provisioned_and_nothing_else_is_ever_run() {
    let rig = Rig::new("");
    let fake = Fake::default();
    let p = rig.prov(&fake, Limits::default());
    assert_eq!(ask(&p, "provision", "coder", 1000), json!({"ok": true}));
    assert_eq!(*fake.0.borrow(), [(Op::Provision, "coder".to_string())]);
    // Every refusal runs nothing.
    for (line, code) in [
        (
            br#"{"op":"provision","profile":"../etc"}"#.to_vec(),
            "invalid_name",
        ),
        (
            br#"{"op":"provision","profile":"default"}"#.to_vec(),
            "invalid_name",
        ),
        (
            br#"{"op":"remove","profile":"coder"}"#.to_vec(),
            "bad_request",
        ),
        (
            br#"{"op":"provision","profile":"a","shell":"/bin/sh"}"#.to_vec(),
            "bad_request",
        ),
        (b"garbage".to_vec(), "bad_request"),
    ] {
        assert_eq!(p.handle(&line, 1001), json!({"ok": false, "error": code}));
    }
    assert_eq!(fake.0.borrow().len(), 1);
}

#[test]
fn an_account_that_is_not_ours_is_never_touched() {
    for foreign in [
        "neo-p-coder:x:1001:1001::/home/coder:/bin/bash\n",
        "neo-p-coder:x:0:0::/root:/bin/bash\n",
    ] {
        let rig = Rig::new(foreign);
        let fake = Fake::default();
        let p = rig.prov(&fake, Limits::default());
        for op in ["provision", "disable"] {
            assert_eq!(
                ask(&p, op, "coder", 1),
                json!({"ok": false, "error": "name_taken"})
            );
        }
        assert!(fake.0.borrow().is_empty());
    }
}

#[test]
fn provisioning_twice_is_fine_and_disabling_an_unknown_profile_is_a_no_op() {
    let rig = Rig::new(&ours("coder"));
    let fake = Fake::default();
    let p = rig.prov(&fake, Limits::default());
    assert_eq!(ask(&p, "provision", "coder", 1), json!({"ok": true}));
    assert_eq!(ask(&p, "disable", "coder", 2), json!({"ok": true}));
    assert_eq!(ask(&p, "disable", "ghost", 3), json!({"ok": true}));
    // Disable only ever stops the socket: it is a distinct operation, never a removal.
    assert_eq!(
        *fake.0.borrow(),
        [
            (Op::Provision, "coder".to_string()),
            (Op::Disable, "coder".to_string())
        ]
    );
}

#[test]
fn the_number_of_profiles_is_capped() {
    let rig = Rig::new("");
    let fake = Fake::default();
    // The cap counts the directories of provisioned profiles.
    let mut p = rig.prov(
        &fake,
        Limits {
            max_profiles: 2,
            max_per_minute: 100,
        },
    );
    p.profiles_dir = rig.dir.path().join("profiles");
    for n in ["a", "b"] {
        std::fs::create_dir(p.profiles_dir.join(n)).unwrap();
    }
    assert_eq!(
        ask(&p, "provision", "c", 1),
        json!({"ok": false, "error": "limit_reached"})
    );
    assert!(fake.0.borrow().is_empty());
}

#[test]
fn the_rate_is_capped_per_minute() {
    let rig = Rig::new("");
    let fake = Fake::default();
    let p = rig.prov(
        &fake,
        Limits {
            max_profiles: 100,
            max_per_minute: 3,
        },
    );
    for i in 0..3 {
        assert_eq!(
            ask(&p, "provision", &format!("p{i}"), 1000 + i),
            json!({"ok": true})
        );
    }
    assert_eq!(
        ask(&p, "provision", "p9", 1010),
        json!({"ok": false, "error": "rate_limited"})
    );
    assert_eq!(fake.0.borrow().len(), 3);
    // A minute later it works again.
    assert_eq!(ask(&p, "provision", "p9", 1065), json!({"ok": true}));
}

// ------------------------------------------------------------------ le binaire

fn current_user_name() -> (String, u32) {
    // SAFETY: appels simples sans pointeur.
    let uid = unsafe { libc::getuid() };
    (format!("tester{uid}"), uid)
}

fn run_binary(passwd: &str, request: &[u8], extra: &[&str]) -> (bool, String, Vec<String>) {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls");
    let script = dir.path().join("fake-script.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(dir.path().join("passwd"), passwd).unwrap();
    std::fs::create_dir(dir.path().join("profiles")).unwrap();
    let (mine, theirs) = UnixStream::pair().unwrap();
    let (name, _) = current_user_name();
    let child_in: Stdio = std::os::fd::OwnedFd::from(theirs.try_clone().unwrap()).into();
    let child_out: Stdio = std::os::fd::OwnedFd::from(theirs).into();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_neo-provisioner"));
    cmd.args(["--allow-user", &name])
        .arg("--script")
        .arg(&script)
        .arg("--passwd")
        .arg(dir.path().join("passwd"))
        .arg("--profiles-dir")
        .arg(dir.path().join("profiles"))
        .arg("--rate-file")
        .arg(dir.path().join("rate"))
        .args(extra)
        .stdin(child_in)
        .stdout(child_out)
        .stderr(Stdio::null());
    let mut child = cmd.spawn().unwrap();
    // The parent must not keep the child's end of the socket open, or the read below never sees EOF.
    drop(cmd);
    let mut s = mine;
    let _ = s.write_all(request);
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    let ok = child.wait().unwrap().success();
    let calls = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    (ok, reply, calls)
}

#[test]
fn the_binary_serves_the_allowed_user_and_runs_only_the_script_with_the_name() {
    let (name, uid) = current_user_name();
    let passwd = format!("{name}:x:{uid}:{uid}::/:/sbin/nologin\n");
    let (ok, reply, calls) = run_binary(
        &passwd,
        b"{\"op\":\"provision\",\"profile\":\"coder\"}\n",
        &[],
    );
    assert!(ok, "exits 0");
    assert_eq!(
        serde_json::from_str::<Value>(reply.trim()).unwrap(),
        json!({"ok": true})
    );
    assert_eq!(calls, ["coder"]);
    // Disable passes the fixed flag, and only for an account that is ours: here nothing exists, a no-op.
    let (_, reply, calls) = run_binary(
        &passwd,
        b"{\"op\":\"disable\",\"profile\":\"coder\"}\n",
        &[],
    );
    assert_eq!(
        serde_json::from_str::<Value>(reply.trim()).unwrap(),
        json!({"ok": true})
    );
    assert!(calls.is_empty());
    // A hostile name never reaches the script.
    let (_, reply, calls) = run_binary(
        &passwd,
        b"{\"op\":\"provision\",\"profile\":\"a; rm -rf /\"}\n",
        &[],
    );
    assert_eq!(
        serde_json::from_str::<Value>(reply.trim()).unwrap()["error"],
        "invalid_name"
    );
    assert!(calls.is_empty());
    // An oversized line is cut and refused.
    let mut big = vec![b'x'; 5000];
    big.push(b'\n');
    let (_, reply, calls) = run_binary(&passwd, &big, &[]);
    assert_eq!(
        serde_json::from_str::<Value>(reply.trim()).unwrap()["error"],
        "bad_request"
    );
    assert!(calls.is_empty());
}

#[test]
fn the_binary_refuses_a_peer_that_is_not_the_allowed_user() {
    let (name, uid) = current_user_name();
    // The allowed user has ANOTHER uid than the one connecting.
    let passwd = format!("{name}:x:{}:{}::/:/sbin/nologin\n", uid + 1, uid + 1);
    let (ok, reply, calls) = run_binary(
        &passwd,
        b"{\"op\":\"provision\",\"profile\":\"coder\"}\n",
        &[],
    );
    assert!(!ok, "exits with an error");
    assert!(reply.is_empty(), "no answer: {reply}");
    assert!(calls.is_empty());
}
