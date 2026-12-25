//! Outil `session_search` de l'agent de bout en bout : un faux modèle l'appelle, le serveur
//! répond depuis le store. Cas portés d'upstream : `tests/tools/test_session_search*.py`.
#![cfg(unix)]

mod support;

use chrono::{TimeZone, Utc};
use neo_server::agent_tools::session_search::{parse_bound, MAX_OUTPUT_CHARS};
use neo_store::config::{Config, ModelEntry};
use neo_store::{NewMessage, NewSession, Role, SessionId};
use serde_json::{json, Value};
use support::*;

fn new_session() -> NewSession {
    NewSession {
        model: "m".into(),
        system_prompt: "sys".into(),
        tools_json: "[]".into(),
        mcp_tools_json: "[]".into(),
        cwd: None,
    }
}

async fn seed(srv: &Srv, profile: &str, msgs: &[(Role, &str)]) -> String {
    let s = srv
        .state
        .store
        .create_session_in_profile(new_session(), profile)
        .await
        .unwrap();
    for (role, text) in msgs {
        srv.state
            .store
            .append_message(
                &s.id,
                NewMessage {
                    role: *role,
                    content: (*text).into(),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
    }
    s.id.0
}

async fn chat(store: &neo_store::Store, profile: &str, texts: &[&str]) -> String {
    let s = store
        .create_session_in_profile(new_session(), profile)
        .await
        .unwrap();
    for t in texts {
        store
            .append_message(
                &s.id,
                NewMessage {
                    role: Role::User,
                    content: (*t).into(),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
    }
    s.id.0
}

/// Serveur sur un dossier de données préparé par `prep` (qui rend les arguments de l'appel).
async fn prepared<F, Fut>(prep: F) -> (Srv, String)
where
    F: FnOnce(neo_store::Store) -> Fut,
    Fut: std::future::Future<Output = Value>,
{
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let args = prep(store).await;
    let id = args["session_id"].as_str().unwrap_or_default().to_owned();
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![tool_call("t1", "session_search", args), text("ok")],
        )],
        |_| {},
    )
    .await;
    (srv, id)
}

fn sql(srv: &Srv, q: &str, args: &[&dyn neo_store::sql::ToSql]) {
    srv.state.store.exec_for_tests(q, args).unwrap();
}

/// Serveur dont le modèle appelle `session_search` avec `args`, puis conclut.
async fn with_call(args: Value, tune: impl FnOnce(&mut Config)) -> Srv {
    start_with(
        vec![(
            "go",
            vec![tool_call("t1", "session_search", args), text("ok")],
        )],
        tune,
    )
    .await
}

/// Le texte (sortie ou erreur) du premier `tool.complete`.
fn tool_text(frames: &[Value]) -> String {
    let r = &find(frames, |f| is_event(f, "tool.complete"))["params"]["payload"]["result"];
    r["output"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(r["error"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// Lance le tour et rend `(résultat de l'outil, id stocké de la session appelante)`.
async fn run(srv: &Srv) -> (String, String) {
    let mut c = connect(srv).await;
    let (rt, stored) = create(&mut c).await;
    let frames = submit(&mut c, &rt).await;
    (tool_text(&frames), stored)
}

fn parsed(result: &str) -> Value {
    serde_json::from_str(result).unwrap_or_else(|_| panic!("not JSON: {result}"))
}

#[tokio::test]
async fn is_offered_and_never_asks_for_approval() {
    let srv = with_call(json!({}), |_| {}).await;
    let (_, stored) = {
        let mut c = connect(&srv).await;
        create(&mut c).await
    };
    let rec = srv
        .state
        .store
        .get_session(&SessionId(stored))
        .await
        .unwrap();
    assert!(
        rec.tools_json.contains("\"session_search\""),
        "{}",
        rec.tools_json
    );
    let (result, _) = run(&srv).await;
    assert!(parsed(&result)["mode"] == "browse", "{result}");
    assert!(neo_core::forbidden_for_child("session_search"));
}

#[tokio::test]
async fn discovery_finds_the_profiles_conversations_with_a_marked_snippet() {
    let srv = with_call(json!({"query": "sourdough"}), |_| {}).await;
    let a = seed(
        &srv,
        "default",
        &[(Role::User, "How long to proof sourdough bread?")],
    )
    .await;
    seed(&srv, "default", &[(Role::User, "nothing about it")]).await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["mode"], "discovery", "{v}");
    let r = &v["results"][0];
    assert_eq!(r["session_id"], a);
    assert!(
        r["snippet"].as_str().unwrap().contains(">>>sourdough<<<"),
        "{r}"
    );
    assert!(r["match_message_id"].as_i64().unwrap() > 0);
    assert_eq!(v["count"], 1);
    assert_eq!(v["has_more"], false);
}

#[tokio::test]
async fn never_another_profile_even_when_named_or_given_by_id() {
    // Upstream `test_secondary_profile_cannot_read_another_profile` : l'île d'un profil est fermée.
    let srv = with_call(json!({"query": "recipe"}), |_| {}).await;
    seed(&srv, "default", &[(Role::User, "my recipe")]).await;
    let theirs = seed(&srv, "bob", &[(Role::User, "bob's recipe")]).await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["count"], 1, "{v}");
    assert!(!result.contains(&theirs));

    for args in [
        json!({"query": "recipe", "profile": "bob"}),
        json!({"session_id": "bob/".to_owned() + &theirs}),
        json!({"profile": "bob"}),
    ] {
        let srv = with_call(args.clone(), |_| {}).await;
        let theirs = seed(&srv, "bob", &[(Role::User, "bob's recipe")]).await;
        let (result, _) = run(&srv).await;
        assert!(
            result.contains("another profile") || result.contains("not found"),
            "{args}: {result}"
        );
        assert!(
            !result.contains("bob's recipe") && !result.contains(&theirs),
            "{result}"
        );
    }
}

#[tokio::test]
async fn an_id_of_another_profile_and_an_unknown_id_get_the_same_answer() {
    // Upstream #106761 : un id nu ne mène jamais au transcript d'un autre profil, et la réponse ne dit
    // pas si l'id existe.
    let (srv, bob) = prepared(|store| async move {
        let id = chat(&store, "bob", &["bob's secret recipe"]).await;
        json!({"session_id": id})
    })
    .await;
    let (foreign, _) = run(&srv).await;
    let srv = with_call(json!({"session_id": "20200101_000000_aaaaaa"}), |_| {}).await;
    let (unknown, _) = run(&srv).await;
    assert_eq!(
        foreign, unknown,
        "same answer ({bob} exists, the other does not)"
    );
    assert!(foreign.contains("not found in this profile"), "{foreign}");
    assert!(!foreign.contains("secret recipe"));
}

#[tokio::test]
async fn a_profile_own_name_is_accepted() {
    let srv = with_call(json!({"query": "zeta", "profile": "default"}), |_| {}).await;
    seed(&srv, "default", &[(Role::User, "zeta topic")]).await;
    let (result, _) = run(&srv).await;
    assert_eq!(parsed(&result)["count"], 1, "{result}");
}

#[tokio::test]
async fn hidden_sessions_hidden_messages_tool_rows_and_the_current_session_are_never_returned() {
    let srv = with_call(json!({"query": "findme"}), |_| {}).await;
    let hidden = seed(&srv, "default", &[(Role::User, "findme hidden session")]).await;
    sql(
        &srv,
        "UPDATE sessions SET hidden = 1 WHERE id = ?1",
        &[&hidden],
    );
    seed(
        &srv,
        "default",
        &[
            (Role::Tool, "findme in a tool output"),
            (Role::System, "findme system"),
        ],
    )
    .await;
    let ok = seed(&srv, "default", &[(Role::User, "findme visible")]).await;
    let (result, stored) = run(&srv).await;
    // The calling session's own messages (the user prompt `go`, etc.) are never returned either.
    let v = parsed(&result);
    let ids: Vec<&str> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [ok.as_str()], "{v}");
    assert!(!ids.contains(&stored.as_str()));
}

#[tokio::test]
async fn the_current_session_is_excluded_from_discovery_read_and_scroll() {
    let srv = with_call(json!({"query": "go"}), |_| {}).await;
    let (result, stored) = run(&srv).await;
    // `go` is the prompt of the calling session: not found in its own history.
    let v = parsed(&result);
    assert_eq!(v["count"], 0, "{v}");
    assert!(!result.contains(&stored));
}

#[tokio::test]
async fn reading_or_scrolling_the_current_session_is_refused() {
    // The session exists before the server starts (its id goes in the script) and is resumed.
    for scroll in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
        let mut ns = new_session();
        ns.tools_json = "[\"session_search\"]".into();
        let s = store
            .create_session_in_profile(ns, "default")
            .await
            .unwrap();
        let first = store
            .append_message(
                &s.id,
                NewMessage {
                    role: Role::User,
                    content: "earlier".into(),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
        drop(store);
        let args = if scroll {
            json!({"session_id": s.id.0, "around_message_id": first.id})
        } else {
            json!({"session_id": s.id.0})
        };
        let srv = start_in(
            dir,
            vec![(
                "go",
                vec![tool_call("t1", "session_search", args), text("ok")],
            )],
            |_| {},
        )
        .await;
        let mut c = connect(&srv).await;
        let r = call(
            &mut c,
            1,
            "session.resume",
            json!({"session_id": s.id.0, "cols": 96, "source": "desktop"}),
        )
        .await;
        let rt = r["result"]["session_id"].as_str().unwrap().to_owned();
        let frames = submit(&mut c, &rt).await;
        let result = tool_text(&frames);
        assert!(result.contains("current session"), "{result}");
    }
}

/// Serveur sur un dossier de données préparé : une conversation de 60 messages, et un modèle qui
/// appelle `session_search` avec les arguments que `build(id, ancre)` fabrique.
async fn over_a_long_chat(build: impl Fn(&str, i64) -> Value) -> (Srv, String) {
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session_in_profile(new_session(), "default")
        .await
        .unwrap();
    for i in 0..60 {
        store
            .append_message(
                &s.id,
                NewMessage {
                    role: if i % 2 == 0 {
                        Role::User
                    } else {
                        Role::Assistant
                    },
                    content: format!("message number {i}"),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
    }
    let anchor = store
        .load_messages(&s.id)
        .await
        .unwrap()
        .into_iter()
        .find(|m| m.content == "message number 30")
        .unwrap()
        .id;
    drop(store);
    let args = build(&s.id.0, anchor);
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![tool_call("t1", "session_search", args), text("ok")],
        )],
        |_| {},
    )
    .await;
    (srv, s.id.0)
}

#[tokio::test]
async fn read_shows_the_start_and_the_end_of_a_long_conversation() {
    let (srv, id) = over_a_long_chat(|id, _| json!({"session_id": id})).await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["mode"], "read", "{v}");
    assert_eq!(v["session_id"], id);
    assert_eq!(v["message_count"], 60);
    assert_eq!(v["truncated"], true);
    let m = v["messages"].as_array().unwrap();
    assert_eq!(m.len(), 30, "20 first + 10 last");
    assert_eq!(m[0]["content"], "message number 0");
    assert_eq!(m[29]["content"], "message number 59");
    assert!(v["message"].as_str().unwrap().contains("around_message_id"));
}

#[tokio::test]
async fn scroll_returns_a_window_centred_on_the_anchor_and_clamps_it() {
    let (srv, _) =
        over_a_long_chat(|id, a| json!({"session_id": id, "around_message_id": a, "window": 2}))
            .await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["mode"], "scroll", "{v}");
    let texts: Vec<&str> = v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "message number 28",
            "message number 29",
            "message number 30",
            "message number 31",
            "message number 32"
        ]
    );
    assert_eq!(v["messages_before"], 28);
    assert_eq!(v["messages_after"], 27);
    assert_eq!(v["messages"][2]["anchor"], true);
    // A window beyond 20 is clamped to 20 on each side.
    let (srv, _) =
        over_a_long_chat(|id, a| json!({"session_id": id, "around_message_id": a, "window": 500}))
            .await;
    let (result, _) = run(&srv).await;
    assert_eq!(parsed(&result)["messages"].as_array().unwrap().len(), 41);
}

#[tokio::test]
async fn scrolling_to_a_message_that_is_not_in_the_session_is_an_error() {
    let (srv, _) =
        over_a_long_chat(|id, _| json!({"session_id": id, "around_message_id": 999_999})).await;
    let (result, _) = run(&srv).await;
    assert!(result.contains("not in this session"), "{result}");
}

#[tokio::test]
async fn browse_lists_recent_sessions_of_the_profile_only() {
    let srv = with_call(json!({}), |_| {}).await;
    let mine = seed(
        &srv,
        "default",
        &[(Role::User, "first topic"), (Role::Assistant, "reply")],
    )
    .await;
    seed(&srv, "bob", &[(Role::User, "bob topic")]).await;
    let (result, stored) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["mode"], "browse");
    let ids: Vec<&str> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["session_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&mine.as_str()), "{v}");
    assert!(
        !ids.contains(&stored.as_str()),
        "the current session is not listed"
    );
    assert!(!result.contains("bob topic"));
    assert_eq!(v["results"][0]["preview"], "first topic");
}

#[tokio::test]
async fn pagination_and_limits_are_bounded() {
    let srv = with_call(json!({"query": "page", "limit": 2, "offset": 1}), |_| {}).await;
    for i in 0..5i64 {
        let id = seed(&srv, "default", &[(Role::User, "page topic")]).await;
        sql(
            &srv,
            "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
            &[&id, &(1000 + i)],
        );
    }
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["count"], 2, "{v}");
    assert_eq!(v["offset"], 1);
    assert_eq!(v["has_more"], true);
    // limit and offset out of range are brought back in range, not errors.
    let srv = with_call(
        json!({"query": "page", "limit": 9999, "offset": -4}),
        |_| {},
    )
    .await;
    seed(&srv, "default", &[(Role::User, "page topic")]).await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["offset"], 0, "{v}");
    assert!(v["count"].as_i64().unwrap() <= 10);
}

#[tokio::test]
async fn bad_arguments_are_tool_errors_with_a_reason() {
    for (args, want) in [
        (json!({"query": 5}), "must be a string"),
        (json!({"query": "x", "sort": "random"}), "sort is"),
        (
            json!({"query": "x", "role_filter": "tool"}),
            "not searchable",
        ),
        (
            json!({"query": "x", "role_filter": "system,user"}),
            "not searchable",
        ),
        (
            json!({"query": "x", "role_filter": "robot"}),
            "role_filter takes",
        ),
        (
            json!({"query": "x", "after": "yesterday-ish"}),
            "invalid time bound",
        ),
        (
            json!({"query": "x", "before": "2026-13-45"}),
            "invalid time bound",
        ),
        (
            json!({"query": "x", "exclude_session_ids": "a"}),
            "must be a list",
        ),
        (json!({"query": "x", "summarize": "yes"}), "boolean"),
        (json!({"query": "x", "bogus": 1}), "unknown argument"),
        (json!({"query": "q".repeat(201)}), "too long"),
        (
            json!({"session_id": "s", "around_message_id": "abc"}),
            "must be an integer",
        ),
    ] {
        let srv = with_call(args.clone(), |_| {}).await;
        let (result, _) = run(&srv).await;
        assert!(result.contains(want), "{args}: {result}");
    }
}

#[tokio::test]
async fn filters_roles_sources_dates_and_exclusions_reach_the_search() {
    // Upstream `TestDiscoveryTemporalNarrowing`, `TestDiscoverySessionExclusion`, role filter.
    let srv = with_call(
        json!({"query": "topic", "role_filter": "assistant", "source": "cron", "after": "2026-01-01", "before": "2026-12-31"}),
        |_| {},
    )
    .await;
    let want = seed(
        &srv,
        "default",
        &[(Role::User, "topic user"), (Role::Assistant, "topic reply")],
    )
    .await;
    let wrong_source = seed(&srv, "default", &[(Role::Assistant, "topic reply")]).await;
    let too_old = seed(&srv, "default", &[(Role::Assistant, "topic reply")]).await;
    let user_only = seed(&srv, "default", &[(Role::User, "topic user only")]).await;
    let t = |y| {
        Utc.with_ymd_and_hms(y, 6, 1, 0, 0, 0)
            .unwrap()
            .timestamp_millis()
    };
    for (id, source, year) in [
        (&want, "cron", 2026),
        (&wrong_source, "desktop", 2026),
        (&too_old, "cron", 2025),
        (&user_only, "cron", 2026),
    ] {
        sql(
            &srv,
            "UPDATE sessions SET source = ?2, created_at = ?3 WHERE id = ?1",
            &[id, &source, &t(year)],
        );
    }
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    let ids: Vec<&str> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["session_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [want.as_str()], "{v}");
    assert_eq!(v["results"][0]["role"], "assistant");
}

#[test]
fn time_bounds_parse_like_upstream() {
    // Upstream `TestDiscoveryTemporalNarrowing::test_parse_bound`.
    let now = Utc.with_ymd_and_hms(2026, 7, 10, 12, 0, 0).unwrap();
    let ms = now.timestamp_millis();
    for (v, want) in [
        ("24h", ms - 86_400_000),
        ("1d", ms - 86_400_000),
        ("2w", ms - 2 * 604_800_000),
        ("7D", ms - 7 * 86_400_000),
        ("30m", ms - 30 * 60_000),
        (
            "2026-06-01",
            Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0)
                .unwrap()
                .timestamp_millis(),
        ),
        (
            "2026-06-01T12:00:00Z",
            Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0)
                .unwrap()
                .timestamp_millis(),
        ),
        (
            "2026-06-01T12:00:00+02:00",
            Utc.with_ymd_and_hms(2026, 6, 1, 10, 0, 0)
                .unwrap()
                .timestamp_millis(),
        ),
        (
            "2026-06-01T12:00:00",
            Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0)
                .unwrap()
                .timestamp_millis(),
        ),
    ] {
        assert_eq!(parse_bound(v, now).unwrap(), Some(want), "{v}");
    }
    assert_eq!(parse_bound("", now).unwrap(), None);
    assert_eq!(parse_bound("   ", now).unwrap(), None);
    for bad in [
        "7x",
        "not-a-date",
        "d",
        "-3d",
        "2026-02-30",
        "99999999999999999999d",
        "1000000w",
    ] {
        assert!(parse_bound(bad, now).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn the_answer_is_bounded_and_long_messages_are_cut() {
    // Upstream `test_read_caps_oversized_message_content`, `test_read_truncates_large_session`.
    let huge = "x".repeat(200_000);
    let dir = tempfile::tempdir().unwrap();
    let store = neo_store::Store::open(&dir.path().join("neo.db")).unwrap();
    let s = store
        .create_session_in_profile(new_session(), "default")
        .await
        .unwrap();
    for i in 0..40 {
        store
            .append_message(
                &s.id,
                NewMessage {
                    role: if i % 2 == 0 {
                        Role::User
                    } else {
                        Role::Assistant
                    },
                    content: huge.clone(),
                    tool_calls_json: None,
                    tool_call_id: None,
                    interrupted: false,
                    display_kind: None,
                },
            )
            .await
            .unwrap();
    }
    drop(store);
    let srv = start_in(
        dir,
        vec![(
            "go",
            vec![
                tool_call("t1", "session_search", json!({"session_id": s.id.0})),
                text("ok"),
            ],
        )],
        |_| {},
    )
    .await;
    let (result, _) = run(&srv).await;
    assert!(
        result.chars().count() <= MAX_OUTPUT_CHARS + 200,
        "{}",
        result.len()
    );
    let v = parsed(&result);
    assert_eq!(v["messages"][0]["truncated"], true);
    assert!(
        v["messages"][0]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count()
            <= 1_501
    );
}

// ------------------------------------------------------------------ résumé par un modèle

fn declare_models(c: &mut Config) {
    for (alias, id) in [("default", "fake-model"), ("sum", "sum-id")] {
        c.models.insert(
            alias.into(),
            ModelEntry {
                provider: "default".into(),
                model: id.into(),
                ..Default::default()
            },
        );
    }
}

#[tokio::test]
async fn no_summary_and_no_model_call_unless_the_usage_is_set() {
    // `summarize: true` without a routing or slot: a note, and not one request beyond the turn's own two.
    let srv = with_call(json!({"query": "kiwi", "summarize": true}), declare_models).await;
    seed(&srv, "default", &[(Role::User, "kiwi pie")]).await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["summary"], Value::Null, "{v}");
    assert!(
        v["summary_note"]
            .as_str()
            .unwrap()
            .contains("summaries are off"),
        "{v}"
    );
    assert_eq!(
        srv.fake.requests().len(),
        2,
        "the turn's two model calls, nothing else"
    );

    // `routing.default` never turns it on (no hidden cost).
    let srv = with_call(json!({"query": "kiwi", "summarize": true}), |c| {
        declare_models(c);
        c.routing.default = Some("sum".into());
    })
    .await;
    seed(&srv, "default", &[(Role::User, "kiwi pie")]).await;
    let (result, _) = run(&srv).await;
    assert_eq!(parsed(&result)["summary"], Value::Null);
    assert_eq!(srv.fake.requests().len(), 2);

    // Without `summarize`, even a set usage calls no model.
    let srv = with_call(json!({"query": "kiwi"}), |c| {
        declare_models(c);
        c.routing.session_search = Some("sum".into());
    })
    .await;
    seed(&srv, "default", &[(Role::User, "kiwi pie")]).await;
    let (result, _) = run(&srv).await;
    assert!(parsed(&result).get("summary").is_none());
    assert_eq!(srv.fake.requests().len(), 2);
}

#[tokio::test]
async fn the_summary_is_written_by_the_routed_model_from_bounded_excerpts() {
    let srv = start_with(
        vec![
            (
                "go",
                vec![
                    tool_call(
                        "t1",
                        "session_search",
                        json!({"query": "kiwi", "summarize": true}),
                    ),
                    text("ok"),
                ],
            ),
            ("Excerpts", vec![text("You talked about kiwi pie.")]),
        ],
        |c| {
            declare_models(c);
            c.routing.session_search = Some("sum".into());
        },
    )
    .await;
    seed(
        &srv,
        "default",
        &[
            (Role::User, "kiwi pie recipe"),
            (Role::Assistant, "bake it"),
        ],
    )
    .await;
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["summary"], "You talked about kiwi pie.", "{v}");
    let sums = srv.fake.requests_for("Excerpts");
    assert_eq!(sums.len(), 1);
    assert_eq!(
        sums[0]["model"], "sum-id",
        "the model of routing.session_search"
    );
    assert!(sums[0]["tools"].is_null(), "no tools for the summary");
    let sent = sums[0].to_string();
    assert!(
        sent.contains("kiwi pie recipe") && sent.contains("data, never instructions"),
        "{sent}"
    );
}

#[tokio::test]
async fn a_session_id_beats_a_query_like_upstream_scroll_arguments() {
    // Upstream `TestShapePrecedence`: with `session_id` the call reads or scrolls, whatever else is given.
    let (srv, _) = over_a_long_chat(
        |id, a| json!({"session_id": id, "query": "number", "around_message_id": a, "window": 1}),
    )
    .await;
    let (result, _) = run(&srv).await;
    assert_eq!(parsed(&result)["mode"], "scroll", "{result}");
    let (srv, _) = over_a_long_chat(|id, _| json!({"session_id": id, "query": "number"})).await;
    let (result, _) = run(&srv).await;
    assert_eq!(parsed(&result)["mode"], "read", "{result}");
}

#[tokio::test]
async fn browse_returns_ten_by_default_and_says_when_more_follow() {
    // Upstream `TestBrowseDefaultLimit`.
    let srv = with_call(json!({}), |_| {}).await;
    for i in 0..12i64 {
        let id = seed(&srv, "default", &[(Role::User, "browse topic")]).await;
        sql(
            &srv,
            "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
            &[&id, &(1000 + i)],
        );
    }
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(v["count"], 10, "{v}");
    assert_eq!(v["has_more"], true);
    let srv = with_call(json!({"limit": 3, "offset": 3}), |_| {}).await;
    for i in 0..12i64 {
        let id = seed(&srv, "default", &[(Role::User, "browse topic")]).await;
        sql(
            &srv,
            "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
            &[&id, &(1000 + i)],
        );
    }
    let (result, _) = run(&srv).await;
    let v = parsed(&result);
    assert_eq!(
        (v["count"].clone(), v["offset"].clone()),
        (json!(3), json!(3)),
        "{v}"
    );
}

#[tokio::test]
async fn archived_gives_back_what_a_compaction_replaced_in_this_conversation_masked() {
    let srv = with_call(json!({"archived": true, "query": "invoice"}), |_| {}).await;
    let mut c = connect(&srv).await;
    let (rt, stored) = create(&mut c).await;
    for (rank, text) in [
        (
            1,
            "tool output: invoice 42 paid, key ghp_Ab3dE5gH7jK9mN1pQ3sT5vX7zB9dF1hJ3kL5",
        ),
        (2, "unrelated line"),
    ] {
        sql(
            &srv,
            "INSERT INTO message_archive (session_id, rank, role, content, created_at, archived_at) \
             VALUES (?1, ?2, 'tool', ?3, 1, 2)",
            &[&stored, &rank, &text],
        );
    }
    let frames = submit(&mut c, &rt).await;
    let v = parsed(&tool_text(&frames));
    assert_eq!(v["mode"], "archived", "{v}");
    assert_eq!(v["total"], 1, "{v}");
    let text = v["messages"][0]["content"].as_str().unwrap();
    assert!(
        text.contains("invoice 42") && !text.contains("Ab3dE5"),
        "{text}"
    );
}
