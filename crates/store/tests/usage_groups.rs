//! `Store::usage_by_day`, `usage_by_model` et `usage_counts` : ce que lisent `insights.get` et
//! `/api/analytics/*`.

use neo_store::{NewMessage, NewSession, Role, SessionId, Store};

fn new_session(model: &str) -> NewSession {
    NewSession {
        model: model.into(),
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

const DAY_MS: i64 = 86_400_000;

struct Fx {
    store: Store,
    _dir: tempfile::TempDir,
}

async fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    Fx { store, _dir: dir }
}

impl Fx {
    async fn session(
        &self,
        profile: &str,
        model: &str,
        usage: (u64, u64),
        msgs: usize,
    ) -> SessionId {
        let s = self
            .store
            .create_session_in_profile(new_session(model), profile)
            .await
            .unwrap();
        for i in 0..msgs {
            let role = if i % 2 == 0 {
                Role::User
            } else {
                Role::Assistant
            };
            self.store
                .append_message(&s.id, msg(role, "x"))
                .await
                .unwrap();
        }
        if usage != (0, 0) {
            self.store
                .record_session_usage(&s.id, usage.0, usage.1, 0, 0)
                .await
                .unwrap();
        }
        s.id
    }

    fn created_at(&self, id: &SessionId, ms: i64) {
        self.store
            .exec_for_tests(
                "UPDATE sessions SET created_at = ?2 WHERE id = ?1",
                rusqlite::params![id.0, ms],
            )
            .unwrap();
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[tokio::test]
async fn usage_is_grouped_by_day_and_by_model_and_scoped_by_profile() {
    let f = fx().await;
    let a = f.session("default", "fast", (100, 10), 4).await;
    let _b = f.session("default", "fast", (50, 5), 2).await;
    let c = f.session("default", "smart", (1000, 100), 2).await;
    let _d = f.session("other", "fast", (7, 3), 1).await;
    // Two days ago, and 40 days ago (out of a 30-day window).
    f.created_at(&a, 1_700_000_000_000);
    f.created_at(&c, now_ms() - 40 * DAY_MS);
    let since = now_ms() - 30 * DAY_MS;

    // By model, default profile: the 40-day-old `smart` session is out, `a` (2023) is out too.
    let models = f
        .store
        .usage_by_model(Some("default"), since)
        .await
        .unwrap();
    assert_eq!(models.len(), 1, "{models:?}");
    assert_eq!(models[0].key, "fast");
    assert_eq!(
        (
            models[0].sessions,
            models[0].input,
            models[0].output,
            models[0].calls
        ),
        (1, 50, 5, 1)
    );

    // All time, all profiles: every session, biggest consumer first.
    let all = f.store.usage_by_model(None, 0).await.unwrap();
    let keys: Vec<&str> = all.iter().map(|g| g.key.as_str()).collect();
    assert_eq!(keys, ["smart", "fast"], "{all:?}");
    assert_eq!(all[0].input, 1000);
    // `fast`: a (100) + b (50) + d (7).
    assert_eq!((all[1].sessions, all[1].input, all[1].output), (3, 157, 18));

    // By day: the 2023 session has its own UTC day, ordered oldest first.
    let days = f.store.usage_by_day(Some("default"), 0).await.unwrap();
    assert_eq!(days.first().unwrap().key, "2023-11-14", "{days:?}");
    assert_eq!(days.first().unwrap().sessions, 1);
    assert_eq!(days.iter().map(|d| d.sessions).sum::<u64>(), 3);
    assert!(days.windows(2).all(|w| w[0].key < w[1].key));
    assert!(days.iter().all(|d| d.key.len() == 10));
}

#[tokio::test]
async fn counts_include_every_message_of_the_period() {
    let f = fx().await;
    let old = f.session("default", "m", (0, 0), 5).await;
    f.created_at(&old, now_ms() - 100 * DAY_MS);
    f.session("default", "m", (0, 0), 3).await;
    f.session("other", "m", (0, 0), 2).await;
    let since = now_ms() - 30 * DAY_MS;

    let c = f.store.usage_counts(Some("default"), since).await.unwrap();
    assert_eq!((c.sessions, c.messages), (1, 3));
    let c = f.store.usage_counts(None, since).await.unwrap();
    assert_eq!((c.sessions, c.messages), (2, 5));
    let c = f.store.usage_counts(Some("default"), 0).await.unwrap();
    assert_eq!((c.sessions, c.messages), (2, 8));
    let none = f.store.usage_counts(Some("nobody"), 0).await.unwrap();
    assert_eq!((none.sessions, none.messages), (0, 0));
    assert!(f
        .store
        .usage_by_day(Some("nobody"), 0)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn sessions_are_found_by_exact_title_and_hidden_ones_only_on_request() {
    let f = fx().await;
    let a = f.session("default", "m", (0, 0), 2).await;
    let b = f.session("default", "m", (0, 0), 0).await;
    let c = f.session("other", "m", (0, 0), 1).await;
    for (id, title) in [(&a, "Bot Chat"), (&b, "Bot Chat"), (&c, "Bot Chat")] {
        f.store
            .update_session_flags(
                id,
                neo_store::SessionPatch {
                    title: Some(Some(title.to_owned())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
    }
    f.store
        .update_session_flags(
            &b,
            neo_store::SessionPatch {
                hidden: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let ids = |rows: Vec<neo_store::SessionSummary>| -> Vec<String> {
        rows.into_iter().map(|s| s.id.0).collect()
    };
    // Hidden sessions are left out unless asked for; the profile scopes the search.
    let visible = f
        .store
        .sessions_titled(Some("default"), "Bot Chat", false, 10)
        .await
        .unwrap();
    assert_eq!(ids(visible), std::slice::from_ref(&a.0));
    let all = f
        .store
        .sessions_titled(Some("default"), "Bot Chat", true, 10)
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    let hidden = all.iter().find(|s| s.id == b).unwrap();
    assert!(hidden.hidden);
    assert_eq!((hidden.message_count, hidden.preview.as_str()), (0, ""));
    let everywhere = f
        .store
        .sessions_titled(None, "Bot Chat", true, 10)
        .await
        .unwrap();
    assert_eq!(everywhere.len(), 3);
    // Exact match only, and a limit.
    assert!(f
        .store
        .sessions_titled(None, "Bot", true, 10)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        f.store
            .sessions_titled(None, "Bot Chat", true, 1)
            .await
            .unwrap()
            .len(),
        1
    );
}
