//! The copy of a SQLite database made before its schema is upgraded, and the failures of the database.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use neo_store::{latest_version, Store, MIGRATIONS};

/// A database as the version before this one left it, with one user in it.
fn older_database(path: &Path, back: usize) -> u32 {
    let conn = rusqlite::Connection::open(path).unwrap();
    let kept = &MIGRATIONS[..MIGRATIONS.len() - back];
    for (_, sql) in kept {
        conn.execute_batch(sql).unwrap();
    }
    let version = kept.last().unwrap().0;
    conn.pragma_update(None, "user_version", version).unwrap();
    conn.execute_batch("CREATE TABLE marker (v TEXT); INSERT INTO marker VALUES ('before')")
        .unwrap();
    version
}

fn copies(home: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(home.join("backups/upgrades"))
        .map(|d| d.map(|e| e.unwrap().path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn version_of(path: &Path) -> u32 {
    rusqlite::Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

#[test]
fn an_older_database_is_copied_before_it_is_upgraded() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("neo.db");
    let old = older_database(&db, 1);
    drop(Store::open_sqlite(&db).unwrap());
    assert_eq!(version_of(&db), latest_version());

    let made = copies(home.path());
    assert_eq!(made.len(), 1, "{made:?}");
    // The previous version of neo can open it, with what it contained.
    assert_eq!(version_of(&made[0]), old);
    let marker: String = rusqlite::Connection::open(&made[0])
        .unwrap()
        .query_row("SELECT v FROM marker", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marker, "before");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&made[0]), 0o600);
        assert_eq!(mode(made[0].parent().unwrap()), 0o700);
    }

    // Opened again: nothing to upgrade, nothing to copy.
    drop(Store::open_sqlite(&db).unwrap());
    assert_eq!(copies(home.path()), made);
}

#[test]
fn a_new_database_is_not_copied() {
    let home = tempfile::tempdir().unwrap();
    drop(Store::open_sqlite(&home.path().join("neo.db")).unwrap());
    assert!(!home.path().join("backups").exists());
}

#[test]
fn without_a_copy_the_database_is_left_as_it_was() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("neo.db");
    let old = older_database(&db, 1);
    // A file where the folder should be: the copy cannot be written, whoever runs the test.
    std::fs::write(home.path().join("backups"), "").unwrap();
    let e = Store::open_sqlite(&db).err().expect("refused").to_string();
    assert!(
        e.contains("Nothing was changed") && e.contains("NEO_SKIP_UPGRADE_COPY=1"),
        "{e}"
    );
    assert_eq!(version_of(&db), old);
}

#[test]
fn only_the_last_three_copies_are_kept() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("backups/upgrades");
    std::fs::create_dir_all(&dir).unwrap();
    for n in 0..4 {
        let f = std::fs::File::create(dir.join(format!("neo-schema000{n}-1.db"))).unwrap();
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(1000 - n * 100);
        f.set_modified(then).unwrap();
    }
    // Not a copy of ours to remove.
    std::fs::write(dir.join("notes.txt"), "").unwrap();
    let db = home.path().join("neo.db");
    older_database(&db, 2);
    drop(Store::open_sqlite(&db).unwrap());
    let names: Vec<String> = copies(home.path())
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 4, "{names:?}");
    assert!(names.contains(&"notes.txt".to_owned()));
    assert!(names.contains(&"neo-schema0003-1.db".to_owned()));
    assert!(!names.contains(&"neo-schema0001-1.db".to_owned()));
}

/// A caller may drop the error: it is counted and said all the same, with where it happened.
#[tokio::test]
async fn a_failure_of_the_database_never_goes_unseen() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let out = seen.clone();
    neo_store::on_failure(move |at, e| {
        out.lock().unwrap().push(format!("{}: {e}", at.file()));
    });
    let home = tempfile::tempdir().unwrap();
    let store = Store::open(&home.path().join("neo.db")).unwrap();
    // A refusal is an answer, not a failure.
    let missing = neo_store::SessionId("nobody".into());
    assert!(store.get_session(&missing).await.is_err());
    assert_eq!(neo_store::failures(), 0);

    store
        .exec_for_tests("DROP TABLE approval_rules", &[])
        .unwrap();
    let _ = store.forget_profile_approvals("coder").await;
    assert_eq!(neo_store::failures(), 1);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        seen[0].contains("approval_rules.rs") && seen[0].contains("approval_rules"),
        "{seen:?}"
    );
}
