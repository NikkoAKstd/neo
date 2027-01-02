//! Journal d'audit chaîné, annuaire, propriétaires de sessions, purge et copie de la base.

use neo_store::Expiry;
use neo_store::{AuditQuery, NewAudit, NewMessage, NewSession, Role, Spent, Store};

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

fn open() -> (Store, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    (store, dir)
}

fn audit(actor: &str, action: &str) -> NewAudit {
    NewAudit {
        actor: actor.into(),
        action: action.into(),
        target: "t".into(),
        outcome: String::new(),
        detail: serde_json::json!({"k": 1}),
    }
}

#[tokio::test]
async fn the_audit_chain_detects_a_tampered_row() {
    let (store, _dir) = open();
    for i in 0..5 {
        store
            .audit_append(audit("alice", &format!("config.write.{i}")))
            .await
            .unwrap();
    }
    let check = store.audit_verify().await.unwrap();
    assert_eq!((check.entries, check.broken_at), (5, None));
    let rows = store
        .audit_list(AuditQuery {
            action: Some("config.".into()),
            limit: 3,
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert!(rows[0].id > rows[1].id);
    assert_eq!(rows[0].outcome, "ok");

    // Quelqu'un réécrit une ligne directement dans la base.
    store
        .exec_for_tests("UPDATE audit_log SET actor = 'mallory' WHERE id = 3", &[])
        .unwrap();
    let check = store.audit_verify().await.unwrap();
    assert_eq!(check.broken_at, Some(3));
}

#[tokio::test]
async fn pruning_keeps_the_rest_of_the_chain_valid() {
    let (store, _dir) = open();
    for _ in 0..3 {
        store.audit_append(audit("a", "x")).await.unwrap();
    }
    let n = store.audit_prune(i64::MAX).await.unwrap();
    assert_eq!(n, 3);
    store.audit_append(audit("a", "y")).await.unwrap();
    assert_eq!(store.audit_verify().await.unwrap().broken_at, None);
}

#[tokio::test]
async fn users_are_seen_disabled_and_purged_with_their_sessions() {
    let (store, _dir) = open();
    let u = store
        .user_seen("Alice@ex.com", Some(vec!["staff".into()]))
        .await
        .unwrap();
    assert_eq!(u.groups, vec!["staff".to_owned()]);
    // Une visite sans groupes connus garde les derniers.
    let u = store.user_seen("alice@ex.com", None).await.unwrap();
    assert_eq!(u.groups, vec!["staff".to_owned()]);
    store.user_set_disabled("alice@ex.com", true).await.unwrap();
    assert!(
        store
            .user_get("ALICE@ex.com")
            .await
            .unwrap()
            .unwrap()
            .disabled
    );

    let s = store.create_session(new_session()).await.unwrap();
    store.session_claim(&s.id, "alice@ex.com").await.unwrap();
    store.session_claim(&s.id, "bob@ex.com").await.unwrap(); // déjà prise
    assert_eq!(
        store.session_owner(&s.id).await.unwrap().as_deref(),
        Some("alice@ex.com")
    );
    store
        .append_message(
            &s.id,
            NewMessage {
                role: Role::User,
                content: "bonjour".into(),
                tool_calls_json: None,
                tool_call_id: None,
                interrupted: false,
                display_kind: None,
            },
        )
        .await
        .unwrap();
    let export = store.export_user("alice@ex.com").await.unwrap();
    assert_eq!(export["sessions"][0]["messages"][0]["content"], "bonjour");

    let spent = Spent {
        input: 10,
        output: 5,
        cached: 4,
        cost_nusd: 7,
    };
    store
        .user_ledger_add("alice@ex.com", "m", spent)
        .await
        .unwrap();
    assert_eq!(
        store.user_ledger_today("alice@ex.com").await.unwrap(),
        vec![("m".into(), spent)]
    );

    assert_eq!(store.purge_user("alice@ex.com").await.unwrap(), 1);
    assert!(store.get_session(&s.id).await.is_err());
    assert!(store.user_get("alice@ex.com").await.unwrap().is_none());
    assert!(store
        .user_ledger_today("alice@ex.com")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn old_unpinned_sessions_are_purged_and_the_database_is_snapshotted() {
    let (store, dir) = open();
    let a = store.create_session(new_session()).await.unwrap();
    let b = store.create_session(new_session()).await.unwrap();
    store
        .update_session_flags(
            &b.id,
            neo_store::SessionPatch {
                pinned: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let gone = store.purge_sessions_before(all(), vec![]).await.unwrap();
    assert_eq!(gone, vec![a.id.0.clone()]);
    assert!(store.get_session(&b.id).await.is_ok());

    let dest = dir.path().join("copy.db");
    if neo_store::testing_on_postgres() {
        // No SQLite snapshot of a PostgreSQL database: pg_dump's job.
        assert!(store.snapshot_to(&dest).await.is_err());
        return;
    }
    store.snapshot_to(&dest).await.unwrap();
    let copy = Store::open(&dest).unwrap();
    assert!(copy.get_session(&b.id).await.is_ok());

    // A duration of its own ends what a pin keeps.
    assert!(store
        .purge_sessions_before(
            Expiry {
                pinned_before_ms: Some(0),
                ..all()
            },
            vec![]
        )
        .await
        .unwrap()
        .is_empty());
    let gone = store
        .purge_sessions_before(
            Expiry {
                before_ms: Some(0),
                pinned_before_ms: Some(i64::MAX),
                ..all()
            },
            vec![],
        )
        .await
        .unwrap();
    assert_eq!(gone, vec![b.id.0.clone()]);
}

#[tokio::test]
async fn the_conversations_about_to_be_deleted_are_counted() {
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    store
        .create_session(neo_store::NewSession {
            model: "m".into(),
            system_prompt: "sys".into(),
            tools_json: "[]".into(),
            mcp_tools_json: "[]".into(),
            cwd: None,
        })
        .await
        .unwrap();
    assert_eq!(
        store
            .count_sessions_before(
                Expiry {
                    before_ms: Some(0),
                    ..all()
                },
                None
            )
            .await
            .unwrap(),
        0
    );
    assert_eq!(store.count_sessions_before(all(), None).await.unwrap(), 1);
    assert_eq!(
        store
            .count_sessions_before(all(), Some("ann"))
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn a_held_owner_keeps_every_conversation() {
    let (store, _dir) = open();
    let s = store.create_session(new_session()).await.unwrap();
    store.session_claim(&s.id, "ann@ex.com").await.unwrap();
    let held = || vec!["Ann@ex.com".to_owned()];
    assert!(store
        .purge_sessions_before(
            Expiry {
                held: held(),
                ..all()
            },
            vec![]
        )
        .await
        .unwrap()
        .is_empty());
    let due = store.count_sessions_before(
        Expiry {
            held: held(),
            ..all()
        },
        None,
    );
    assert_eq!(due.await.unwrap(), 0);
    let gone = store.purge_sessions_before(all(), vec![]);
    assert_eq!(gone.await.unwrap().len(), 1);
}

fn all() -> Expiry {
    Expiry {
        before_ms: Some(i64::MAX),
        ..Default::default()
    }
}

#[tokio::test]
async fn an_agent_with_its_own_duration_follows_it() {
    let (store, _dir) = open();
    store.create_session(new_session()).await.unwrap();
    let kept = Expiry {
        agents: [("default".to_owned(), 0)].into(),
        ..all()
    };
    assert_eq!(store.count_sessions_before(kept, None).await.unwrap(), 0);
    // Only agents with a duration: the others stay.
    let only = |agent: &str| Expiry {
        agents: [(agent.to_owned(), i64::MAX)].into(),
        ..Default::default()
    };
    assert_eq!(
        store.count_sessions_before(only("hr"), None).await.unwrap(),
        0
    );
    let gone = store.purge_sessions_before(only("default"), vec![]);
    assert_eq!(gone.await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_conversation_under_a_hold_of_its_own_is_not_purged() {
    let (store, _dir) = open();
    let held = store.create_session(new_session()).await.unwrap();
    let other = store.create_session(new_session()).await.unwrap();
    let mut expiry = all();
    expiry.held = vec![format!("conversation:{}", held.id.0)];
    let gone = store.purge_sessions_before(expiry, vec![]).await.unwrap();
    assert_eq!(gone, vec![other.id.0]);
    assert!(store.get_session(&held.id).await.is_ok());
}
