use neo_store::{NewMessage, NewSession, Role, SessionId, Store, StoreError, MAX_MESSAGE_BYTES};
use std::collections::HashSet;
use std::time::Duration;

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: Some("/tmp".into()),
    }
}

fn msg(role: Role, content: &str) -> NewMessage {
    NewMessage {
        role,
        content: content.into(),
        tool_calls_json: None,
        tool_call_id: None,
        interrupted: false,
        display_kind: None,
    }
}

fn db_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("neo.db")
}

#[tokio::test]
async fn tool_call_id_is_validated_like_other_texts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let mut m = msg(Role::Tool, "x");
    m.tool_call_id = Some("a\0b".into());
    assert!(matches!(
        store.append_message(&s.id, m).await,
        Err(StoreError::InvalidContent(_))
    ));
    let mut m = msg(Role::Tool, "x");
    m.tool_call_id = Some("a".repeat(MAX_MESSAGE_BYTES + 1));
    assert!(matches!(
        store.append_message(&s.id, m).await,
        Err(StoreError::TooLarge { .. })
    ));
}

#[tokio::test]
async fn messages_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let id;
    {
        let store = Store::open(&db_path(&dir)).unwrap();
        let s = store.create_session(new_session()).await.unwrap();
        id = s.id.clone();
        store
            .append_message(&id, msg(Role::User, "salut"))
            .await
            .unwrap();
        let mut a = msg(Role::Assistant, "bonjour");
        a.tool_calls_json = Some(r#"[{"id":"1"}]"#.into());
        store.append_message(&id, a).await.unwrap();
        store.set_title(&id, "Un titre").await.unwrap();
    }
    let store = Store::open(&db_path(&dir)).unwrap();
    let msgs = store.load_messages(&id).await.unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(
        (msgs[0].rank, msgs[0].role, msgs[0].content.as_str()),
        (0, Role::User, "salut")
    );
    assert_eq!((msgs[1].rank, msgs[1].role), (1, Role::Assistant));
    assert_eq!(msgs[1].tool_calls_json.as_deref(), Some(r#"[{"id":"1"}]"#));
    let sessions = store.list_sessions(10, 0).await.unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].title.as_deref(), Some("Un titre"));
    assert_eq!(sessions[0].cwd.as_deref(), Some("/tmp"));
    assert!(!sessions[0].pinned && !sessions[0].archived);
}

#[tokio::test]
async fn pragmas_are_wal_normal_and_small_cache() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let modes = store.pragma_all("journal_mode").await.unwrap();
    let syncs = store.pragma_all("synchronous").await.unwrap();
    let caches = store.pragma_all("cache_size").await.unwrap();
    assert_eq!(modes.len(), 2, "pool of 2 connections");
    assert!(modes.iter().all(|m| m == "wal"), "{modes:?}");
    assert!(syncs.iter().all(|s| s == "1"), "NORMAL = 1: {syncs:?}");
    assert!(caches.iter().all(|c| c == "-8192"), "~8 MiB: {caches:?}");
}

#[tokio::test]
async fn list_sessions_is_paginated_and_ordered_by_updated_at_desc() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(store.create_session(new_session()).await.unwrap().id);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let all = store.list_sessions(10, 0).await.unwrap();
    let order: Vec<_> = all.iter().map(|s| s.id.clone()).collect();
    assert_eq!(order, vec![ids[2].clone(), ids[1].clone(), ids[0].clone()]);

    // appending a message bumps updated_at
    let before = all[2].updated_at;
    store
        .append_message(&ids[0], msg(Role::User, "x"))
        .await
        .unwrap();
    let all = store.list_sessions(10, 0).await.unwrap();
    assert_eq!(all[0].id, ids[0]);
    assert!(all[0].updated_at > before);

    let page1 = store.list_sessions(2, 0).await.unwrap();
    let page2 = store.list_sessions(2, 2).await.unwrap();
    assert_eq!(page1.len(), 2);
    assert_eq!(page2.len(), 1);
    assert_eq!(page1[0].id, ids[0]);
    assert_eq!(page1[1].id, ids[2]);
    assert_eq!(page2[0].id, ids[1]);
}

#[tokio::test]
async fn message_over_limit_is_rejected_with_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let ok = "a".repeat(MAX_MESSAGE_BYTES);
    store
        .append_message(&s.id, msg(Role::Tool, &ok))
        .await
        .unwrap();
    let too_big = "a".repeat(MAX_MESSAGE_BYTES + 1);
    let err = store
        .append_message(&s.id, msg(Role::Tool, &too_big))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::TooLarge { .. }), "{err:?}");
    assert_eq!(store.load_messages(&s.id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn unicode_roundtrips_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let text = "Salut 👨‍👩‍👧‍👦🎉 e\u{301} مرحبا بالعالم \u{202E}שלום\u{202C} 日本語";
    store
        .append_message(&s.id, msg(Role::User, text))
        .await
        .unwrap();
    store.set_title(&s.id, text).await.unwrap();
    let msgs = store.load_messages(&s.id).await.unwrap();
    assert_eq!(msgs[0].content, text);
    let list = store.list_sessions(1, 0).await.unwrap();
    assert_eq!(list[0].title.as_deref(), Some(text));
}

#[tokio::test]
async fn nul_character_is_rejected_with_invalid_content() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let err = store
        .append_message(&s.id, msg(Role::User, "a\0b"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidContent(_)), "{err:?}");
    let err = store.set_title(&s.id, "t\0").await.unwrap_err();
    assert!(matches!(err, StoreError::InvalidContent(_)), "{err:?}");
    assert!(store.load_messages(&s.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn reopen_refuses_database_from_the_future() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = db_path(&dir);
    drop(Store::open(&path).unwrap());
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.pragma_update(None, "user_version", 9999).unwrap();
    }
    let err = Store::open(&path).err().expect("must refuse");
    assert!(
        matches!(err, StoreError::FromTheFuture { found: 9999, .. }),
        "{err:?}"
    );
}

#[tokio::test]
async fn reopen_is_a_noop_on_up_to_date_database() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = db_path(&dir);
    let s = Store::open(&path)
        .unwrap()
        .create_session(new_session())
        .await
        .unwrap();
    let store = Store::open(&path).unwrap();
    assert_eq!(store.list_sessions(10, 0).await.unwrap()[0].id, s.id);
}

#[tokio::test]
async fn create_session_ids_are_unique_and_well_formed() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let mut seen = HashSet::new();
    for _ in 0..200 {
        let id = store.create_session(new_session()).await.unwrap().id.0;
        let b = id.as_bytes();
        assert_eq!(b.len(), 22, "{id}");
        assert!(b[..8].iter().all(u8::is_ascii_digit), "{id}");
        assert_eq!(b[8], b'_');
        assert!(b[9..15].iter().all(u8::is_ascii_digit), "{id}");
        assert_eq!(b[15], b'_');
        assert!(
            b[16..]
                .iter()
                .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')),
            "{id}"
        );
        assert!(seen.insert(id));
    }
}

#[tokio::test]
async fn concurrent_appends_keep_ranks_contiguous() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let mut handles = Vec::new();
    for i in 0..16 {
        let (store, id) = (store.clone(), s.id.clone());
        handles.push(tokio::spawn(async move {
            store
                .append_message(&id, msg(Role::User, &format!("m{i}")))
                .await
                .unwrap()
                .rank
        }));
    }
    let mut ranks = Vec::new();
    for h in handles {
        ranks.push(h.await.unwrap());
    }
    ranks.sort();
    assert_eq!(ranks, (0..16).collect::<Vec<i64>>());
    let loaded = store.load_messages(&s.id).await.unwrap();
    assert_eq!(
        loaded.iter().map(|m| m.rank).collect::<Vec<_>>(),
        (0..16).collect::<Vec<i64>>()
    );
}

#[tokio::test]
async fn interrupted_flag_roundtrips() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let mut m = msg(Role::Assistant, "coupé");
    m.interrupted = true;
    assert!(store.append_message(&s.id, m).await.unwrap().interrupted);
    store
        .append_message(&s.id, msg(Role::User, "ok"))
        .await
        .unwrap();
    let l = store.load_messages(&s.id).await.unwrap();
    assert!(l[0].interrupted && !l[1].interrupted);
}

#[tokio::test]
async fn unknown_session_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let ghost = SessionId("nope".into());
    assert!(matches!(
        store.append_message(&ghost, msg(Role::User, "x")).await,
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.set_title(&ghost, "x").await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn session_summaries_give_title_preview_and_count_without_loading_history() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let empty = store.create_session(new_session()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(5)).await;
    let s = store.create_session(new_session()).await.unwrap();
    store
        .append_message(&s.id, msg(Role::System, "ignored: not a user message"))
        .await
        .unwrap();
    let long = format!("{}é", "x".repeat(300));
    store
        .append_message(&s.id, msg(Role::User, &long))
        .await
        .unwrap();
    store
        .append_message(&s.id, msg(Role::Assistant, "reply"))
        .await
        .unwrap();
    store.set_title(&s.id, "Titre 日本").await.unwrap();

    let sums = store.session_summaries(10, 0).await.unwrap();
    assert_eq!(sums.len(), 2);
    // `s` was touched last: first.
    assert_eq!(sums[0].id, s.id);
    assert_eq!(sums[0].title.as_deref(), Some("Titre 日本"));
    assert_eq!(sums[0].message_count, 3);
    assert_eq!(
        sums[0].preview,
        "x".repeat(100),
        "first USER message, 100 chars"
    );
    assert!(sums[0].created_at <= sums[0].updated_at);
    // A session without message: empty preview, zero count, no title.
    assert_eq!(sums[1].id, empty.id);
    assert_eq!(sums[1].message_count, 0);
    assert_eq!(sums[1].preview, "");
    assert_eq!(sums[1].title, None);
}

#[tokio::test]
async fn session_summaries_preview_truncates_on_chars_not_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    let text = "日".repeat(150);
    store
        .append_message(&s.id, msg(Role::User, &text))
        .await
        .unwrap();
    let sums = store.session_summaries(1, 0).await.unwrap();
    assert_eq!(sums[0].preview, "日".repeat(100));
}

#[tokio::test]
async fn session_summaries_are_paginated_in_list_order() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(store.create_session(new_session()).await.unwrap().id);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let p1 = store.session_summaries(2, 0).await.unwrap();
    let p2 = store.session_summaries(2, 2).await.unwrap();
    assert_eq!(
        p1.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        vec![ids[2].clone(), ids[1].clone()]
    );
    assert_eq!(p2.len(), 1);
    assert_eq!(p2[0].id, ids[0]);
    assert!(store.session_summaries(2, 50).await.unwrap().is_empty());
}

#[tokio::test]
async fn message_count_counts_rows_and_zero_for_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let s = store.create_session(new_session()).await.unwrap();
    assert_eq!(store.message_count(&s.id).await.unwrap(), 0);
    store
        .append_message(&s.id, msg(Role::User, "a"))
        .await
        .unwrap();
    assert_eq!(store.message_count(&s.id).await.unwrap(), 1);
    assert_eq!(
        store
            .message_count(&SessionId("nope".into()))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn ids_are_not_reused_after_delete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let a = store.create_session(new_session()).await.unwrap().id;
    let first = store
        .append_message(&a, msg(Role::User, "one"))
        .await
        .unwrap()
        .id;
    let last = store
        .append_message(&a, msg(Role::Assistant, "two"))
        .await
        .unwrap()
        .id;
    // Deleting the session that holds the highest ids must not free them.
    store.delete_session(&a).await.unwrap();
    let b = store.create_session(new_session()).await.unwrap().id;
    let next = store
        .append_message(&b, msg(Role::User, "three"))
        .await
        .unwrap()
        .id;
    assert!(first < last && last < next, "{first} {last} {next}");
}

#[tokio::test]
async fn display_kind_other_than_hidden_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_path(&dir)).unwrap();
    let id = store.create_session(new_session()).await.unwrap().id;
    let oversized = "h".repeat(MAX_MESSAGE_BYTES + 1);
    for bad in ["HIDDEN", "steer", "", "hidden ", "a\0b", oversized.as_str()] {
        let mut m = msg(Role::User, "x");
        m.display_kind = Some(bad.into());
        let err = store.append_message(&id, m).await.unwrap_err();
        assert!(
            matches!(err, StoreError::InvalidContent(_)),
            "{:?}: {err:?}",
            bad.len()
        );
    }
    assert!(store.load_messages(&id).await.unwrap().is_empty());
    let mut ok = msg(Role::User, "x");
    ok.display_kind = Some("hidden".into());
    store.append_message(&id, ok).await.unwrap();
}
