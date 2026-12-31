//! The data folder and the PostgreSQL database that go together (the first test needs `NEO_TEST_POSTGRES_URL`).

use neo_store::folder::FOLDER_FILE;
use neo_store::Store;

#[tokio::test(flavor = "multi_thread")]
async fn a_database_only_accepts_the_folder_it_was_first_used_with() {
    let Ok(url) = std::env::var("NEO_TEST_POSTGRES_URL") else {
        return;
    };
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let open =
        |name: &str| Store::open_postgres_in(&url, Some(&format!("folder_{name}_{n}"))).unwrap();
    let (db, other_db) = (open("a"), open("b"));
    let (home, empty, foreign) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    db.check_folder(home.path()).await.unwrap();
    db.check_folder(home.path()).await.unwrap();
    other_db.check_folder(foreign.path()).await.unwrap();

    let said = db.check_folder(empty.path()).await.unwrap_err().to_string();
    assert!(said.contains("does not carry the mark"), "{said}");
    assert!(!empty.path().join(FOLDER_FILE).exists());
    let said = db
        .check_folder(foreign.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(said.contains("belongs to another database"), "{said}");
    let said = open("c")
        .check_folder(home.path())
        .await
        .unwrap_err()
        .to_string();
    assert!(said.contains("does not know the data folder"), "{said}");

    // Once the volume is back, the same server starts again; a restored folder is bound on request.
    db.check_folder(home.path()).await.unwrap();
    db.use_folder(empty.path()).await.unwrap();
    db.check_folder(empty.path()).await.unwrap();
    assert!(db.check_folder(home.path()).await.is_err());
}

#[tokio::test]
async fn sqlite_lives_in_its_folder_and_needs_no_mark() {
    let home = tempfile::tempdir().unwrap();
    let db = Store::open_sqlite(&home.path().join("neo.db")).unwrap();
    db.check_folder(home.path()).await.unwrap();
    assert!(!home.path().join(FOLDER_FILE).exists());
}
