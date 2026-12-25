//! File permissions outside systemd (unix only): newly created directories
//! are 0700, the database 0600; pre-existing ones are never chmod-ed.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use neo_store::config::{write_secret, Config};
use neo_store::{NewSession, Store};

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn open_creates_private_dirs_and_database() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("a/b/neo.db");
    let store = Store::open(&db).unwrap();
    // Force -wal/-shm into existence.
    // The pooled connection stays open (the store is alive) and keeps them.
    store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "s".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    assert_eq!(mode(&root.path().join("a")), 0o700);
    assert_eq!(mode(&root.path().join("a/b")), 0o700);
    assert_eq!(mode(&db), 0o600);
    for suffix in ["-wal", "-shm"] {
        let p = root.path().join(format!("a/b/neo.db{suffix}"));
        assert!(p.exists(), "{suffix} must exist while the store is open");
        assert_eq!(mode(&p), 0o600, "{suffix}");
    }
}

#[test]
fn open_never_chmods_existing_dir_or_database() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("home");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let db = dir.join("neo.db");
    std::fs::write(&db, b"").unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(Store::open(&db).unwrap());
    assert_eq!(mode(&dir), 0o755, "existing directory untouched");
    assert_eq!(mode(&db), 0o644, "existing database untouched");
}

#[test]
fn config_and_secret_writes_create_a_private_home() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("x/home");
    Config::default_for(&home).save_atomic(&home).unwrap();
    assert_eq!(mode(&root.path().join("x")), 0o700);
    assert_eq!(mode(&home), 0o700);
    assert_eq!(
        mode(&home.join("config.yaml")),
        0o600,
        "config.yaml is private"
    );
    // A rewrite keeps it private even if it was loosened meanwhile.
    std::fs::set_permissions(
        home.join("config.yaml"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    Config::default_for(&home).save_atomic(&home).unwrap();
    assert_eq!(mode(&home.join("config.yaml")), 0o600);

    let home2 = root.path().join("y/home2");
    write_secret(&home2, "KEY", "v").unwrap();
    assert_eq!(mode(&home2), 0o700);
    assert_eq!(mode(&home2.join(".env")), 0o600);

    // An existing home is not modified.
    let home3 = root.path().join("z");
    std::fs::create_dir(&home3).unwrap();
    std::fs::set_permissions(&home3, std::fs::Permissions::from_mode(0o755)).unwrap();
    write_secret(&home3, "KEY", "v").unwrap();
    assert_eq!(mode(&home3), 0o755);
}
