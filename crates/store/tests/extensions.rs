//! Migration 0006: activation states, MCP tool cache, tools frozen per session.

use neo_store::{effective_enabled, ExtKind, NewSession, SessionId, Store, StoreError};

fn open() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (dir, store)
}

#[tokio::test]
async fn migration_6_applies_on_a_v5_database_without_loss() {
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
            include_str!("../migrations/0004_tool_messages.sql"),
            include_str!("../migrations/0005_cron.sql"),
        ] {
            c.execute_batch(sql).unwrap();
        }
        c.execute_batch(
            "INSERT INTO sessions (id, title, model, system_prompt, tools_json, created_at, updated_at) \
             VALUES ('20260101_000000_abcdef', 'old', 'm', 's', '[]', 1, 1);\
             INSERT INTO cron_jobs (id, name, prompt, schedule, timezone, created_at, updated_at) \
             VALUES ('job1', 'j', 'p', 'every 60m', 'UTC', 1, 1);\
             PRAGMA user_version = 5;",
        )
        .unwrap();
    }
    let store = Store::open(&path).unwrap();
    assert!(neo_store::latest_version() >= 58);
    let rec = store
        .get_session(&SessionId("20260101_000000_abcdef".into()))
        .await
        .unwrap();
    assert_eq!(rec.title.as_deref(), Some("old"));
    assert_eq!(rec.mcp_tools_json, "[]");
    assert_eq!(store.list_jobs().await.unwrap().len(), 1);
    assert!(store
        .extension_overrides(ExtKind::Skill)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn states_roundtrip_per_kind() {
    let (_d, store) = open();
    store
        .set_extension_enabled(ExtKind::Skill, "a", true)
        .await
        .unwrap();
    store
        .set_extension_enabled(ExtKind::Skill, "b", false)
        .await
        .unwrap();
    store
        .set_extension_enabled(ExtKind::Mcp, "a", false)
        .await
        .unwrap();
    // Replacing keeps one row.
    store
        .set_extension_enabled(ExtKind::Skill, "a", false)
        .await
        .unwrap();
    let skills = store.extension_overrides(ExtKind::Skill).await.unwrap();
    assert_eq!(skills.len(), 2);
    assert!(!skills["a"]);
    assert!(!skills["b"]);
    let mcp = store.extension_overrides(ExtKind::Mcp).await.unwrap();
    assert_eq!(mcp.len(), 1);
    store.clear_extension(ExtKind::Skill, "a").await.unwrap();
    store.clear_extension(ExtKind::Skill, "zz").await.unwrap();
    let skills = store.extension_overrides(ExtKind::Skill).await.unwrap();
    assert_eq!(skills.keys().collect::<Vec<_>>(), ["b"]);
    assert_eq!(
        store.extension_overrides(ExtKind::Mcp).await.unwrap().len(),
        1
    );
}

#[test]
fn effective_enabled_truth_table() {
    assert!(effective_enabled(true, None));
    assert!(!effective_enabled(false, None));
    assert!(effective_enabled(false, Some(true)));
    assert!(!effective_enabled(true, Some(false)));
    assert!(effective_enabled(true, Some(true)));
    assert!(!effective_enabled(false, Some(false)));
}

#[tokio::test]
async fn mcp_cache_replace_and_stale_hash_read_as_is() {
    let (_d, store) = open();
    assert_eq!(store.mcp_cache_get("s").await.unwrap(), None);
    store.mcp_cache_put("s", "h1", "[1]").await.unwrap();
    store.mcp_cache_put("s", "h2", "[2]").await.unwrap();
    assert_eq!(
        store.mcp_cache_get("s").await.unwrap(),
        Some(("h2".to_string(), "[2]".to_string()))
    );
    store.mcp_cache_put("t", "h9", "[]").await.unwrap();
    store.mcp_cache_drop("s").await.unwrap();
    store.mcp_cache_drop("s").await.unwrap();
    assert_eq!(store.mcp_cache_get("s").await.unwrap(), None);
    assert!(store.mcp_cache_get("t").await.unwrap().is_some());
}

#[tokio::test]
async fn the_501st_state_of_a_kind_is_refused() {
    let (_d, store) = open();
    for i in 0..500 {
        store
            .set_extension_enabled(ExtKind::Skill, &format!("s{i}"), true)
            .await
            .unwrap();
    }
    // Updating an existing one still works, and another kind is independent.
    store
        .set_extension_enabled(ExtKind::Skill, "s0", false)
        .await
        .unwrap();
    store
        .set_extension_enabled(ExtKind::Mcp, "m", true)
        .await
        .unwrap();
    let err = store
        .set_extension_enabled(ExtKind::Skill, "extra", true)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, StoreError::Conflict(m) if m == "too many extension states"),
        "{err:?}"
    );
}

#[tokio::test]
async fn create_session_stores_and_rereads_mcp_tools() {
    let (_d, store) = open();
    let rec = store
        .create_session(NewSession {
            model: "m".into(),
            system_prompt: "s".into(),
            tools_json: "[]".into(),
            mcp_tools_json: r#"["mcp__srv__t"]"#.into(),
            cwd: None,
        })
        .await
        .unwrap();
    assert_eq!(rec.mcp_tools_json, r#"["mcp__srv__t"]"#);
    let again = store.get_session(&rec.id).await.unwrap();
    assert_eq!(again.mcp_tools_json, r#"["mcp__srv__t"]"#);
}

/// The tools of a session are frozen at its creation: the snapshot reads
/// them back from `mcp_tools_json`; a legacy or corrupt value means none.
#[tokio::test]
async fn the_snapshot_reads_the_frozen_dynamic_tools() {
    use neo_core::{FrozenTool, SessionRepo};
    let (_d, store) = open();
    let tool = FrozenTool {
        definition: serde_json::json!({"type": "function",
            "function": {"name": "mcp__srv__t", "parameters": {"type": "object"}}}),
        provider_key: "srv:t".into(),
        deferred: false,
    };
    let make = |json: String| {
        let store = store.clone();
        async move {
            store
                .create_session(NewSession {
                    model: "m".into(),
                    system_prompt: "s".into(),
                    tools_json: "[]".into(),
                    mcp_tools_json: json,
                    cwd: None,
                })
                .await
                .unwrap()
        }
    };
    let a = make(serde_json::to_string(&vec![tool.clone()]).unwrap()).await;
    // Later sessions get other tools (the live set changes): `a` keeps its own.
    let other = FrozenTool {
        provider_key: "srv:other".into(),
        ..tool.clone()
    };
    let _later = make(serde_json::to_string(&vec![other.clone()]).unwrap()).await;
    assert_eq!(
        store.session(&a.id.0).await.unwrap().extra_tools,
        vec![tool.clone()]
    );
    assert_eq!(
        store.session(&_later.id.0).await.unwrap().extra_tools,
        vec![other]
    );
    let b = make(r#"["mcp__srv__t"]"#.into()).await;
    assert!(store.session(&b.id.0).await.unwrap().extra_tools.is_empty());
    let c = make("[]".into()).await;
    assert!(store.session(&c.id.0).await.unwrap().extra_tools.is_empty());
}

// --- activation par profil ------------------------------------------------------------------

mod scoped {
    use neo_store::{effective_scoped, ExtKind, Store, MAX_EXTENSION_STATES};

    fn store() -> (Store, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Store::open(&dir.path().join("h.db")).unwrap(), dir)
    }
    fn key(p: &str, n: &str) -> (String, String) {
        (p.to_string(), n.to_string())
    }

    #[test]
    fn precedence_is_profile_then_global_then_default() {
        assert!(effective_scoped(true, None, None));
        assert!(!effective_scoped(false, None, None));
        assert!(!effective_scoped(true, Some(false), None)); // global beats the default
        assert!(effective_scoped(false, Some(true), None));
        assert!(effective_scoped(true, Some(false), Some(true))); // profile beats global
        assert!(!effective_scoped(false, Some(true), Some(false)));
    }

    #[tokio::test]
    async fn the_same_name_is_independent_per_profile() {
        let (s, _d) = store();
        s.set_extension_enabled_for(ExtKind::Skill, "demo", Some("a"), true)
            .await
            .unwrap();
        s.set_extension_enabled_for(ExtKind::Skill, "demo", Some("b"), false)
            .await
            .unwrap();
        s.set_extension_enabled(ExtKind::Skill, "demo", false)
            .await
            .unwrap(); // global
        let all = s.extension_overrides_scoped(ExtKind::Skill).await.unwrap();
        assert_eq!(all.len(), 3);
        assert!(all[&key("a", "demo")]);
        assert!(!all[&key("b", "demo")]);
        assert!(!all[&key("", "demo")]);
        // `extension_overrides` (what MCP uses) only sees the global rows
        let global = s.extension_overrides(ExtKind::Skill).await.unwrap();
        assert_eq!(global.len(), 1);
        assert!(!global["demo"]);
    }

    #[tokio::test]
    async fn an_update_replaces_in_place_and_kinds_do_not_mix() {
        let (s, _d) = store();
        s.set_extension_enabled_for(ExtKind::Skill, "x", Some("a"), true)
            .await
            .unwrap();
        s.set_extension_enabled_for(ExtKind::Skill, "x", Some("a"), false)
            .await
            .unwrap();
        s.set_extension_enabled_for(ExtKind::Mcp, "x", Some("a"), true)
            .await
            .unwrap();
        let skills = s.extension_overrides_scoped(ExtKind::Skill).await.unwrap();
        assert_eq!((skills.len(), skills[&key("a", "x")]), (1, false));
        assert_eq!(
            s.extension_overrides_scoped(ExtKind::Mcp)
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn clearing_one_scope_leaves_the_others() {
        let (s, _d) = store();
        s.set_extension_enabled_for(ExtKind::Skill, "x", Some("a"), true)
            .await
            .unwrap();
        s.set_extension_enabled(ExtKind::Skill, "x", false)
            .await
            .unwrap();
        s.clear_extension_for(ExtKind::Skill, "x", Some("a"))
            .await
            .unwrap();
        let all = s.extension_overrides_scoped(ExtKind::Skill).await.unwrap();
        assert_eq!(all.keys().cloned().collect::<Vec<_>>(), [key("", "x")]);
        s.clear_extension(ExtKind::Skill, "x").await.unwrap();
        assert!(s
            .extension_overrides_scoped(ExtKind::Skill)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn deleting_a_profile_clears_only_its_rows() {
        let (s, _d) = store();
        for (p, n) in [("a", "x"), ("a", "y"), ("b", "x")] {
            s.set_extension_enabled_for(ExtKind::Skill, n, Some(p), true)
                .await
                .unwrap();
        }
        s.set_extension_enabled(ExtKind::Skill, "x", false)
            .await
            .unwrap();
        assert_eq!(s.clear_profile_extensions("a").await.unwrap(), 2);
        let all = s.extension_overrides_scoped(ExtKind::Skill).await.unwrap();
        assert_eq!(
            all.keys().cloned().collect::<Vec<_>>(),
            [key("", "x"), key("b", "x")]
        );
        // the empty scope is the global one: it is never cleared this way
        assert_eq!(s.clear_profile_extensions("").await.unwrap(), 0);
        assert_eq!(
            s.extension_overrides_scoped(ExtKind::Skill)
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn the_cap_counts_rows_of_every_scope() {
        let (s, _d) = store();
        for i in 0..MAX_EXTENSION_STATES {
            s.set_extension_enabled_for(ExtKind::Skill, &format!("n{i}"), Some("a"), true)
                .await
                .unwrap();
        }
        assert!(s
            .set_extension_enabled_for(ExtKind::Skill, "one-more", Some("b"), true)
            .await
            .is_err());
        // an update of an existing row is still allowed at the cap
        s.set_extension_enabled_for(ExtKind::Skill, "n0", Some("a"), false)
            .await
            .unwrap();
    }

    #[test]
    fn existing_global_rows_survive_the_migration_as_global() {
        // SQLite itself (its file, PRAGMAs, an old schema): nothing to check on PostgreSQL.
        if neo_store::testing_on_postgres() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        {
            let c = rusqlite::Connection::open(&path).unwrap();
            for (v, sql) in neo_store::MIGRATIONS.iter().filter(|(v, _)| *v <= 7) {
                c.execute_batch(sql).unwrap();
                c.pragma_update(None, "user_version", *v).unwrap();
            }
            c.execute("INSERT INTO extension_state (kind, name, enabled, updated_at) VALUES ('skill', 'old', 0, 1)", []).unwrap();
            c.execute("INSERT INTO extension_state (kind, name, enabled, updated_at) VALUES ('mcp', 'srv', 1, 2)", []).unwrap();
        }
        let s = Store::open(&path).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let skills = rt
            .block_on(s.extension_overrides_scoped(ExtKind::Skill))
            .unwrap();
        assert_eq!(skills.len(), 1);
        assert!(!skills[&key("", "old")]);
        assert!(rt.block_on(s.extension_overrides(ExtKind::Mcp)).unwrap()["srv"]);
    }
}
