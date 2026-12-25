//! `insights.get`, `GET /api/analytics/{usage,models}` et `llm.oneshot` : l'écran de statistiques
//! et les appels « une seule fois » de hermex.
#![cfg(unix)]

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use neo_store::SessionId;
use serde_json::{json, Value};
use support::*;
use tower::ServiceExt;

async fn get(srv: &Srv, uri: &str, token: bool) -> (StatusCode, Value) {
    let mut req = Request::builder().method("GET").uri(uri);
    if token {
        let t = srv
            .state
            .auth
            .tokens
            .issue(LOGIN, now())
            .await
            .unwrap()
            .access;
        req = req.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let resp = router(srv.state.clone())
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn code(r: &Value) -> i64 {
    r["error"]["code"]
        .as_i64()
        .unwrap_or_else(|| panic!("no error in {r}"))
}

/// A session with `(input, output)` tokens recorded and `msgs` messages.
async fn used(srv: &Srv, c: &mut Client, usage: (u64, u64)) -> String {
    let (_rt, stored) = create(c).await;
    srv.state
        .store
        .record_session_usage(&SessionId(stored.clone()), usage.0, usage.1, 0, 0)
        .await
        .unwrap();
    stored
}

#[tokio::test]
async fn insights_counts_the_sessions_and_messages_of_the_period() {
    let srv = start(vec![("hi", vec![text("hello")])]).await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "insights.get",
        json!({"days": 7, "profile": "default"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"days": 7, "sessions": 0, "messages": 0}),
        "{r}"
    );

    let (rt, _) = create(&mut c).await;
    send(
        &mut c,
        2,
        "prompt.submit",
        json!({"session_id": rt, "text": "hi"}),
    )
    .await;
    let _ = read_until(&mut c, is_idle).await;
    let r = call(
        &mut c,
        3,
        "insights.get",
        json!({"days": 7, "profile": "default"}),
    )
    .await;
    assert_eq!(
        r["result"],
        json!({"days": 7, "sessions": 1, "messages": 2}),
        "{r}"
    );
    // Defaults to 30 days; bad days or an unknown profile are refused.
    let r = call(&mut c, 4, "insights.get", json!({})).await;
    assert_eq!(r["result"]["days"], 30, "{r}");
    for bad in [
        json!({"days": 0}),
        json!({"days": 366}),
        json!({"days": "x"}),
        json!({"profile": "nobody"}),
    ] {
        let r = call(&mut c, 5, "insights.get", bad.clone()).await;
        assert_eq!(code(&r), -32602, "{bad}: {r}");
    }
}

#[tokio::test]
async fn usage_analytics_group_tokens_by_day_and_model() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let _ = used(&srv, &mut c, (100, 10)).await;
    let _ = used(&srv, &mut c, (50, 5)).await;

    let (st, v) = get(&srv, "/api/analytics/usage?days=7&profile=default", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["period_days"], 7);
    assert_eq!(v["totals"]["total_input"], 150);
    assert_eq!(v["totals"]["total_output"], 15);
    assert_eq!(v["totals"]["total_sessions"], 2);
    assert_eq!(v["totals"]["total_api_calls"], 2);
    assert_eq!(v["totals"]["total_estimated_cost"], 0.0);
    let daily = v["daily"].as_array().unwrap();
    assert_eq!(daily.len(), 1, "{v}");
    assert_eq!(daily[0]["input_tokens"], 150);
    assert_eq!(daily[0]["sessions"], 2);
    assert_eq!(daily[0]["day"].as_str().unwrap().len(), 10);
    assert_eq!(v["by_model"][0]["model"], "fake-model");
    assert_eq!(v["by_model"][0]["output_tokens"], 15);
    for key in ["by_task", "skills", "tools"] {
        assert_eq!(v[key], json!([]), "{key}");
    }
}

#[tokio::test]
async fn the_billed_cost_is_the_ledgers_not_only_the_sessions_still_there() {
    let srv = start(vec![]).await;
    // A sub-agent's call, or one of a conversation since deleted: in the ledger, in no session.
    srv.state
        .store
        .ledger_add(
            "default",
            "fake-model",
            neo_store::Spent::new(10, 1, 2_500_000_000),
        )
        .await
        .unwrap();
    let (st, v) = get(&srv, "/api/analytics/usage?days=7&profile=default", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["totals"]["total_actual_cost"], 2.5, "{v}");
}

#[tokio::test]
async fn model_analytics_give_one_card_per_model() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let _ = used(&srv, &mut c, (100, 10)).await;
    let _ = used(&srv, &mut c, (50, 5)).await;
    let (st, v) = get(&srv, "/api/analytics/models?days=30", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let models = v["models"].as_array().unwrap();
    assert_eq!(models.len(), 1, "{v}");
    let m = &models[0];
    assert_eq!(m["model"], "fake-model");
    assert_eq!(m["provider"], "");
    assert_eq!(
        (m["input_tokens"].as_u64(), m["output_tokens"].as_u64()),
        (Some(150), Some(15))
    );
    assert_eq!(
        (m["sessions"].as_u64(), m["api_calls"].as_u64()),
        (Some(2), Some(2))
    );
    assert_eq!(m["avg_tokens_per_session"], 82.5);
    for key in ["cache_read_tokens", "reasoning_tokens", "tool_calls"] {
        assert_eq!(m[key], 0, "{key}");
    }
    assert!(m["last_used_at"].as_i64().unwrap() > 1_600_000_000);
    assert_eq!(m["capabilities"], json!({}));
    assert_eq!(v["totals"]["distinct_models"], 1);
    assert_eq!(v["period_days"], 30);
}

#[tokio::test]
async fn analytics_refuse_bad_periods_unknown_profiles_and_anonymous_callers() {
    let srv = start(vec![]).await;
    for route in ["usage", "models"] {
        for days in ["0", "366", "x"] {
            let (st, _) = get(&srv, &format!("/api/analytics/{route}?days={days}"), true).await;
            assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY, "{route} days={days}");
        }
        let (st, _) = get(
            &srv,
            &format!("/api/analytics/{route}?profile=nobody"),
            true,
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND, "{route}");
        let (st, _) = get(&srv, &format!("/api/analytics/{route}"), false).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "{route}");
        // No `days`: 30.
        let (st, v) = get(&srv, &format!("/api/analytics/{route}"), true).await;
        assert_eq!((st, v["period_days"].clone()), (StatusCode::OK, json!(30)));
    }
}

#[tokio::test]
async fn oneshot_writes_a_commit_message_from_the_template() {
    let srv = start(vec![
        ("Diff to describe", vec![text("```\nfeat(api): add x\n```")]),
        ("ls -la", vec![text("It lists files.")]),
    ])
    .await;
    let mut c = connect(&srv).await;
    let r = call(
        &mut c,
        1,
        "llm.oneshot",
        json!({"template": "commit_message", "profile": "default", "temperature": 0.8,
               "variables": {"diff": "+let x = 1;", "recent_commits": "fix: y", "avoid": "chore: z"}}),
    )
    .await;
    // The wrapping fence is dropped.
    assert_eq!(r["result"], json!({"text": "feat(api): add x"}), "{r}");
    let req = srv.fake.requests().pop().unwrap();
    let msgs = req["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], "system");
    assert!(msgs[0]["content"]
        .as_str()
        .unwrap()
        .starts_with("You write git commit messages."));
    let user = msgs[1]["content"].as_str().unwrap();
    assert!(
        user.contains("+let x = 1;") && user.contains("fix: y") && user.contains("chore: z"),
        "{user}"
    );
    // No tools, no session: nothing was stored.
    assert!(req.get("tools").is_none() || req["tools"].is_null());
    let (_rt, stored) = create(&mut c).await;
    assert!(srv
        .state
        .store
        .load_messages(&SessionId(stored))
        .await
        .unwrap()
        .is_empty());

    // Plain instructions and input, on a session's model.
    let (rt, _) = create(&mut c).await;
    let r = call(
        &mut c,
        2,
        "llm.oneshot",
        json!({"instructions": "Explain this command.", "input": "ls -la", "session_id": rt, "max_tokens": 160}),
    )
    .await;
    assert_eq!(r["result"], json!({"text": "It lists files."}), "{r}");
}

#[tokio::test]
async fn oneshot_refuses_what_it_cannot_ask() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let r = call(&mut c, 1, "llm.oneshot", json!({})).await;
    assert_eq!(code(&r), 4030, "{r}");
    let r = call(
        &mut c,
        2,
        "llm.oneshot",
        json!({"instructions": "  ", "input": ""}),
    )
    .await;
    assert_eq!(code(&r), 4030, "{r}");
    let r = call(&mut c, 3, "llm.oneshot", json!({"template": "nope"})).await;
    assert_eq!(code(&r), 4031, "{r}");
    let big = "x".repeat(300 * 1024);
    let r = call(&mut c, 4, "llm.oneshot", json!({"input": big})).await;
    assert_eq!(code(&r), 4032, "{r}");
    let r = call(
        &mut c,
        5,
        "llm.oneshot",
        json!({"input": "hi", "profile": "nobody"}),
    )
    .await;
    assert_eq!(code(&r), -32602, "{r}");
    let r = call(
        &mut c,
        6,
        "llm.oneshot",
        json!({"input": "hi", "session_id": "nope"}),
    )
    .await;
    assert_eq!(code(&r), 4001, "{r}");
    // The model has nothing scripted for it: a fixed failure, no detail leaked.
    let r = call(
        &mut c,
        7,
        "llm.oneshot",
        json!({"input": "unscripted question"}),
    )
    .await;
    assert_eq!(code(&r), 5030, "{r}");
    assert_eq!(r["error"]["message"], "one-shot generation failed");
}

#[tokio::test]
async fn cost_analytics_price_the_ledger_per_day_model_and_profile() {
    let srv = start_with(vec![], |cfg| {
        cfg.budget.limits.daily_usd = Some(5.0);
    })
    .await;
    let mut c = connect(&srv).await;
    let _ = used(&srv, &mut c, (1_000_000, 500_000)).await;
    // A model with no declared price counts tokens, not dollars, and is named.
    let (st, v) = get(&srv, "/api/analytics/cost?days=7", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["total_usd"], 0.0, "{v}");
    assert_eq!(v["unpriced"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["by_profile"][0]["input_tokens"], 1_000_000, "{v}");
    assert_eq!(v["today"]["budget_usd"], 5.0, "{v}");

    // Priced: 1 M in at $2 + 0.5 M out at $4 = $4.
    let model = v["by_model"][0]["model"].as_str().unwrap().to_owned();
    let srv = start_with(vec![], |cfg| {
        cfg.models.insert(
            model.clone(),
            neo_store::config::ModelEntry {
                provider: "default".into(),
                model: "x".into(),
                price_input: Some(2.0),
                price_output: Some(4.0),
                ..Default::default()
            },
        );
    })
    .await;
    let mut c = connect(&srv).await;
    let _ = used(&srv, &mut c, (1_000_000, 500_000)).await;
    let (_, v) = get(&srv, "/api/analytics/cost?days=7&profile=default", true).await;
    assert_eq!(v["total_usd"], 4.0, "{v}");
    assert_eq!(v["today"]["usd"], 4.0, "{v}");
    assert_eq!(v["today"]["budget_usd"], Value::Null, "{v}");
    assert_eq!(v["daily"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["by_model"][0]["usd"], 4.0, "{v}");
    assert!(v["unpriced"].as_array().unwrap().is_empty(), "{v}");
    // The same dollars in the report of the month, with the conversation they come from.
    let (st, v) = get(&srv, "/api/analytics/month", true).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["total_usd"], 4.0, "{v}");
    assert_eq!(v["partial"], true, "{v}");
    assert_eq!(v["by_model"][0]["usd"], 4.0, "{v}");
    assert_eq!(v["conversations"][0]["usd"], 4.0, "{v}");
    for bad in ["2026-13", "2999-01", "x"] {
        let (st, _) = get(&srv, &format!("/api/analytics/month?month={bad}"), true).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
    }
    let (st, _) = get(&srv, "/api/analytics/month", false).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = get(&srv, "/api/analytics/cost?days=0", true).await;
    assert_eq!(st, StatusCode::UNPROCESSABLE_ENTITY);
    let (st, _) = get(&srv, "/api/analytics/cost", false).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn cost_analytics_fall_back_on_the_built_in_price_table() {
    // `default` points at a model the built-in table knows, with no price in the config.
    let srv = start_with(vec![], |cfg| {
        cfg.models.insert(
            "fake-model".into(),
            neo_store::config::ModelEntry {
                provider: "default".into(),
                model: "gpt-5-mini".into(),
                ..Default::default()
            },
        );
    })
    .await;
    let mut c = connect(&srv).await;
    let _ = used(&srv, &mut c, (1_000_000, 1_000_000)).await;
    let (_, v) = get(&srv, "/api/analytics/cost?days=7", true).await;
    assert!(v["total_usd"].as_f64().unwrap() > 0.0, "{v}");
    assert!(v["unpriced"].as_array().unwrap().is_empty(), "{v}");
}

#[tokio::test]
async fn a_session_row_carries_its_tokens_and_the_cost_billed_by_the_provider() {
    let srv = start(vec![]).await;
    let mut c = connect(&srv).await;
    let (_rt, stored) = create(&mut c).await;
    // Sans coût rapporté : les jetons y sont, le coût reste inconnu.
    srv.state
        .store
        .record_session_usage(&SessionId(stored.clone()), 1000, 20, 0, 0)
        .await
        .unwrap();
    let (st, row) = get(&srv, &format!("/api/sessions/{stored}"), true).await;
    assert_eq!(st, StatusCode::OK, "{row}");
    assert_eq!(row["input_tokens"], 1000, "{row}");
    assert_eq!(row["actual_cost_usd"], Value::Null, "{row}");
    assert_eq!(row["cost_status"], "unknown", "{row}");
    // Avec le coût facturé (nano-dollars) : il est cumulé et exposé en dollars.
    srv.state
        .store
        .record_session_usage(&SessionId(stored.clone()), 500, 10, 54_150, 0)
        .await
        .unwrap();
    let (_, row) = get(&srv, &format!("/api/sessions/{stored}"), true).await;
    assert_eq!(row["input_tokens"], 1500, "{row}");
    assert_eq!(row["api_call_count"], 2, "{row}");
    assert_eq!(row["actual_cost_usd"], 0.00005415, "{row}");
    assert_eq!(row["cost_status"], "actual", "{row}");
}
