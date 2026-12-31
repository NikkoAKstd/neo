//! The share folder: rights are checked by really reading and writing under the agents' uids (root only:
//! the checks that need another account are skipped elsewhere).
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

use neo_tools::share::{account_of, Access, Share};

const NEO: u32 = 61001;
const CODER: u32 = 61002;

fn share(dir: &Path) -> Share {
    let passwd = dir.join("passwd");
    fs::write(
        &passwd,
        format!(
            "neo-tools:x:{NEO}:{NEO}::/:/bin/false\nneo-p-coder:x:{CODER}:{CODER}::/:/bin/false\n"
        ),
    )
    .unwrap();
    let root = dir.join("neo-share");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    // The real folder is 0750 with the group of the agents; here they pass as "others".
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    Share { root, passwd }
}

fn as_user(uid: u32, script: &str, dir: &Path) -> bool {
    Command::new("sh")
        .args(["-c", script])
        .current_dir(dir)
        .uid(uid)
        .gid(uid)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn names_and_folders_are_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let s = share(tmp.path());
    assert_eq!(account_of("neo").as_deref(), Some("neo-tools"));
    assert_eq!(account_of("default").as_deref(), Some("neo-tools"));
    assert_eq!(account_of("coder").as_deref(), Some("neo-p-coder"));
    assert_eq!(account_of("../x"), None);
    fs::create_dir(s.root.join("site")).unwrap();
    for folder in ["", ".", "..", "a/b", "absent"] {
        assert!(s.set(folder, "coder", Access::Rw).is_err(), "{folder}");
    }
    symlink(tmp.path(), s.root.join("out")).unwrap();
    assert!(
        s.set("out", "coder", Access::Rw).is_err(),
        "a link is not a folder"
    );
    let err = s.set("site", "nobody-yet", Access::Rw).unwrap_err();
    assert!(err.contains("no account yet"), "{err}");
    let reply = s.handle(br#"{"op":"delete"}"#);
    assert_eq!(reply["ok"], false);
}

#[test]
fn a_folder_opens_to_one_agent_and_closes_again() {
    if !rustix::process::geteuid().is_root() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let s = share(tmp.path());
    let site = s.root.join("site");
    fs::create_dir_all(site.join("src")).unwrap();
    fs::write(site.join("src/a.txt"), "mine").unwrap();
    fs::set_permissions(&site, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(tmp.path().join("secret"), "s").unwrap();
    fs::set_permissions(tmp.path().join("secret"), fs::Permissions::from_mode(0o600)).unwrap();
    symlink(tmp.path().join("secret"), site.join("link")).unwrap();

    s.lock().unwrap();
    assert!(
        !as_user(CODER, "cat site/src/a.txt", &s.root),
        "closed once locked"
    );

    s.set("site", "coder", Access::Ro).unwrap();
    assert!(as_user(CODER, "cat site/src/a.txt", &s.root));
    assert!(!as_user(CODER, "echo x > site/src/a.txt", &s.root));
    assert!(
        !as_user(NEO, "cat site/src/a.txt", &s.root),
        "only the agent named"
    );
    assert!(
        !as_user(CODER, "cat site/link", &s.root),
        "a link opens nothing"
    );

    s.set("site", "coder", Access::Rw).unwrap();
    // As the daemon creates on a host root: folders 0770, files 0660.
    let made =
        "umask 077; mkdir -m 770 site/new && echo from-agent > site/new/b && chmod 660 site/new/b \
                && ln site/new/b site/new/c";
    assert!(as_user(CODER, made, &s.root));
    assert_eq!(
        fs::read_to_string(site.join("new/b")).unwrap(),
        "from-agent\n"
    );

    // A second agent reaches what the first one made: it is taken back, then opened.
    s.set("site", "neo", Access::Rw).unwrap();
    assert!(as_user(
        NEO,
        "cat site/new/b && echo more >> site/new/b",
        &s.root
    ));
    let listed = s.list().unwrap();
    assert_eq!(listed[0].0, "site");
    assert_eq!(listed[0].1.len(), 2);

    s.set("site", "coder", Access::None).unwrap();
    assert!(!as_user(CODER, "cat site/new/b", &s.root));
    assert!(!as_user(CODER, "ls site", &s.root));
    assert!(as_user(NEO, "cat site/new/b", &s.root));
}
