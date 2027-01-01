//! Moteur de recherche de l'outil `session_search` : `Store::search_messages`.
//! Cas portés de `upstream/hermes-agent/tests/persistence_sqlite/conversation_store/test_message_search.py`,
//! `tests/tools/test_session_search.py` et `test_session_search_profile_scope.py`.

use neo_store::{
    search_terms, NewMessage, NewSession, Role, SearchQuery, SessionId, Store, MAX_SEARCH_LIMIT,
    MAX_SEARCH_WORDS,
};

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

struct Fx {
    store: Store,
    dir: tempfile::TempDir,
}

async fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("neo.db")).unwrap();
    Fx { store, dir }
}

impl Fx {
    fn sql(&self, sql: &str, args: &[&dyn neo_store::sql::ToSql]) {
        self.store.exec_for_tests(sql, args).unwrap();
    }

    /// A session of `profile` holding the given `(role, text)` messages.
    async fn chat(&self, profile: &str, msgs: &[(Role, &str)]) -> SessionId {
        let s = self
            .store
            .create_session_in_profile(new_session(), profile)
            .await
            .unwrap();
        for (r, t) in msgs {
            self.store.append_message(&s.id, msg(*r, t)).await.unwrap();
        }
        s.id
    }

    async fn find(&self, q: &str) -> Vec<String> {
        self.search(SearchQuery {
            query: q,
            profile: Some("default"),
            limit: 50,
            ..SearchQuery::default()
        })
        .await
    }

    async fn search(&self, q: SearchQuery<'_>) -> Vec<String> {
        self.store
            .search_messages(q)
            .await
            .unwrap()
            .hits
            .into_iter()
            .map(|h| h.session_id)
            .collect()
    }
}

/// The title holds the word, so every message of the conversation matches: the excerpt still comes from one that says it.
#[tokio::test]
async fn the_excerpt_shows_the_word_even_when_the_title_has_it() {
    let f = fx().await;
    let id = f
        .chat(
            "default",
            &[
                (Role::User, "the docker question"),
                (Role::Assistant, "an answer"),
                (Role::User, "thanks"),
            ],
        )
        .await;
    f.store.set_title(&id, "Docker").await.unwrap();
    let only_title = f.chat("default", &[(Role::User, "nothing here")]).await;
    f.store.set_title(&only_title, "docker too").await.unwrap();
    let page = f
        .store
        .search_messages(SearchQuery {
            query: "docker",
            profile: Some("default"),
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    let snippet = |id: &SessionId| {
        let hit = page.hits.iter().find(|h| h.session_id == id.0).unwrap();
        hit.snippet.clone()
    };
    assert_eq!(page.hits.len(), 2);
    assert_eq!(snippet(&id), "the >>>docker<<< question");
    assert_eq!(snippet(&only_title), "nothing here");
}

/// Accents and the plural ending do not matter, and the query language keeps its meaning.
#[tokio::test]
async fn accents_and_plurals_are_ignored() {
    let f = fx().await;
    let due = f
        .chat(
            "default",
            &[(Role::User, "Quelle est l'Échéance du contrat ?")],
        )
        .await;
    let news = f
        .chat("default", &[(Role::User, "the news of today")])
        .await;
    let only = |id: &SessionId| vec![id.0.clone()];
    assert_eq!(f.find("echeance").await, only(&due));
    assert_eq!(f.find("ÉCHÉANCE").await, only(&due));
    assert_eq!(f.find("contrats").await, only(&due));
    assert_eq!(f.find("\"echeance du contrat\"").await, only(&due));
    // A quoted word, a `prefix*` and an excluded word keep their ending.
    assert_eq!(f.find("\"contrats\"").await, Vec::<String>::new());
    assert_eq!(f.find("contrats*").await, Vec::<String>::new());
    assert_eq!(f.find("today NOT news").await, Vec::<String>::new());
    assert_eq!(f.find("today NOT contrats").await, only(&news));
    let page = f
        .store
        .search_messages(SearchQuery {
            query: "echeance",
            profile: Some("default"),
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert!(
        page.hits[0].snippet.contains(">>>Échéance<<<"),
        "{:?}",
        page.hits[0].snippet
    );
}

#[tokio::test]
async fn finds_content_and_marks_the_match() {
    let f = fx().await;
    let a = f
        .chat(
            "default",
            &[(Role::User, "How do I deploy the Docker container?")],
        )
        .await;
    f.chat("default", &[(Role::User, "something unrelated")])
        .await;
    let page = f
        .store
        .search_messages(SearchQuery {
            query: "docker",
            profile: Some("default"),
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].session_id, a.0);
    assert!(
        page.hits[0].snippet.contains(">>>Docker<<<"),
        "{:?}",
        page.hits[0]
    );
    assert!(page.hits[0].message_id > 0);
    assert!(!page.has_more);
}

#[tokio::test]
async fn every_word_must_match_in_the_same_message() {
    let f = fx().await;
    let both = f
        .chat("default", &[(Role::User, "bake bread with sourdough")])
        .await;
    f.chat(
        "default",
        &[(Role::User, "bake"), (Role::Assistant, "sourdough")],
    )
    .await;
    assert_eq!(f.find("bread sourdough").await, [both.0]);
}

#[tokio::test]
async fn special_characters_are_literal_never_a_query_language() {
    // Upstream `test_query_stays_parsable` / `sanitize_fts5_query_strips_dangerous_chars` : ici il n'y a
    // pas de FTS, chaque caractère est littéral et rien ne fait échouer la requête.
    let f = fx().await;
    let id = f
        .chat(
            "default",
            &[(
                Role::User,
                "50% done, snake_case, C:\\temp, \"quoted\", a*b, x-y, (paren), NEAR OR AND",
            )],
        )
        .await;
    for q in [
        "50%",
        "snake_case",
        "C:\\temp",
        "a*b",
        "x-y",
        "(paren)",
        "NEAR",
        "OR",
        "AND",
        "\"quoted\"",
    ] {
        assert_eq!(f.find(q).await, std::slice::from_ref(&id.0), "query {q:?}");
    }
    // Wildcards of LIKE do not match anything by themselves.
    for q in [
        "%",
        "_",
        "\\",
        "%%",
        "_%",
        "*",
        "\"",
        "\"\"",
        "'; DROP TABLE messages; --",
        "\0",
    ] {
        let r = f
            .store
            .search_messages(SearchQuery {
                query: q,
                profile: Some("default"),
                limit: 10,
                ..SearchQuery::default()
            })
            .await;
        assert!(r.is_ok(), "query {q:?} must not fail");
    }
    assert!(f.find("%%").await.is_empty());
    assert!(f.find("b_n").await.is_empty(), "`_` is not a wildcard");
}

#[tokio::test]
async fn a_quoted_phrase_is_one_term_and_an_unbalanced_quote_is_literal() {
    let f = fx().await;
    let exact = f
        .chat("default", &[(Role::User, "the quick brown fox")])
        .await;
    f.chat("default", &[(Role::User, "brown the fox quick")])
        .await;
    assert_eq!(
        f.find("\"quick brown\"").await,
        std::slice::from_ref(&exact.0)
    );
    assert_eq!(f.find("\"quick   brown\"").await, [exact.0]);
    // Unbalanced: the quote is an ordinary character, so nothing matches `"quick`.
    assert!(f.find("\"quick brown").await.is_empty());
    assert_eq!(search_terms("a \"b c\" d"), ["a", "b c", "d"]);
    assert_eq!(search_terms("  Foo  foo BAR "), ["foo", "bar"]);
    assert_eq!(search_terms("\"\" x"), ["x"]);
}

#[tokio::test]
async fn long_queries_are_capped_and_do_not_crash() {
    let f = fx().await;
    let id = f.chat("default", &[(Role::User, "alpha beta gamma")]).await;
    // Only the first MAX_SEARCH_WORDS terms count.
    let q = format!("alpha beta gamma {}", "zzz ".repeat(100));
    assert_eq!(search_terms(&q).len(), MAX_SEARCH_WORDS.min(4));
    assert_eq!(f.find(&q).await.len(), 0, "`zzz` is among the five terms");
    let q = format!("alpha {}", "x".repeat(10_000));
    assert!(f.find(&q).await.is_empty());
    assert_eq!(search_terms(&q)[1].chars().count(), 100);
    assert_eq!(f.find("alpha beta alpha beta alpha beta").await, [id.0]);
}

#[tokio::test]
async fn blank_queries_return_nothing() {
    let f = fx().await;
    f.chat("default", &[(Role::User, "anything")]).await;
    for q in ["", "   ", "\t\n", "\"\"", "\" \""] {
        assert!(f.find(q).await.is_empty(), "{q:?}");
    }
}

#[tokio::test]
async fn pagination_walks_the_conversations_without_gaps_or_repeats() {
    let f = fx().await;
    let mut ids = Vec::new();
    for i in 0..7i64 {
        let id = f
            .chat("default", &[(Role::User, &format!("needle number {i}"))])
            .await
            .0;
        // Distinct activity times: the order is the one asserted below, not a tie-break by id.
        let t = 1_000 + i;
        f.sql(
            "UPDATE sessions SET updated_at = ?2 WHERE id = ?1",
            &[&id, &t],
        );
        ids.push(id);
    }
    // Most recently active first.
    ids.reverse();
    let mut seen = Vec::new();
    for page in 0..4u32 {
        let p = f
            .store
            .search_messages(SearchQuery {
                query: "needle",
                profile: Some("default"),
                limit: 3,
                offset: page * 3,
                ..SearchQuery::default()
            })
            .await
            .unwrap();
        assert_eq!(p.has_more, page < 2, "page {page}");
        seen.extend(p.hits.into_iter().map(|h| h.session_id));
    }
    assert_eq!(seen, ids);
    // Past the end: nothing, no error. A huge offset is bounded, not an error.
    for offset in [7u32, 100, u32::MAX] {
        let p = f
            .store
            .search_messages(SearchQuery {
                query: "needle",
                profile: Some("default"),
                limit: 3,
                offset,
                ..SearchQuery::default()
            })
            .await
            .unwrap();
        assert!(p.hits.is_empty() && !p.has_more, "offset {offset}");
    }
}

#[tokio::test]
async fn the_limit_is_clamped() {
    let f = fx().await;
    for i in 0..3 {
        f.chat("default", &[(Role::User, &format!("clamp {i}"))])
            .await;
    }
    let one = f
        .store
        .search_messages(SearchQuery {
            query: "clamp",
            profile: Some("default"),
            limit: 0,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(one.hits.len(), 1, "limit 0 is 1");
    assert!(one.has_more);
    let all = f
        .store
        .search_messages(SearchQuery {
            query: "clamp",
            profile: Some("default"),
            limit: u32::MAX,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert!(all.hits.len() <= MAX_SEARCH_LIMIT as usize);
    assert_eq!(all.hits.len(), 3);
}

#[tokio::test]
async fn a_profile_search_never_sees_another_profile() {
    // Upstream `test_secondary_profile_cannot_read_another_profile`.
    let f = fx().await;
    let mine = f
        .chat("alice", &[(Role::User, "secret recipe of alice")])
        .await;
    let theirs = f.chat("bob", &[(Role::User, "secret recipe of bob")]).await;
    let q = |p| SearchQuery {
        query: "recipe",
        profile: p,
        limit: 10,
        ..SearchQuery::default()
    };
    assert_eq!(
        f.search(q(Some("alice"))).await,
        std::slice::from_ref(&mine.0)
    );
    assert_eq!(
        f.search(q(Some("bob"))).await,
        std::slice::from_ref(&theirs.0)
    );
    assert!(f.search(q(Some("carol"))).await.is_empty());
    let mut all = f.search(q(None)).await;
    all.sort();
    let mut want = vec![mine.0, theirs.0];
    want.sort();
    assert_eq!(all, want, "`None` is the REST route's wide search");
}

#[tokio::test]
async fn hidden_sessions_hidden_messages_and_non_chat_roles_never_match() {
    let f = fx().await;
    let hidden = f
        .chat("default", &[(Role::User, "findme in a hidden session")])
        .await;
    f.sql("UPDATE sessions SET hidden = 1 WHERE id = ?1", &[&hidden.0]);
    let s = f.chat("default", &[(Role::User, "visible findme")]).await;
    let mut summary = msg(Role::User, "findme inside a compression summary");
    summary.display_kind = Some("hidden".into());
    f.store.append_message(&s, summary).await.unwrap();
    f.store
        .append_message(&s, msg(Role::Tool, "findme in a tool output"))
        .await
        .unwrap();
    f.store
        .append_message(&s, msg(Role::System, "findme in a system prompt"))
        .await
        .unwrap();
    let page = f
        .store
        .search_messages(SearchQuery {
            query: "findme",
            profile: Some("default"),
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].session_id, s.0);
    assert_eq!(page.hits[0].snippet, "visible >>>findme<<<");
    // Asking for the tool role does not widen anything.
    let roles = vec!["tool".to_string(), "system".to_string()];
    let none = f
        .store
        .search_messages(SearchQuery {
            query: "findme",
            profile: Some("default"),
            roles: &roles,
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert!(none.hits.is_empty());
}

#[tokio::test]
async fn the_role_filter_keeps_user_or_assistant_messages() {
    let f = fx().await;
    let a = f
        .chat(
            "default",
            &[
                (Role::User, "pelican question"),
                (Role::Assistant, "heron answer"),
            ],
        )
        .await;
    let only = |roles: &[&str], q: &str| {
        let roles: Vec<String> = roles.iter().map(|r| (*r).to_owned()).collect();
        let q = q.to_owned();
        let store = f.store.clone();
        async move {
            store
                .search_messages(SearchQuery {
                    query: &q,
                    profile: Some("default"),
                    roles: &roles,
                    limit: 5,
                    ..SearchQuery::default()
                })
                .await
                .unwrap()
                .hits
        }
    };
    assert_eq!(only(&["user"], "pelican").await.len(), 1);
    assert!(only(&["assistant"], "pelican").await.is_empty());
    let h = only(&["assistant"], "heron").await;
    assert_eq!(
        (h[0].session_id.as_str(), h[0].role.as_str()),
        (a.0.as_str(), "assistant")
    );
    assert_eq!(only(&[], "heron").await.len(), 1);
}

#[tokio::test]
async fn sources_can_be_excluded_or_selected() {
    // Upstream `test_search_messages_excludes_tool_source`.
    let f = fx().await;
    let desk = f.chat("default", &[(Role::User, "topic zebra")]).await;
    let cron = f.chat("default", &[(Role::User, "topic zebra")]).await;
    f.sql(
        "UPDATE sessions SET source = 'cron' WHERE id = ?1",
        &[&cron.0],
    );
    let excl = vec!["cron".to_string()];
    let only = vec!["cron".to_string()];
    let a = f
        .search(SearchQuery {
            query: "zebra",
            profile: Some("default"),
            exclude_sources: &excl,
            limit: 5,
            ..SearchQuery::default()
        })
        .await;
    assert_eq!(a, std::slice::from_ref(&desk.0));
    let b = f
        .search(SearchQuery {
            query: "zebra",
            profile: Some("default"),
            only_sources: &only,
            limit: 5,
            ..SearchQuery::default()
        })
        .await;
    assert_eq!(b, [cron.0]);
}

#[tokio::test]
async fn the_session_start_window_is_applied_in_sql() {
    // Upstream `TestDiscoveryTemporalNarrowing`.
    let f = fx().await;
    let old = f.chat("default", &[(Role::User, "window topic")]).await;
    let mid = f.chat("default", &[(Role::User, "window topic")]).await;
    let new = f.chat("default", &[(Role::User, "window topic")]).await;
    for (id, t) in [(&old, 1_000i64), (&mid, 2_000), (&new, 3_000)] {
        f.sql(
            "UPDATE sessions SET created_at = ?2 WHERE id = ?1",
            &[&id.0, &t],
        );
    }
    let win = |a: Option<i64>, b: Option<i64>| SearchQuery {
        query: "window",
        profile: Some("default"),
        started_after: a,
        started_before: b,
        limit: 10,
        ..SearchQuery::default()
    };
    let mut got = f.search(win(Some(2_000), None)).await;
    got.sort();
    let mut want = vec![mid.0.clone(), new.0.clone()];
    want.sort();
    assert_eq!(got, want, "`after` is inclusive");
    assert_eq!(
        f.search(win(None, Some(2_000))).await,
        std::slice::from_ref(&old.0),
        "`before` is exclusive"
    );
    assert_eq!(f.search(win(Some(1_500), Some(2_500))).await, [mid.0]);
    assert!(f.search(win(Some(5_000), Some(1_000))).await.is_empty());
}

#[tokio::test]
async fn sort_oldest_or_newest() {
    // Upstream `TestDiscoverySort`.
    let f = fx().await;
    let a = f.chat("default", &[(Role::User, "ordering topic")]).await;
    let b = f.chat("default", &[(Role::User, "ordering topic")]).await;
    f.sql(
        "UPDATE sessions SET created_at = 100, updated_at = 100 WHERE id = ?1",
        &[&a.0],
    );
    f.sql(
        "UPDATE sessions SET created_at = 200, updated_at = 200 WHERE id = ?1",
        &[&b.0],
    );
    let sorted = |oldest| SearchQuery {
        query: "ordering",
        profile: Some("default"),
        oldest_first: oldest,
        limit: 5,
        ..SearchQuery::default()
    };
    assert_eq!(f.search(sorted(false)).await, [b.0.clone(), a.0.clone()]);
    assert_eq!(f.search(sorted(true)).await, [a.0, b.0]);
}

#[tokio::test]
async fn excluded_sessions_are_left_out() {
    // Upstream `TestDiscoverySessionExclusion`.
    let f = fx().await;
    let a = f.chat("default", &[(Role::User, "dup topic")]).await;
    let b = f.chat("default", &[(Role::User, "dup topic")]).await;
    let skip = vec![a.0.clone()];
    let got = f
        .search(SearchQuery {
            query: "dup",
            profile: Some("default"),
            exclude_sessions: &skip,
            limit: 5,
            ..SearchQuery::default()
        })
        .await;
    assert_eq!(got, [b.0]);
}

#[tokio::test]
async fn one_hit_per_conversation_with_its_latest_matching_message() {
    let f = fx().await;
    let a = f
        .chat(
            "default",
            &[
                (Role::User, "first mention of kiwi"),
                (Role::Assistant, "unrelated"),
                (Role::User, "second mention of kiwi"),
            ],
        )
        .await;
    let page = f
        .store
        .search_messages(SearchQuery {
            query: "kiwi",
            profile: Some("default"),
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.hits.len(), 1);
    assert_eq!(page.hits[0].session_id, a.0);
    assert!(
        page.hits[0].snippet.contains("second"),
        "{:?}",
        page.hits[0].snippet
    );
    let old = f
        .store
        .search_messages(SearchQuery {
            query: "kiwi",
            profile: Some("default"),
            oldest_first: true,
            limit: 10,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert!(
        old.hits[0].snippet.contains("first"),
        "{:?}",
        old.hits[0].snippet
    );
}

#[tokio::test]
async fn cjk_and_mixed_queries_match_as_substrings() {
    // Upstream `TestCJKSearchFallback`.
    let f = fx().await;
    let id = f
        .chat("default", &[(Role::User, "我们讨论了 deployment 的问题")])
        .await;
    assert_eq!(f.find("问题").await, std::slice::from_ref(&id.0));
    assert_eq!(f.find("deployment 问题").await, [id.0]);
    assert!(f.find("部署").await.is_empty());
}

#[tokio::test]
async fn a_compressed_conversation_does_not_match_through_its_summary() {
    // Upstream `TestCompactionSummaryFiltering` : le résumé caché ne compte pas comme un message.
    let f = fx().await;
    let id = f
        .chat(
            "default",
            &[
                (Role::User, "one"),
                (Role::Assistant, "two"),
                (Role::User, "three"),
                (Role::Assistant, "four"),
            ],
        )
        .await;
    f.store
        .compact_messages(&id, 1, "SUMMARYWORD of the earlier turns".into())
        .await
        .unwrap();
    assert!(f.find("summaryword").await.is_empty());
    assert_eq!(f.find("three").await, [id.0]);
}

#[tokio::test]
async fn a_conversation_is_also_found_by_its_title() {
    let f = fx().await;
    let a = f
        .chat("default", &[(Role::User, "just some words about nothing")])
        .await;
    let b = f.chat("default", &[(Role::User, "deploy notes")]).await;
    f.sql(
        "UPDATE sessions SET title = ?1 WHERE id = ?2",
        &[&"Quarterly Budget Review", &a.0],
    );
    // A word of the title finds the conversation although no message holds it.
    assert_eq!(f.find("budget").await, std::slice::from_ref(&a.0));
    // Every word must be somewhere (message or title): one in the title, one in a message.
    assert_eq!(f.find("budget words").await, std::slice::from_ref(&a.0));
    assert!(f.find("budget deploy").await.is_empty());
    // Messages still match as before.
    assert_eq!(f.find("deploy").await, std::slice::from_ref(&b.0));
}

#[tokio::test]
async fn or_not_and_prefix_work_like_upstream() {
    use neo_store::{search_expr, Clause};
    let f = fx().await;
    let a = f
        .chat("default", &[(Role::User, "deploy the staging cluster")])
        .await;
    let b = f
        .chat("default", &[(Role::User, "deploy the production cluster")])
        .await;
    let c = f
        .chat("default", &[(Role::User, "rollback of the release")])
        .await;
    let ids = |v: Vec<String>| {
        let mut v = v;
        v.sort();
        v
    };
    let mut ab = vec![a.0.clone(), b.0.clone()];
    ab.sort();
    // NOT excludes; OR makes an alternative; `deploy*` is a prefix (substring) match.
    assert_eq!(
        f.find("deploy NOT production").await,
        std::slice::from_ref(&a.0)
    );
    assert_eq!(ids(f.find("staging OR production").await), ab);
    assert_eq!(ids(f.find("deploy*").await), ab);
    let mut all = vec![a.0.clone(), b.0.clone(), c.0.clone()];
    all.sort();
    assert_eq!(
        ids(f.find("staging OR rollback OR production").await).len(),
        3
    );
    assert_eq!(ids(f.find("cluster OR rollback").await), all);
    // A query of only NOT terms searches nothing; lowercase `or` / `not` stay words.
    assert!(f.find("NOT production").await.is_empty());
    assert!(f.find("deploy not production").await.is_empty());
    assert_eq!(
        search_expr("a OR b NOT c \"d e\""),
        [
            Clause {
                alts: vec!["a".into(), "b".into()],
                negated: false
            },
            Clause {
                alts: vec!["c".into()],
                negated: true
            },
            Clause {
                alts: vec!["d e".into()],
                negated: false
            },
        ]
    );
}

#[tokio::test]
async fn the_trigram_index_keeps_finding_a_term_inside_a_word_and_follows_edits() {
    // `messages_fts` narrows the scan; the answer is the one of the plain substring search.
    let f = fx().await;
    let a = f
        .chat("default", &[(Role::User, "the refrigerator hums")])
        .await;
    assert_eq!(
        f.find("frigera").await,
        std::slice::from_ref(&a.0),
        "inside a word"
    );
    assert_eq!(
        f.find("REFRIG").await,
        std::slice::from_ref(&a.0),
        "case-insensitive"
    );
    assert_eq!(
        f.find("fr").await,
        std::slice::from_ref(&a.0),
        "two characters: plain scan"
    );
    assert!(f.find("toaster").await.is_empty());
    assert!(f.find("refrigerator NOT hums").await.is_empty());
    assert_eq!(
        f.find("refrigerator OR toaster").await,
        std::slice::from_ref(&a.0)
    );
    // An edit and a deletion reach the index through the triggers.
    f.sql(
        "UPDATE messages SET content = 'the dishwasher hums' WHERE session_id = ?1",
        &[&a.0],
    );
    assert!(f.find("refrigerator").await.is_empty());
    assert_eq!(f.find("dishwasher").await, std::slice::from_ref(&a.0));
    f.sql("DELETE FROM messages WHERE session_id = ?1", &[&a.0]);
    assert!(f.find("dishwasher").await.is_empty());
}

#[tokio::test]
async fn a_snapshot_is_a_consistent_copy_and_the_report_is_clean() {
    // A SQLite snapshot and PRAGMA quick_check: nothing to check on PostgreSQL.
    if neo_store::testing_on_postgres() {
        return;
    }
    let f = fx().await;
    f.chat("default", &[(Role::User, "kept in the snapshot")])
        .await;
    assert!(f.store.integrity_report().await.unwrap().is_empty());
    let dest = f.dir.path().join("copy.db");
    f.store.snapshot_to(&dest).await.unwrap();
    assert!(
        f.store.snapshot_to(&dest).await.is_err(),
        "never overwrites"
    );
    let copy = Store::open(&dest).unwrap();
    let page = copy
        .search_messages(SearchQuery {
            query: "snapshot",
            limit: 5,
            ..SearchQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.hits.len(), 1);
}

#[tokio::test]
async fn messages_written_elsewhere_after_a_search_are_not_reported_as_a_corruption() {
    // The full-text index of SQLite: PostgreSQL checks its own.
    if neo_store::testing_on_postgres() {
        return;
    }
    let f = fx().await;
    f.chat("default", &[(Role::User, "the dishwasher leaks")])
        .await;
    // The search leaves this connection with the layout of the index as it is now.
    assert_eq!(f.find("dishwasher").await.len(), 1);
    // Another connection (the CLI next to the server) writes enough for the index to be laid out again.
    let other = Store::open(&f.dir.path().join("neo.db")).unwrap();
    let s = other
        .create_session_in_profile(new_session(), "default")
        .await
        .unwrap();
    for n in 0..80 {
        let text = (0..200)
            .map(|k| format!("word{} ", (n * 7919 + k * 104_729) % 1_000_003))
            .collect::<String>();
        other
            .append_message(&s.id, msg(Role::User, &text))
            .await
            .unwrap();
    }
    assert_eq!(
        f.store.integrity_report().await.unwrap(),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_compaction_archives_what_its_summary_replaces_and_the_archive_is_searchable() {
    let f = fx().await;
    let id = f
        .chat(
            "default",
            &[
                (Role::User, "first question about the flux capacitor"),
                (Role::Assistant, "the flux capacitor needs 1.21 gigawatts"),
                (Role::User, "second question"),
                (Role::Assistant, "second answer"),
            ],
        )
        .await;
    let rows = f.store.load_messages(&id).await.unwrap();
    let cutoff = rows[1].rank;
    let removed = f
        .store
        .compact_messages(&id, cutoff, "summary of the start".into())
        .await
        .unwrap();
    assert_eq!(removed, 2);
    // The live history no longer holds them; the archive does, oldest first, with their words.
    let live = f.store.load_messages(&id).await.unwrap();
    assert!(live.iter().all(|m| !m.content.contains("gigawatts")));
    let (all, total) = f.store.archived_messages(&id, None, 10, 0).await.unwrap();
    assert_eq!((all.len(), total), (2, 2));
    assert_eq!(all[0].role, "user");
    let (hit, total) = f
        .store
        .archived_messages(&id, Some("GIGAWATTS"), 10, 0)
        .await
        .unwrap();
    assert_eq!((hit.len(), total), (1, 1));
    assert!(hit[0].content.contains("1.21"));
    // A second compaction does not archive the hidden summary row itself again.
    let rows = f.store.load_messages(&id).await.unwrap();
    let last = rows.iter().map(|m| m.rank).max().unwrap();
    f.store
        .compact_messages(&id, last, "summary of all".into())
        .await
        .unwrap();
    let (_, total) = f.store.archived_messages(&id, None, 10, 0).await.unwrap();
    assert!(total >= 4, "{total}");
    // Another session's archive is not visible through this one.
    let other = f.chat("default", &[(Role::User, "x")]).await;
    assert_eq!(
        f.store
            .archived_messages(&other, None, 10, 0)
            .await
            .unwrap()
            .1,
        0
    );
}
