//! A database of any earlier version becomes one of this version with its conversations, and an upgrade
//! that stops half way loses nothing: it goes on, or the copy from before is put back.
//! `docs/migration.md` promises both.

use std::path::Path;

use neo_store::{inspect_database, latest_version, Store, MIGRATIONS};

const SESSION: &str = "20260101_000000_abc123";

/// A database of the version `version`, with one conversation of two messages.
fn database_of(path: &Path, version: u32) {
    let conn = rusqlite::Connection::open(path).unwrap();
    for (_, sql) in MIGRATIONS.iter().filter(|(v, _)| *v <= version) {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", version).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO sessions (id, title, model, system_prompt, tools_json, created_at, updated_at)
           VALUES ('{SESSION}', 'Harbour', 'demo', 'be useful', '[]', 1, 2);
         INSERT INTO messages (session_id, rank, role, content, created_at)
           VALUES ('{SESSION}', 0, 'user', 'the tide is at nine', 1),
                  ('{SESSION}', 1, 'assistant', 'noted: nine', 2);"
    ))
    .unwrap();
}

async fn assert_whole(db: &Path, from: u32) {
    let store = Store::open_sqlite(db).unwrap_or_else(|e| panic!("from version {from}: {e}"));
    assert_eq!(
        store.integrity_report().await.unwrap(),
        Vec::<String>::new(),
        "from version {from}"
    );
    let copy = db.with_extension("check");
    store.snapshot_to(&copy).await.unwrap();
    let r = inspect_database(&copy).unwrap();
    assert_eq!(
        (r.schema, r.sessions, r.messages),
        (latest_version(), 1, 2),
        "from version {from}"
    );
    assert_eq!(r.problems, Vec::<String>::new(), "from version {from}");
    assert_eq!(r.orphans, Vec::<String>::new(), "from version {from}");
    let texts: Vec<String> = rusqlite::Connection::open(&copy)
        .unwrap()
        .prepare("SELECT content FROM messages ORDER BY rank")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|t| t.unwrap())
        .collect();
    assert_eq!(texts, ["the tide is at nine", "noted: nine"], "{from}");
}

#[tokio::test]
async fn every_earlier_version_is_upgraded_with_its_conversations() {
    for (version, _) in MIGRATIONS {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("neo.db");
        database_of(&db, *version);
        assert_whole(&db, *version).await;
    }
}

#[tokio::test]
async fn an_upgrade_that_stops_half_way_goes_on_the_next_time() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("neo.db");
    // Version 100 is the one of neo 1.16; the third migration from there finds its table taken.
    database_of(&db, 100);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE skill_lifecycle (x)")
        .unwrap();
    drop(conn);
    let e = Store::open_sqlite(&db).err().expect("refused").to_string();
    assert!(e.contains("skill_lifecycle"), "{e}");

    // Each step is whole: the version is the one of the last step done, the conversation is there.
    let r = inspect_database(&db).unwrap();
    assert_eq!(
        (r.schema, r.sessions, r.messages, r.problems.len()),
        (102, 1, 2, 0)
    );
    // The copy from before the upgrade is the one the previous neo opens.
    let copy = std::fs::read_dir(home.path().join("backups/upgrades"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().contains("schema0100"))
        .expect("the copy from before");
    let r = inspect_database(&copy).unwrap();
    assert_eq!((r.schema, r.sessions, r.messages), (100, 1, 2));

    // What was in the way is gone: it goes on from there.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("DROP TABLE skill_lifecycle")
        .unwrap();
    assert_whole(&db, 102).await;
}

#[test]
fn a_damaged_file_is_told_from_a_sound_one() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("neo.db");
    database_of(&db, latest_version());
    assert!(inspect_database(&db).unwrap().problems.is_empty());
    let mut bytes = std::fs::read(&db).unwrap();
    // The pages after the first two: the tables and their indexes.
    for b in bytes.iter_mut().skip(8192).take(16384) {
        *b = 0x5a;
    }
    std::fs::write(&db, bytes).unwrap();
    assert!(inspect_database(&db).map_or(true, |r| !r.problems.is_empty()));
    // Reading it created nothing beside it.
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
}

#[test]
fn a_database_open_elsewhere_is_seen() {
    let home = tempfile::tempdir().unwrap();
    let db = home.path().join("neo.db");
    let store = Store::open_sqlite(&db).unwrap();
    assert!(neo_store::database_in_use(&db));
    drop(store);
    assert!(!neo_store::database_in_use(&db));
    assert!(!neo_store::database_in_use(&home.path().join("none.db")));
    assert!(!home.path().join("none.db").exists());
}
