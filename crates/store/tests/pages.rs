use neo_store::{
    ArchivedFilter, MessageOrder, NewMessage, NewSession, Role, SessionId, SessionOrder,
    SessionPatch, SessionQuery, Store, StoreError, MAX_PAGE_LIMIT,
};
use std::time::Duration;

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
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

fn hidden_msg(role: Role, content: &str) -> NewMessage {
    NewMessage {
        display_kind: Some("hidden".into()),
        ..msg(role, content)
    }
}

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (dir, store)
}

async fn tick() {
    tokio::time::sleep(Duration::from_millis(3)).await;
}

fn query() -> SessionQuery {
    SessionQuery {
        limit: 50,
        offset: 0,
        min_messages: 0,
        archived: ArchivedFilter::Include,
        order: SessionOrder::Recent,
    }
}

fn flag_archived(v: bool) -> SessionPatch {
    SessionPatch {
        archived: Some(v),
        ..Default::default()
    }
}

async fn session_with(store: &Store, n: usize) -> SessionId {
    let s = store.create_session(new_session()).await.unwrap();
    for i in 0..n {
        store
            .append_message(&s.id, msg(Role::User, &format!("m{i}")))
            .await
            .unwrap();
    }
    s.id
}

#[tokio::test]
async fn message_ids_are_global_and_increasing_across_sessions() {
    let (_d, store) = open();
    let a = store.create_session(new_session()).await.unwrap().id;
    let b = store.create_session(new_session()).await.unwrap().id;
    let m1 = store
        .append_message(&a, msg(Role::User, "1"))
        .await
        .unwrap();
    let m2 = store
        .append_message(&b, msg(Role::User, "2"))
        .await
        .unwrap();
    let m3 = store
        .append_message(&a, msg(Role::User, "3"))
        .await
        .unwrap();
    assert!(m1.id < m2.id && m2.id < m3.id);
    // ranks stay per-session
    assert_eq!((m1.rank, m2.rank, m3.rank), (0, 0, 1));
    let loaded = store.load_messages(&a).await.unwrap();
    assert_eq!(
        loaded.iter().map(|m| m.id).collect::<Vec<_>>(),
        [m1.id, m3.id]
    );
}

#[tokio::test]
async fn messages_page_latest_returns_chronological_order() {
    let (_d, store) = open();
    let id = session_with(&store, 10).await;
    let p = store
        .messages_page(&id, 3, 0, MessageOrder::Latest)
        .await
        .unwrap();
    assert_eq!(p.total, 10);
    let c: Vec<_> = p.rows.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(c, ["m7", "m8", "m9"]);
    let p = store
        .messages_page(&id, 3, 3, MessageOrder::Latest)
        .await
        .unwrap();
    let c: Vec<_> = p.rows.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(c, ["m4", "m5", "m6"]);
    // partial last page
    let p = store
        .messages_page(&id, 3, 9, MessageOrder::Latest)
        .await
        .unwrap();
    let c: Vec<_> = p.rows.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(c, ["m0"]);
    let p = store
        .messages_page(&id, 4, 2, MessageOrder::Oldest)
        .await
        .unwrap();
    let c: Vec<_> = p.rows.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(c, ["m2", "m3", "m4", "m5"]);
}

#[tokio::test]
async fn messages_page_bounds_limit_and_offset() {
    let (_d, store) = open();
    let id = session_with(&store, 3).await;
    let p = store
        .messages_page(&id, u32::MAX, 0, MessageOrder::Oldest)
        .await
        .unwrap();
    assert_eq!((p.rows.len(), p.total), (3, 3));
    assert_eq!(MAX_PAGE_LIMIT, 500);
    let big = session_with(&store, 0).await;
    for i in 0..(MAX_PAGE_LIMIT + 5) {
        store
            .append_message(&big, msg(Role::User, &i.to_string()))
            .await
            .unwrap();
    }
    let p = store
        .messages_page(&big, 100_000, 0, MessageOrder::Oldest)
        .await
        .unwrap();
    assert_eq!(p.rows.len(), MAX_PAGE_LIMIT as usize);
    assert_eq!(p.total, i64::from(MAX_PAGE_LIMIT) + 5);
    for order in [MessageOrder::Oldest, MessageOrder::Latest] {
        let p = store.messages_page(&id, 10, u32::MAX, order).await.unwrap();
        assert!(p.rows.is_empty());
        assert_eq!(p.total, 3);
    }
    let missing = store
        .messages_page(&SessionId("nope".into()), 10, 0, MessageOrder::Oldest)
        .await;
    assert!(matches!(missing, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn session_page_filters_archived_and_min_messages() {
    let (_d, store) = open();
    let plain = session_with(&store, 2).await;
    let arch = session_with(&store, 2).await;
    let empty = session_with(&store, 0).await;
    store
        .update_session_flags(&arch, flag_archived(true))
        .await
        .unwrap();

    let ids = |p: &neo_store::SessionPage| {
        let mut v: Vec<_> = p.rows.iter().map(|s| s.id.clone()).collect();
        v.sort();
        v
    };
    let sorted = |mut v: Vec<SessionId>| {
        v.sort();
        v
    };

    let p = store
        .session_page(SessionQuery {
            archived: ArchivedFilter::Exclude,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!(ids(&p), sorted(vec![plain.clone(), empty.clone()]));
    assert_eq!(p.total, 2);

    let p = store
        .session_page(SessionQuery {
            archived: ArchivedFilter::Only,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!(ids(&p), vec![arch.clone()]);
    assert!(p.rows[0].archived);

    let p = store.session_page(query()).await.unwrap();
    assert_eq!(p.total, 3);

    let p = store
        .session_page(SessionQuery {
            min_messages: 1,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!(ids(&p), sorted(vec![plain.clone(), arch.clone()]));
    assert_eq!(p.total, 2);

    // total ignores limit/offset and stays consistent with the filters
    let p = store
        .session_page(SessionQuery {
            limit: 1,
            offset: 1,
            min_messages: 1,
            archived: ArchivedFilter::Exclude,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!((p.rows.len(), p.total), (0, 1));

    let p = store
        .session_page(SessionQuery {
            limit: u32::MAX,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!(p.rows.len(), 3);
    assert_eq!(p.rows[0].source, "desktop");
}

#[tokio::test]
async fn session_page_orders_recent_vs_created() {
    let (_d, store) = open();
    let a = session_with(&store, 0).await;
    tick().await;
    let b = session_with(&store, 0).await;
    tick().await;
    let c = session_with(&store, 0).await;
    tick().await;
    store
        .append_message(&a, msg(Role::User, "bump"))
        .await
        .unwrap();

    let recent = store.session_page(query()).await.unwrap();
    let r: Vec<_> = recent.rows.iter().map(|s| s.id.clone()).collect();
    assert_eq!(r, [a.clone(), c.clone(), b.clone()]);
    let created = store
        .session_page(SessionQuery {
            order: SessionOrder::Created,
            ..query()
        })
        .await
        .unwrap();
    let r: Vec<_> = created.rows.iter().map(|s| s.id.clone()).collect();
    assert_eq!(r, [c, b, a]);
}

#[tokio::test]
async fn hidden_messages_are_excluded_from_preview_but_counted() {
    let (_d, store) = open();
    let s = store.create_session(new_session()).await.unwrap().id;
    store
        .append_message(&s, hidden_msg(Role::User, "secret context"))
        .await
        .unwrap();
    store
        .append_message(&s, msg(Role::User, "visible question"))
        .await
        .unwrap();
    store
        .append_message(&s, hidden_msg(Role::Assistant, "hidden answer"))
        .await
        .unwrap();
    let p = store.session_page(query()).await.unwrap();
    assert_eq!(p.rows[0].preview, "visible question");
    // the count includes hidden messages (as the recorded Python server does)
    assert_eq!(p.rows[0].message_count, 3);
    // min_messages counts every message, hidden ones included
    let p = store
        .session_page(SessionQuery {
            min_messages: 3,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!(p.total, 1);
    let p = store
        .session_page(SessionQuery {
            min_messages: 4,
            ..query()
        })
        .await
        .unwrap();
    assert_eq!(p.total, 0);
    // the display kind roundtrips and the raw history keeps everything
    let all = store.load_messages(&s).await.unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].display_kind.as_deref(), Some("hidden"));
    assert_eq!(all[1].display_kind, None);
}

#[tokio::test]
async fn hidden_session_flag_excludes_the_session_from_the_page() {
    let (_d, store) = open();
    let keep = session_with(&store, 1).await;
    let gone = session_with(&store, 1).await;
    let rec = store
        .update_session_flags(
            &gone,
            SessionPatch {
                hidden: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(rec.hidden);
    for archived in [
        ArchivedFilter::Exclude,
        ArchivedFilter::Only,
        ArchivedFilter::Include,
    ] {
        let p = store
            .session_page(SessionQuery {
                archived,
                ..query()
            })
            .await
            .unwrap();
        assert!(p.rows.iter().all(|s| s.id != gone));
        assert_eq!(p.total, p.rows.len() as i64);
    }
    let p = store.session_page(query()).await.unwrap();
    assert_eq!(p.rows.len(), 1);
    assert_eq!(p.rows[0].id, keep);
    // still reachable by id
    assert!(store.get_session(&gone).await.unwrap().hidden);
}

#[tokio::test]
async fn update_flags_roundtrip_and_rejects_nul_or_long_title() {
    let (_d, store) = open();
    let id = session_with(&store, 1).await;
    let rec = store
        .update_session_flags(
            &id,
            SessionPatch {
                title: Some(Some("Titre".into())),
                archived: Some(true),
                pinned: Some(true),
                unread: Some(true),
                hidden: Some(false),
            },
        )
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("Titre"));
    assert!(rec.archived && rec.pinned && rec.unread && !rec.hidden);
    let got = store.get_session(&id).await.unwrap();
    assert!(got.archived && got.pinned && got.unread);
    // partial patch leaves the others alone
    let rec = store
        .update_session_flags(
            &id,
            SessionPatch {
                unread: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(!rec.unread && rec.pinned && rec.archived);
    assert_eq!(rec.title.as_deref(), Some("Titre"));

    let bad = |t: String| SessionPatch {
        title: Some(Some(t)),
        ..Default::default()
    };
    for t in ["a\0b".to_string(), "x".repeat(401)] {
        let r = store.update_session_flags(&id, bad(t)).await;
        assert!(matches!(r, Err(StoreError::InvalidContent(_))), "{r:?}");
    }
    // 400 bytes (100 four-byte characters) is accepted; the limit counts bytes
    store
        .update_session_flags(&id, bad("x".repeat(400)))
        .await
        .unwrap();
    store
        .update_session_flags(&id, bad("😀".repeat(100)))
        .await
        .unwrap();
    let r = store.update_session_flags(&id, bad("é".repeat(201))).await;
    assert!(matches!(r, Err(StoreError::InvalidContent(_))));
    assert_eq!(
        store.get_session(&id).await.unwrap().title,
        Some("😀".repeat(100))
    );
    let r = store
        .update_session_flags(&id, SessionPatch::default())
        .await;
    assert!(matches!(r, Err(StoreError::InvalidContent(_))));
    let r = store
        .update_session_flags(&SessionId("missing".into()), flag_archived(true))
        .await;
    assert!(matches!(r, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn flag_updates_do_not_reorder_the_recent_list_but_title_change_does() {
    let (_d, store) = open();
    let a = session_with(&store, 1).await;
    tick().await;
    let b = session_with(&store, 1).await;
    let order = |store: Store| async move {
        store
            .session_page(query())
            .await
            .unwrap()
            .rows
            .into_iter()
            .map(|s| s.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(order(store.clone()).await, [b.clone(), a.clone()]);
    let before = store.get_session(&a).await.unwrap().updated_at;
    tick().await;
    store
        .update_session_flags(
            &a,
            SessionPatch {
                pinned: Some(true),
                unread: Some(true),
                archived: Some(false),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(store.get_session(&a).await.unwrap().updated_at, before);
    assert_eq!(order(store.clone()).await, [b.clone(), a.clone()]);
    tick().await;
    store
        .update_session_flags(
            &a,
            SessionPatch {
                title: Some(Some("renamed".into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(store.get_session(&a).await.unwrap().updated_at > before);
    assert_eq!(order(store.clone()).await, [a, b]);
}

#[tokio::test]
async fn delete_session_removes_messages_atomically() {
    // The failure is staged with a SQLite trigger on the file: SQLite only.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    let store = Store::open(&path).unwrap();
    let keep = session_with(&store, 2).await;
    let doomed = session_with(&store, 3).await;

    // Failure injected mid-way: the session delete aborts, so the message
    // delete that ran first inside the transaction must be rolled back.
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER block_session_delete BEFORE DELETE ON sessions \
         BEGIN SELECT RAISE(ABORT, 'blocked'); END;",
    )
    .unwrap();
    assert!(store.delete_session(&doomed).await.is_err());
    assert_eq!(store.message_count(&doomed).await.unwrap(), 3);
    assert!(store.get_session(&doomed).await.is_ok());
    raw.execute_batch("DROP TRIGGER block_session_delete;")
        .unwrap();

    store.delete_session(&doomed).await.unwrap();
    assert!(matches!(
        store.get_session(&doomed).await,
        Err(StoreError::NotFound(_))
    ));
    let orphans: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE session_id = ?1",
            [&doomed.0],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0);
    assert_eq!(store.message_count(&keep).await.unwrap(), 2);
    assert!(matches!(
        store.delete_session(&doomed).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn migration_0003_applies_on_a_populated_0002_database() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch(include_str!("../migrations/0001_init.sql"))
            .unwrap();
        c.execute_batch(include_str!("../migrations/0002_auth.sql"))
            .unwrap();
        c.execute_batch(
            "INSERT INTO sessions (id, title, model, system_prompt, tools_json, created_at, updated_at) \
             VALUES ('20260101_000000_abcdef', 'old', 'm', 's', '[]', 1, 1);\
             INSERT INTO messages (session_id, rank, role, content, created_at) \
             VALUES ('20260101_000000_abcdef', 0, 'user', 'bonjour', 1);\
             PRAGMA user_version = 2;",
        )
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    let id = SessionId("20260101_000000_abcdef".into());
    let rec = store.get_session(&id).await.unwrap();
    assert!(!rec.unread && !rec.hidden);
    let msgs = store.load_messages(&id).await.unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].display_kind, None);
    assert!(msgs[0].id > 0);
    let p = store.session_page(query()).await.unwrap();
    assert_eq!(p.rows[0].preview, "bonjour");
    assert_eq!(p.rows[0].message_count, 1);
    assert!(neo_store::latest_version() >= 58);
}

#[tokio::test]
async fn last_messages_reports_omitted() {
    let (_d, store) = open();
    let id = session_with(&store, 5).await;
    let (rows, omitted) = store.last_messages(&id, 2).await.unwrap();
    assert_eq!(
        rows.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
        ["m3", "m4"]
    );
    assert_eq!(omitted, 3);
    let (rows, omitted) = store.last_messages(&id, 50).await.unwrap();
    assert_eq!((rows.len(), omitted), (5, 0));
    let (rows, omitted) = store.last_messages(&id, 0).await.unwrap();
    assert_eq!((rows.len(), omitted), (0, 5));
    assert!(matches!(
        store.last_messages(&SessionId("nope".into()), 3).await,
        Err(StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn sql_like_values_are_treated_as_data() {
    let (_d, store) = open();
    let id = session_with(&store, 1).await;
    let nasty = "'; DROP TABLE sessions; -- 100% _ \" \\ ;";
    store
        .update_session_flags(
            &id,
            SessionPatch {
                title: Some(Some(nasty.into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    store
        .append_message(&id, msg(Role::User, nasty))
        .await
        .unwrap();
    assert_eq!(
        store.get_session(&id).await.unwrap().title.as_deref(),
        Some(nasty)
    );
    let p = store
        .messages_page(&id, 10, 0, MessageOrder::Oldest)
        .await
        .unwrap();
    assert_eq!(p.rows[1].content, nasty);
    // ids with quotes/wildcards are just unknown ids
    for bad in ["' OR '1'='1", "%", "a;--", "x' --"] {
        let sid = SessionId(bad.into());
        assert!(matches!(
            store.get_session(&sid).await,
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            store.delete_session(&sid).await,
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            store.messages_page(&sid, 5, 0, MessageOrder::Latest).await,
            Err(StoreError::NotFound(_))
        ));
    }
    assert_eq!(store.session_page(query()).await.unwrap().total, 1);
}

#[tokio::test]
async fn unicode_titles_and_content_roundtrip() {
    let (_d, store) = open();
    let id = session_with(&store, 0).await;
    let text = "Été ☃ 日本語 🦀 ñandú";
    store
        .update_session_flags(
            &id,
            SessionPatch {
                title: Some(Some(text.into())),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let m = store
        .append_message(&id, msg(Role::User, text))
        .await
        .unwrap();
    assert_eq!(m.content, text);
    let p = store.session_page(query()).await.unwrap();
    assert_eq!(p.rows[0].title.as_deref(), Some(text));
    assert_eq!(p.rows[0].preview, text);
    let page = store
        .messages_page(&id, 5, 0, MessageOrder::Latest)
        .await
        .unwrap();
    assert_eq!(page.rows[0].content, text);
}

async fn big_session(store: &Store, sizes: &[usize]) -> SessionId {
    let s = store.create_session(new_session()).await.unwrap().id;
    for (i, n) in sizes.iter().enumerate() {
        let c = format!("{i}{}", "x".repeat(n - 1));
        store.append_message(&s, msg(Role::User, &c)).await.unwrap();
    }
    s
}

fn first_chars(rows: &[neo_store::MessageRecord]) -> Vec<char> {
    rows.iter()
        .map(|m| m.content.chars().next().unwrap())
        .collect()
}

#[tokio::test]
async fn budgeted_page_keeps_at_least_one_row() {
    let (_d, store) = open();
    let s = big_session(&store, &[1000, 1000, 1000]).await;
    for order in [MessageOrder::Latest, MessageOrder::Oldest] {
        for budget in [10, 0] {
            let p = store
                .messages_page_budgeted(&s, 10, 0, order, budget)
                .await
                .unwrap();
            assert_eq!(p.rows.len(), 1, "{order:?} {budget}");
        }
    }
}

#[tokio::test]
async fn budgeted_page_drops_oldest_first_for_latest() {
    let (_d, store) = open();
    let s = big_session(&store, &[1000, 1000, 1000]).await;
    let p = store
        .messages_page_budgeted(&s, 10, 0, MessageOrder::Latest, 2500)
        .await
        .unwrap();
    // chronological, the oldest row is the one dropped
    assert_eq!(first_chars(&p.rows), ['1', '2']);
    // an offset moves the window first, then the budget applies
    let p = store
        .messages_page_budgeted(&s, 10, 1, MessageOrder::Latest, 1500)
        .await
        .unwrap();
    assert_eq!(first_chars(&p.rows), ['1']);
}

#[tokio::test]
async fn budgeted_page_drops_newest_first_for_oldest() {
    let (_d, store) = open();
    let s = big_session(&store, &[1000, 1000, 1000]).await;
    let p = store
        .messages_page_budgeted(&s, 10, 0, MessageOrder::Oldest, 2500)
        .await
        .unwrap();
    assert_eq!(first_chars(&p.rows), ['0', '1']);
    let p = store
        .messages_page_budgeted(&s, 10, 0, MessageOrder::Oldest, 1_000_000)
        .await
        .unwrap();
    assert_eq!(first_chars(&p.rows), ['0', '1', '2']);
}

#[tokio::test]
async fn budgeted_page_total_is_unaffected() {
    let (_d, store) = open();
    let s = big_session(&store, &[1000, 1000, 1000]).await;
    let p = store
        .messages_page_budgeted(&s, 10, 0, MessageOrder::Latest, 1000)
        .await
        .unwrap();
    assert_eq!((p.rows.len(), p.total), (1, 3));
    let missing = store
        .messages_page_budgeted(&SessionId("nope".into()), 1, 0, MessageOrder::Latest, 1)
        .await;
    assert!(matches!(missing, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn patch_can_clear_the_title_and_bumps_updated_at_once() {
    let (_d, store) = open();
    let id = session_with(&store, 1).await;
    let set = |t: Option<&str>| SessionPatch {
        title: Some(t.map(str::to_owned)),
        ..Default::default()
    };
    let rec = store
        .update_session_flags(&id, set(Some("Nom")))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("Nom"));
    let t1 = rec.updated_at;
    // clearing stores NULL and counts as a change
    let rec = store.update_session_flags(&id, set(None)).await.unwrap();
    assert_eq!(rec.title, None);
    assert!(rec.updated_at > t1);
    // clearing again is not a change; a patch without title leaves it alone
    let t2 = rec.updated_at;
    let rec = store.update_session_flags(&id, set(None)).await.unwrap();
    assert_eq!((rec.title.clone(), rec.updated_at), (None, t2));
    store
        .update_session_flags(&id, set(Some("Nom")))
        .await
        .unwrap();
    let rec = store
        .update_session_flags(&id, flag_archived(true))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("Nom"));
    // the list shows NULL again
    store.update_session_flags(&id, set(None)).await.unwrap();
    let p = store.session_page(query()).await.unwrap();
    assert_eq!(p.rows[0].title, None);
}

#[tokio::test]
async fn budgeted_page_counts_bytes_not_chars() {
    let (_d, store) = open();
    let s = store.create_session(new_session()).await.unwrap().id;
    // 400 four-byte characters = 1600 bytes per row (only 400 chars).
    for _ in 0..3 {
        let c = "😀".repeat(400);
        assert_eq!(c.len(), 1600);
        store.append_message(&s, msg(Role::User, &c)).await.unwrap();
    }
    let p = store
        .messages_page_budgeted(&s, 10, 0, MessageOrder::Latest, 2500)
        .await
        .unwrap();
    assert_eq!(p.rows.len(), 1, "counted in chars, 3 rows would fit");
}

#[tokio::test]
async fn budgeted_page_boundary_is_inclusive() {
    let (_d, store) = open();
    let s = big_session(&store, &[1000, 1000, 1000]).await;
    for order in [MessageOrder::Latest, MessageOrder::Oldest] {
        let p = store
            .messages_page_budgeted(&s, 10, 0, order, 2000)
            .await
            .unwrap();
        assert_eq!(
            p.rows.len(),
            2,
            "{order:?}: a total equal to the budget fits"
        );
    }
}

#[tokio::test]
async fn migration_0004_adds_tool_call_id_to_a_populated_0003_database() {
    // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neo.db");
    {
        let c = rusqlite::Connection::open(&path).unwrap();
        for sql in [
            include_str!("../migrations/0001_init.sql"),
            include_str!("../migrations/0002_auth.sql"),
            include_str!("../migrations/0003_session_flags.sql"),
        ] {
            c.execute_batch(sql).unwrap();
        }
        c.execute_batch(
            "INSERT INTO sessions (id, title, model, system_prompt, tools_json, created_at, updated_at) \
             VALUES ('20260101_000000_abcdef', 'old', 'm', 's', '[]', 1, 1);\
             INSERT INTO messages (session_id, rank, role, content, created_at) \
             VALUES ('20260101_000000_abcdef', 0, 'user', 'bonjour', 1);\
             PRAGMA user_version = 3;",
        )
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    let id = SessionId("20260101_000000_abcdef".into());
    let msgs = store.load_messages(&id).await.unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].tool_call_id, None);
}

#[tokio::test]
async fn tool_messages_round_trip_in_pages() {
    let (_d, store) = open();
    let id = session_with(&store, 0).await;
    let mut a = msg(Role::Assistant, "");
    a.tool_calls_json = Some(r#"[{"id":"c1"}]"#.into());
    store.append_message(&id, a).await.unwrap();
    let mut t = msg(Role::Tool, "result");
    t.tool_call_id = Some("c1".into());
    store.append_message(&id, t).await.unwrap();
    let page = store
        .messages_page_budgeted(&id, 10, 0, MessageOrder::Oldest, 1 << 20)
        .await
        .unwrap();
    assert_eq!(
        page.rows[0].tool_calls_json.as_deref(),
        Some(r#"[{"id":"c1"}]"#)
    );
    assert_eq!(page.rows[0].tool_call_id, None);
    assert_eq!(page.rows[1].tool_call_id.as_deref(), Some("c1"));
    let all = store.load_messages(&id).await.unwrap();
    assert_eq!(all[1].tool_call_id.as_deref(), Some("c1"));
}
