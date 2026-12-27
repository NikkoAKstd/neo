//! What `docs/recovery.md` promises, on the real `neo` binary: an archive is verified without touching the
//! data, a bad one is refused with a reason, and a restore that fails changes nothing.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn neo(home: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_neo"))
        .args(args)
        .current_dir(home.parent().unwrap())
        .env("NEO_HOME", home)
        .output()
        .expect("run neo");
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

/// Every file under a folder, with its content.
fn picture(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.insert(
                    p.strip_prefix(base).unwrap().to_owned(),
                    std::fs::read(&p).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// A data folder with a configuration, a skill with a program, a secret and `sessions` conversations.
fn data(root: &Path, name: &str, sessions: usize) -> PathBuf {
    let home = root.join(name);
    std::fs::create_dir_all(home.join("skills/mine/scripts")).unwrap();
    let (ok, out) = neo(&home, &["config", "set", "tools.max_rounds", "40"]);
    assert!(ok, "{out}");
    std::fs::write(
        home.join("skills/mine/SKILL.md"),
        "---\nname: mine\n---\nbody\n",
    )
    .unwrap();
    let program = home.join("skills/mine/scripts/run.sh");
    std::fs::write(&program, "#!/bin/sh\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(home.join(".env"), format!("OF={name}\n")).unwrap();
    let (ok, out) = neo(&home, &["sessions", "list"]);
    assert!(ok, "{out}");
    let c = rusqlite::Connection::open(home.join("neo.db")).unwrap();
    for i in 0..sessions {
        c.execute_batch(&format!(
            "INSERT INTO sessions (id, title, model, system_prompt, tools_json, created_at, updated_at)
               VALUES ('20260101_00000{i}_abc123', '{name} {i}', 'demo', '', '[]', 1, 2);
             INSERT INTO messages (session_id, rank, role, content, created_at)
               VALUES ('20260101_00000{i}_abc123', 0, 'user', 'message {i}', 1);"
        ))
        .unwrap();
    }
    c.query_row("PRAGMA journal_mode=DELETE", [], |_| Ok(()))
        .unwrap();
    home
}

fn backup(home: &Path, to: &Path) {
    let (ok, out) = neo(home, &["backup", "-o", to.to_str().unwrap()]);
    assert!(ok && out.contains("read back and verified"), "{out}");
}

fn raw(archive: &Path) -> Vec<u8> {
    let mut v = Vec::new();
    flate2::read::GzDecoder::new(std::fs::File::open(archive).unwrap())
        .read_to_end(&mut v)
        .unwrap();
    v
}

fn pack(path: &Path, tar: &[u8]) {
    let mut gz = flate2::write::GzEncoder::new(
        std::fs::File::create(path).unwrap(),
        flate2::Compression::fast(),
    );
    gz.write_all(tar).unwrap();
    gz.finish().unwrap();
}

/// Where the entry `name` starts in a tar, and its size.
fn entry(tar: &[u8], name: &str) -> (usize, usize) {
    let mut at = 0;
    loop {
        let h = &tar[at..at + 512];
        assert!(h.iter().any(|b| *b != 0), "no {name}");
        let of = |r: std::ops::Range<usize>| {
            String::from_utf8_lossy(&h[r])
                .trim_end_matches('\0')
                .to_owned()
        };
        let size = usize::from_str_radix(of(124..136).trim(), 8).unwrap();
        if of(0..100) == name {
            return (at, size);
        }
        at += 512 + size.div_ceil(512) * 512;
    }
}

#[test]
fn an_archive_is_verified_without_writing_in_the_data_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = data(root.path(), "data", 3);
    let archive = root.path().join("b.tar.gz");
    backup(&home, &archive);
    let before = picture(&home);
    let (ok, out) = neo(&home, &["restore", archive.to_str().unwrap(), "--check"]);
    assert!(ok, "{out}");
    for said in [
        "none missing or changed",
        "config.yaml loads",
        "3 conversations, 3 messages",
        "opens in this neo",
        "not in the archive: .env",
        "nothing was written in the data folder",
    ] {
        assert!(out.contains(said), "`{said}` is not in:\n{out}");
    }
    assert_eq!(picture(&home), before);
    // It does not need a data folder either, and does not make one.
    let none = root.path().join("none");
    let (ok, out) = neo(&none, &["restore", archive.to_str().unwrap(), "--check"]);
    assert!(ok, "{out}");
    assert!(!none.exists());
}

#[test]
fn a_bad_archive_is_refused_with_its_reason_and_changes_nothing() {
    let root = tempfile::tempdir().unwrap();
    let home = data(root.path(), "data", 2);
    let good = root.path().join("good.tar.gz");
    backup(&home, &good);
    let whole = std::fs::read(&good).unwrap();
    let tar = raw(&good);
    let bad = |name: &str| root.path().join(name);
    let mut cases: Vec<(PathBuf, &str)> = Vec::new();

    // The copy stopped in the middle.
    std::fs::write(bad("cut.tar.gz"), &whole[..whole.len() / 2]).unwrap();
    cases.push((bad("cut.tar.gz"), "cut short"));
    // Cut exactly between two entries, before the manifest: a valid compression, a missing end.
    let (at, _) = entry(&tar, "neo-backup/MANIFEST.json");
    pack(&bad("no-end.tar.gz"), &tar[..at]);
    cases.push((bad("no-end.tar.gz"), "cut short"));
    // The end of the compression is missing.
    std::fs::write(bad("no-crc.tar.gz"), &whole[..whole.len() - 6]).unwrap();
    cases.push((bad("no-crc.tar.gz"), "the archive"));
    // One byte of a file changed.
    let mut t = tar.clone();
    let (at, _) = entry(&t, "neo-backup/config.yaml");
    t[at + 512] ^= 1;
    pack(&bad("changed.tar.gz"), &t);
    cases.push((bad("changed.tar.gz"), "config.yaml is not what was saved"));
    // One byte of a header changed.
    let mut t = tar.clone();
    t[at + 3] ^= 1;
    pack(&bad("header.tar.gz"), &t);
    cases.push((bad("header.tar.gz"), "the header of an entry"));
    // A file taken out.
    let mut t = tar.clone();
    let (at, size) = entry(&t, "neo-backup/skills/mine/SKILL.md");
    t.drain(at..at + 512 + size.div_ceil(512) * 512);
    pack(&bad("missing.tar.gz"), &t);
    cases.push((bad("missing.tar.gz"), "SKILL.md is missing"));
    std::fs::write(bad("junk.tar.gz"), "not an archive").unwrap();
    cases.push((bad("junk.tar.gz"), "the archive cannot be read"));

    let before = picture(&home);
    for (archive, reason) in &cases {
        let a = archive.to_str().unwrap();
        for args in [vec!["restore", a, "--check"], vec!["restore", a, "--force"]] {
            let (ok, out) = neo(&home, &args);
            assert!(!ok && out.contains(reason), "{args:?} `{reason}`:\n{out}");
            let after = picture(&home);
            let changed: Vec<_> = before
                .keys()
                .chain(after.keys())
                .filter(|k| before.get(*k) != after.get(*k))
                .collect();
            assert!(changed.is_empty(), "{args:?} changed {changed:?}");
        }
        // A folder that did not exist still does not.
        let fresh = root.path().join("fresh");
        let (ok, _) = neo(&fresh, &["restore", a]);
        assert!(!ok && !fresh.exists(), "{a}");
    }
    let asides = std::fs::read_dir(root.path())
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .contains("avant-restauration")
        })
        .count();
    assert_eq!(asides, 0);
}

/// An archive that is whole, but whose content neo cannot use.
#[test]
fn a_whole_archive_neo_cannot_use_is_refused_before_the_data_moves() {
    let root = tempfile::tempdir().unwrap();
    let home = data(root.path(), "data", 1);
    let before = picture(&home);
    let refused = |archive: &Path, reason: &str| {
        let (ok, out) = neo(&home, &["restore", archive.to_str().unwrap(), "--force"]);
        assert!(!ok && out.contains(reason), "`{reason}`:\n{out}");
        assert!(out.contains("nothing was changed"), "{out}");
        assert!(picture(&home) == before, "`{reason}` changed the data");
    };
    let other = data(root.path(), "other", 1);
    let good = root.path().join("good.tar.gz");
    backup(&other, &good);

    std::fs::write(other.join("config.yaml"), "tools: [not, a, map]\n").unwrap();
    let archive = root.path().join("config.tar.gz");
    backup(&other, &archive);
    refused(&archive, "config.yaml of the archive");

    // The databases a sound neo would not have saved, in archives without a manifest.
    let tar = raw(&good);
    let (end, _) = entry(&tar, "neo-backup/MANIFEST.json");
    let (db, size) = entry(&tar, "neo-backup/neo.db");
    let with = |name: &str, change: &dyn Fn(&mut [u8])| {
        let mut t = tar[..end].to_vec();
        change(&mut t[db + 512..db + 512 + size]);
        t.extend_from_slice(&[0u8; 1024]);
        let path = root.path().join(name);
        pack(&path, &t);
        path
    };
    // `user_version` in the header of the file.
    let future = with("future.tar.gz", &|f| {
        f[60..64].copy_from_slice(&99_999u32.to_be_bytes())
    });
    refused(&future, "update neo first");
    let damaged = with("damaged.tar.gz", &|f| f[8192..40_960].fill(0x5a));
    refused(&damaged, "the database of the archive");
    let foreign = with("foreign.tar.gz", &|f| f[60..64].fill(0));
    refused(&foreign, "not a database of neo");
}

#[test]
fn a_restore_then_a_rollback_gives_back_exactly_what_was_there() {
    let root = tempfile::tempdir().unwrap();
    let saved = data(root.path(), "saved", 2);
    let archive = root.path().join("b.tar.gz");
    backup(&saved, &archive);

    let live = data(root.path(), "live", 5);
    let before = picture(&live);
    let (ok, out) = neo(&live, &["restore", archive.to_str().unwrap(), "--force"]);
    assert!(ok, "{out}");
    let (_, listed) = neo(&live, &["sessions", "list"]);
    assert!(
        listed.contains("saved 0") && !listed.contains("live 0"),
        "{listed}"
    );
    // A program of a skill can still be run.
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &str| {
        std::fs::metadata(live.join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode("skills/mine/scripts/run.sh"), 0o700);
    assert_eq!(mode("config.yaml"), 0o600);
    // The secrets are not mixed in: the command that takes them back is given.
    assert!(!live.join(".env").exists());
    let aside = std::fs::read_dir(root.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().contains("live.avant-restauration-"))
        .expect("what was there is set aside");
    assert!(
        out.contains(&format!("cp -a {}", aside.join(".env").display())),
        "{out}"
    );
    assert!(
        picture(&aside) == before,
        "the folder set aside is not whole"
    );

    // The rollback of the runbook.
    std::fs::rename(&live, root.path().join("rejected")).unwrap();
    std::fs::rename(&aside, &live).unwrap();
    assert!(picture(&live) == before);
    let (_, listed) = neo(&live, &["sessions", "list"]);
    assert!(listed.contains("live 4"), "{listed}");
}

#[test]
fn a_database_in_use_is_never_replaced() {
    let root = tempfile::tempdir().unwrap();
    let home = data(root.path(), "data", 1);
    let archive = root.path().join("b.tar.gz");
    backup(&home, &archive);
    let open = rusqlite::Connection::open(home.join("neo.db")).unwrap();
    open.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
        .unwrap();
    open.query_row("SELECT COUNT(*) FROM sessions", [], |_| Ok(()))
        .unwrap();
    let (ok, out) = neo(&home, &["restore", archive.to_str().unwrap(), "--force"]);
    assert!(!ok && out.contains("stop neo first"), "{out}");
    drop(open);
    let (ok, out) = neo(&home, &["restore", archive.to_str().unwrap(), "--force"]);
    assert!(ok, "{out}");
}

#[test]
fn an_archive_from_before_the_manifest_is_restored_and_said_so() {
    let root = tempfile::tempdir().unwrap();
    let home = data(root.path(), "data", 2);
    let archive = root.path().join("b.tar.gz");
    backup(&home, &archive);
    let tar = raw(&archive);
    let (at, _) = entry(&tar, "neo-backup/MANIFEST.json");
    let mut old = tar[..at].to_vec();
    old.extend_from_slice(&[0u8; 1024]);
    let before = root.path().join("before.tar.gz");
    pack(&before, &old);
    let fresh = root.path().join("fresh");
    let (ok, out) = neo(&fresh, &["restore", before.to_str().unwrap()]);
    assert!(ok && out.contains("before backups had a manifest"), "{out}");
    let (_, listed) = neo(&fresh, &["sessions", "list"]);
    assert!(listed.contains("data 1"), "{listed}");
}

#[test]
fn a_backup_says_what_it_leaves_out_and_does_not_save_itself() {
    let root = tempfile::tempdir().unwrap();
    let home = data(root.path(), "data", 1);
    std::os::unix::fs::symlink("/etc/hostname", home.join("skills/link")).unwrap();
    std::fs::create_dir_all(home.join("avant-restauration-1")).unwrap();
    std::fs::write(home.join("avant-restauration-1/old"), "x").unwrap();
    std::fs::create_dir_all(home.join(".restore-tmp-1")).unwrap();
    std::fs::write(home.join(".restore-tmp-1/old"), "x").unwrap();
    let archive = home.join("b.tar.gz");
    let (ok, out) = neo(&home, &["backup", "-o", archive.to_str().unwrap()]);
    assert!(ok && out.contains("skipped skills/link"), "{out}");
    let fresh = root.path().join("fresh");
    let (ok, out) = neo(&fresh, &["restore", archive.to_str().unwrap()]);
    assert!(
        ok && out.contains("not in the archive: skills/link"),
        "{out}"
    );
    let names: Vec<String> = picture(&fresh)
        .keys()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        [
            "config.yaml",
            "neo.db",
            "skills/mine/SKILL.md",
            "skills/mine/scripts/run.sh"
        ]
    );
}

#[test]
fn a_server_on_postgresql_is_told_that_its_conversations_are_elsewhere() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.yaml"),
        "database:\n  url_env: NEO_DATABASE_URL\n",
    )
    .unwrap();
    let archive = root.path().join("b.tar.gz");
    let (ok, out) = neo(&home, &["backup", "-o", archive.to_str().unwrap()]);
    assert!(ok && out.contains("pg_dump"), "{out}");
    let (ok, out) = neo(&home, &["restore", archive.to_str().unwrap(), "--check"]);
    assert!(ok && out.contains("pg_restore"), "{out}");
}
