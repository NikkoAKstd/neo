//! `GET /api/analytics/usage` et `GET /api/analytics/models` (`?days=1..365&profile=`) : les jetons
//! et les sessions des `days` derniers jours, pour l'écran de statistiques de hermex. Formes de
//! `hermes_cli/web_routers/analytics.py` de hermes-agent ; rien n'a été essayé avec l'app réelle.
//!
//! Écarts assumés :
//! - Les jetons viennent de `session_usage` (un total par session) : un jour ou un modèle compte
//!   les sessions CRÉÉES ce jour-là / avec ce modèle, pas les appels faits ce jour-là, et une
//!   session qui change de modèle compte pour son modèle d'origine. Les jours sont en UTC.
//! - `estimated_cost` vaut 0 ; `actual_cost` est le coût facturé rapporté par le fournisseur (OpenRouter :
//!   `usage.cost`), 0 quand il n'en rapporte pas. Le dollar estimé par tarif est dans `/api/analytics/cost`. Les jetons de cache et de
//!   raisonnement ne sont pas relevés (0), pas plus que les appels d'outils.
//! - `totals.total_actual_cost` vient du registre du jour (`usage_ledger`), donc par jour d'APPEL et sessions
//!   supprimées comprises ; les coûts par jour et par modèle restent ceux des sessions.
//! - `provider` vient de `config.yaml` quand le modèle de la session est un modèle déclaré, vide
//!   sinon ; `capabilities` est vide ; `by_task`, `skills` et `tools` sont vides.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::Json;
use neo_store::config::Role;
use neo_store::{Spent, UsageGroup};
use serde_json::{json, Value};

use super::{session_profile, Params, RestError};
use crate::app::{now_secs, AppState};
use crate::routes_auth::authenticate;

const DAY_MS: i64 = 86_400_000;
const DEFAULT_DAYS: i64 = 30;

/// `days` (1..=365, 30 par défaut) et le profil demandé.
fn scope(app: &AppState, uri: &Uri) -> Result<(i64, i64, Option<String>), RestError> {
    let p = Params::parse(uri.query())?;
    let days = match p.get("days") {
        None => DEFAULT_DAYS,
        Some(d) => d
            .parse::<i64>()
            .ok()
            .filter(|d| (1..=365).contains(d))
            .ok_or_else(|| {
                RestError::Detail(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "days must be between 1 and 365".into(),
                )
            })?,
    };
    let profile = session_profile(app, p.get("profile"))?;
    let since_ms = now_secs() * 1000 - days * DAY_MS;
    Ok((days, since_ms, profile))
}

fn store_failure(_: neo_store::StoreError) -> RestError {
    RestError::internal()
}

/// Les champs de jetons communs à un jour et à un modèle.
fn tokens(g: &UsageGroup) -> Value {
    json!({
        "input_tokens": g.input,
        "output_tokens": g.output,
        "cache_read_tokens": g.cached,
        "reasoning_tokens": 0,
        "estimated_cost": 0.0,
        "actual_cost": g.cost_nusd as f64 / 1e9,
        "sessions": g.sessions,
        "api_calls": g.calls,
    })
}

fn totals(rows: &[UsageGroup]) -> Value {
    let sum = |f: fn(&UsageGroup) -> u64| rows.iter().map(f).sum::<u64>();
    json!({
        "total_input": sum(|g| g.input),
        "total_output": sum(|g| g.output),
        "total_cache_read": sum(|g| g.cached),
        "total_reasoning": 0,
        "total_estimated_cost": 0.0,
        "total_actual_cost": rows.iter().map(|g| g.cost_nusd).sum::<u64>() as f64 / 1e9,
        "total_sessions": sum(|g| g.sessions),
        "total_api_calls": sum(|g| g.calls),
    })
}

/// `(modèle, fournisseur)` d'un modèle de session : un modèle déclaré donne le sien.
fn model_identity(app: &AppState, session_model: &str) -> (String, String) {
    match app.models.config().effective_models().get(session_model) {
        Some(m) => (m.model.clone(), m.provider.clone()),
        None => (session_model.to_owned(), String::new()),
    }
}

/// `GET /api/analytics/usage`
pub(super) async fn usage(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    match usage_inner(&app, &uri).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn usage_inner(app: &AppState, uri: &Uri) -> Result<Value, RestError> {
    let (days, since, profile) = scope(app, uri)?;
    let by_day = app
        .store
        .usage_by_day(profile.as_deref(), since)
        .await
        .map_err(store_failure)?;
    let by_model = app
        .store
        .usage_by_model(profile.as_deref(), since)
        .await
        .map_err(store_failure)?;
    // Le coût facturé vient du registre : il garde les appels des sous-agents et des conversations supprimées,
    // que les sessions ne portent plus.
    let billed_nusd: u64 = app
        .store
        .ledger_range(profile.as_deref(), days as u32)
        .await
        .map_err(store_failure)?
        .iter()
        .map(|row| row.3.cost_nusd)
        .sum();
    let mut all = totals(&by_day);
    all["total_actual_cost"] = json!(billed_nusd as f64 / 1e9);
    let daily: Vec<Value> = by_day
        .iter()
        .map(|g| {
            let mut v = tokens(g);
            v["day"] = json!(g.key);
            v
        })
        .collect();
    let models: Vec<Value> = by_model
        .iter()
        .map(|g| {
            let mut v = tokens(g);
            v["model"] = json!(model_identity(app, &g.key).0);
            v
        })
        .collect();
    Ok(json!({
        "daily": daily,
        "by_model": models,
        "by_task": [],
        "totals": all,
        "period_days": days,
        "skills": [],
        "tools": [],
    }))
}

/// `GET /api/analytics/models`
pub(super) async fn models(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    match models_inner(&app, &uri).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn models_inner(app: &AppState, uri: &Uri) -> Result<Value, RestError> {
    let (days, since, profile) = scope(app, uri)?;
    let rows = app
        .store
        .usage_by_model(profile.as_deref(), since)
        .await
        .map_err(store_failure)?;
    // Deux alias d'un même modèle chez un même fournisseur forment une seule carte.
    let mut cards: Vec<(String, String, UsageGroup)> = Vec::new();
    for g in &rows {
        let (model, provider) = model_identity(app, &g.key);
        match cards
            .iter_mut()
            .find(|(m, p, _)| *m == model && *p == provider)
        {
            Some((_, _, acc)) => {
                acc.sessions += g.sessions;
                acc.input += g.input;
                acc.output += g.output;
                acc.calls += g.calls;
                acc.cached += g.cached;
                acc.last_used_ms = acc.last_used_ms.max(g.last_used_ms);
            }
            None => cards.push((model, provider, g.clone())),
        }
    }
    cards.sort_by(|a, b| (b.2.input + b.2.output).cmp(&(a.2.input + a.2.output)));
    let models: Vec<Value> = cards
        .iter()
        .map(|(model, provider, g)| {
            let mut v = tokens(g);
            v["model"] = json!(model);
            v["provider"] = json!(provider);
            v["tool_calls"] = json!(0);
            v["last_used_at"] = json!(g.last_used_ms / 1000);
            v["avg_tokens_per_session"] =
                json!((g.input + g.output) as f64 / g.sessions.max(1) as f64);
            v["capabilities"] = json!({});
            v
        })
        .collect();
    let mut t = totals(&rows);
    t["distinct_models"] = json!(cards.len());
    Ok(json!({ "models": models, "totals": t, "period_days": days }))
}

/// `GET /api/analytics/cost` (`?days=1..365&profile=`) : les dollars dépensés par jour, par modèle et
/// par profil, d'après le registre quotidien (agent principal et sous-agents) et les prix déclarés
/// (`price_input` / `price_output` de `config.yaml`, à défaut le prix indicatif de la table intégrée, par million de tokens). Un modèle sans prix compte ses tokens mais
/// pas de dollars et figure dans `unpriced`. Le registre n'existe que depuis son introduction : les
/// jours plus anciens n'y sont pas. `today.budget_usd` est le plafond du jour (`budget.daily_usd`,
/// surchargé par le profil quand un seul profil est demandé), `null` sans plafond.
pub(super) async fn cost(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    if let Err(e) = authenticate(&app, &headers).await {
        return e.into_response();
    }
    match cost_inner(&app, &uri).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn cost_inner(app: &AppState, uri: &Uri) -> Result<Value, RestError> {
    use std::collections::BTreeMap;
    let (days, _, profile) = scope(app, uri)?;
    let rows = app
        .store
        .ledger_range(profile.as_deref(), days as u32)
        .await
        .map_err(store_failure)?;
    let price = |m: &str| app.config.model_price(m);
    // Le coût facturé rapporté par le fournisseur prime sur l'estimation jetons × tarif.
    let usd = |m: &str, s: &Spent| neo_store::ledger_usd(price(m), s).unwrap_or(0.0);
    // (dollars, entrée, sortie) par jour, par modèle et par profil.
    let mut by_day: BTreeMap<String, (f64, u64, u64)> = BTreeMap::new();
    let mut by_model: BTreeMap<String, (f64, u64, u64)> = BTreeMap::new();
    let mut by_profile: BTreeMap<String, (f64, u64, u64)> = BTreeMap::new();
    let mut unpriced: BTreeMap<String, ()> = BTreeMap::new();
    for (day, prof, model, s) in &rows {
        let c = usd(model, s);
        if price(model).is_none() && s.cost_nusd == 0 {
            unpriced.insert(model.clone(), ());
        }
        for (map, key) in [
            (&mut by_day, day),
            (&mut by_model, model),
            (&mut by_profile, prof),
        ] {
            let e = map.entry(key.clone()).or_default();
            e.0 += c;
            e.1 += s.input;
            e.2 += s.output;
        }
    }
    let list = |m: &BTreeMap<String, (f64, u64, u64)>, name: &str| -> Vec<Value> {
        let mut v: Vec<_> = m.iter().collect();
        if name != "day" {
            v.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0).then(a.0.cmp(b.0)));
        }
        v.into_iter()
            .map(|(k, (c, i, o))| json!({ name: k, "usd": c, "input_tokens": i, "output_tokens": o }))
            .collect()
    };
    let today_usd: f64 = app
        .store
        .ledger_today(profile.as_deref())
        .await
        .map_err(store_failure)?
        .iter()
        .map(|(m, s)| usd(m, s))
        .sum();
    let b = &app.config.budget;
    let budget = match profile.as_deref().and_then(|p| b.profiles.get(p)) {
        Some(over) => over.over(&b.limits).daily_usd,
        None => b.limits.daily_usd,
    };
    let total: f64 = by_day.values().map(|e| e.0).sum();
    // Routage automatique (`routing.auto`) : ce que chaque palier, et le routeur lui-même, ont coûté.
    let by_tier: Vec<Value> = app
        .store
        .routing_range(profile.as_deref(), days as u32)
        .await
        .map_err(store_failure)?
        .into_iter()
        .map(|(tier, model, s, calls)| {
            json!({
                "tier": tier,
                "model": model,
                "usd": usd(&model, &s),
                "input_tokens": s.input,
                "output_tokens": s.output,
                "calls": calls,
            })
        })
        .collect();
    Ok(json!({
        "period_days": days,
        "total_usd": total,
        "by_tier": by_tier,
        "daily": list(&by_day, "day"),
        "by_model": list(&by_model, "model"),
        "by_profile": list(&by_profile, "profile"),
        "unpriced": unpriced.keys().collect::<Vec<_>>(),
        "today": { "usd": today_usd, "budget_usd": budget },
    }))
}

/// `GET /api/analytics/month` (`?month=AAAA-MM&profile=`, le mois en cours par défaut) : le bilan d'un mois
/// ([`crate::month_report`]).
pub(super) async fn month(State(app): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let who = match authenticate(&app, &headers).await {
        Ok(who) => who,
        Err(e) => return e.into_response(),
    };
    match month_inner(&app, &who.login, &uri).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn month_inner(app: &AppState, login: &str, uri: &Uri) -> Result<Value, RestError> {
    use crate::month_report::{parse_month, report};
    let p = Params::parse(uri.query())?;
    let today = chrono::Utc::now().date_naive();
    let asked = match p.get("month") {
        Some(m) => m.to_owned(),
        None => today.format("%Y-%m").to_string(),
    };
    let first = parse_month(&asked)
        .filter(|f| *f <= today)
        .ok_or_else(|| RestError::bad_request("month must be YYYY-MM, and not in the future"))?;
    let profile = session_profile(app, p.get("profile"))?;
    let role = app.governance.role(login).await;
    let owner = app.governance.hidden_owner_filter(login, role).await;
    let r = report(
        &app.store,
        &app.models.config(),
        &app.secrets.home,
        first,
        today,
        profile.as_deref(),
        owner.as_deref(),
    )
    .await
    .map_err(store_failure)?;
    let mut out = json!(r);
    // Who spent what is for the administrators of a company; the ledger of people is not split by agent.
    if app.governance.enterprise() && role == Role::Admin && profile.is_none() {
        let (people, groups) = app
            .governance
            .month_spend(first)
            .await
            .map_err(store_failure)?;
        out["by_person"] = json!(people);
        out["by_group"] = json!(groups);
    }
    Ok(out)
}
