//! `GET /api/provider/balance` : une ligne par provider, jamais de clé ; un provider qui ne publie pas son
//! solde le dit ; l'accès est réservé aux sessions authentifiées.

mod support;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use neo_server::router;
use serde_json::Value;
use support::*;
use tower::ServiceExt;

async fn get(srv: &Srv, token: Option<&str>) -> (StatusCode, Value) {
    let mut b = Request::builder().uri("/api/provider/balance");
    if let Some(t) = token {
        b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
    }
    let resp = router(srv.state.clone())
        .oneshot(b.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn every_provider_gets_a_row_and_no_key_leaves_the_server() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".env"), "SECRET_KEY_VALUE=sk-very-secret\n").unwrap();
    std::fs::write(
        dir.path().join("config.yaml"),
        "providers:\n  openai:\n    kind: openai-compatible\n    base_url: https://api.openai.com/v1\n    api_key_env: SECRET_KEY_VALUE\n  claude:\n    kind: engine-claude-code\n    command: claude\n",
    )
    .unwrap();
    let srv = start_in(dir, vec![], |_| {}).await;
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let (st, v) = get(&srv, Some(&token)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let rows = v["providers"].as_array().unwrap();
    let row = |n: &str| {
        rows.iter()
            .find(|r| r["name"] == n)
            .unwrap_or_else(|| panic!("{n} missing in {v}"))
    };
    assert_eq!(row("openai")["status"], "unsupported");
    assert_eq!(row("claude")["status"], "na");
    assert_eq!(row("openai")["spent_today_usd"], 0.0);
    assert_eq!(v["days"], 30);
    assert!(
        !v.to_string().contains("sk-very-secret"),
        "no key in the answer"
    );
}

#[tokio::test]
async fn an_anonymous_call_is_refused() {
    let srv = start_in(tempfile::tempdir().unwrap(), vec![], |_| {}).await;
    let (st, _) = get(&srv, None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

/// `default` (tiré de `llm:`) et un provider déclaré avec la même adresse et la même clé sont un seul
/// compte : une ligne, les dépenses additionnées. Une autre clé reste un autre compte.
#[tokio::test]
async fn providers_sharing_an_address_and_a_key_are_one_row() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(".env"),
        "SHARED=sk-shared\nOTHER=sk-other\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("config.yaml"),
        "llm:\n  base_url: https://api.openai.com/v1\n  api_key_env: SHARED\nproviders:\n  openai:\n    kind: openai-compatible\n    base_url: https://api.openai.com/v1/\n    api_key_env: SHARED\n  second:\n    kind: openai-compatible\n    base_url: https://api.openai.com/v1\n    api_key_env: OTHER\nmodels:\n  mine:\n    provider: openai\n    model: gpt\n",
    )
    .unwrap();
    let srv = start_in(dir, vec![], |_| {}).await;
    for (model, nusd) in [("default", 2_000_000_000), ("mine", 1_000_000_000)] {
        srv.state
            .store
            .ledger_add("default", model, neo_store::Spent::new(1, 1, nusd))
            .await
            .unwrap();
    }
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let (st, v) = get(&srv, Some(&token)).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let rows = v["providers"].as_array().unwrap();
    let names: Vec<&str> = rows.iter().filter_map(|r| r["name"].as_str()).collect();
    assert_eq!(names, ["openai", "second"], "{v}");
    assert_eq!(rows[0]["aliases"], serde_json::json!(["default"]));
    assert_eq!(rows[0]["spent_today_usd"], 3.0);
    assert_eq!(rows[0]["spent_30d_usd"], 3.0);
    assert_eq!(rows[1]["aliases"], serde_json::json!([]));
}

/// Ce que le fournisseur n'a pas facturé est chiffré au tarif, et dit comme tel.
#[tokio::test]
async fn the_estimated_part_of_the_spend_is_told_apart() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.yaml"),
        "llm:\n  base_url: https://api.openai.com/v1\nproviders:\n  openai:\n    kind: openai-compatible\n    base_url: https://api.openai.com/v1\nmodels:\n  mine:\n    provider: openai\n    model: gpt\n    price_input: 3.0\n    price_output: 0.0\n  billed:\n    provider: openai\n    model: gpt-b\n",
    )
    .unwrap();
    let srv = start_in(dir, vec![], |_| {}).await;
    for (model, input, nusd) in [("mine", 1_000_000, 0), ("billed", 10, 2_000_000_000)] {
        srv.state
            .store
            .ledger_add("default", model, neo_store::Spent::new(input, 0, nusd))
            .await
            .unwrap();
    }
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let (_, v) = get(&srv, Some(&token)).await;
    let row = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "openai")
        .unwrap_or_else(|| panic!("{v}"));
    // 1 M tokens at 3 $ priced by us, 2 $ billed by the provider.
    assert_eq!(row["spent_30d_usd"], 5.0, "{v}");
    assert_eq!(row["estimated_30d_usd"], 3.0, "{v}");
    assert_eq!(row["estimated_today_usd"], 3.0, "{v}");
}

/// Une ligne du registre sous l'identifiant brut d'un modèle déclaré compte pour son provider.
#[tokio::test]
async fn spend_recorded_under_the_model_id_counts_for_its_provider() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.yaml"),
        "llm:\n  base_url: https://api.openai.com/v1\nproviders:\n  openai:\n    kind: openai-compatible\n    base_url: https://api.openai.com/v1\nmodels:\n  mine:\n    provider: openai\n    model: org/gpt\n",
    )
    .unwrap();
    let srv = start_in(dir, vec![], |_| {}).await;
    srv.state
        .store
        .ledger_add(
            "default",
            "org/gpt",
            neo_store::Spent::new(1, 1, 2_000_000_000),
        )
        .await
        .unwrap();
    let token = srv
        .state
        .auth
        .tokens
        .issue(LOGIN, now())
        .await
        .unwrap()
        .access;
    let (_, v) = get(&srv, Some(&token)).await;
    let row = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "openai")
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(row["spent_30d_usd"], 2.0, "{v}");
}
