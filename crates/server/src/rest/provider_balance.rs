//! `GET /api/provider/balance` : ce qu'il reste chez chaque provider, et ce que neo y a dépensé.
//!
//! Trois providers publient le solde d'un compte à partir de la clé d'API : OpenRouter (`/credits`, `/key`),
//! DeepSeek (`/user/balance`) et Moonshot (`/users/me/balance`). Les autres (OpenAI, Anthropic, Groq…) ne
//! l'exposent pas : la ligne le dit, sans rien inventer. Dans tous les cas, la dépense locale vient du
//! registre (`usage_ledger`) : aujourd'hui et sur 30 jours, au coût facturé que le provider rapporte, sinon
//! au prix déclaré. La clé ne sort jamais d'ici : on ne renvoie que des montants.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use neo_store::config::{
    is_engine_kind, Config, ProviderEntry, LEGACY_NAME, PROVIDER_KIND_ANTHROPIC_VERTEX,
};
use serde_json::{json, Value};

use super::providers::load;
use super::settings::{authed, done};
use super::RestError;
use crate::app::AppState;

const TIMEOUT: Duration = Duration::from_secs(10);
const DAYS: u32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    OpenRouter,
    DeepSeek,
    Moonshot,
}

/// Le provider dont l'URL de base est celle de `base_url`, quand il publie un solde.
pub(crate) fn flavor(base_url: &str) -> Option<Flavor> {
    let host = host_of(base_url)?;
    if host == "openrouter.ai" || host.ends_with(".openrouter.ai") {
        Some(Flavor::OpenRouter)
    } else if host == "api.deepseek.com" {
        Some(Flavor::DeepSeek)
    } else if host == "api.moonshot.ai" || host == "api.moonshot.cn" {
        Some(Flavor::Moonshot)
    } else {
        None
    }
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// Un solde : monnaie, reste, et ce que l'on sait du total et de l'usage.
fn balance(
    currency: &str,
    remaining: f64,
    total: Option<f64>,
    used: Option<f64>,
    note: Option<&str>,
) -> Value {
    json!({"currency": currency, "remaining": remaining, "total": total, "used": used, "note": note})
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// `/credits` d'OpenRouter : `{"data": {"total_credits": 10, "total_usage": 3.2}}`.
pub(crate) fn parse_openrouter_credits(doc: &Value) -> Option<Value> {
    let d = doc.get("data")?;
    let total = num(d.get("total_credits")?)?;
    let used = num(d.get("total_usage")?)?;
    Some(balance(
        "USD",
        total - used,
        Some(total),
        Some(used),
        Some("crédits du compte"),
    ))
}

/// `/key` d'OpenRouter : la limite de cette clé, quand elle en a une.
pub(crate) fn parse_openrouter_key(doc: &Value) -> Option<Value> {
    let d = doc.get("data")?;
    let limit = num(d.get("limit")?)?;
    let left = num(d.get("limit_remaining")?)?;
    Some(balance(
        "USD",
        left,
        Some(limit),
        Some(limit - left),
        Some("limite de cette clé"),
    ))
}

/// `/user/balance` de DeepSeek : une entrée par monnaie, montants en chaînes.
pub(crate) fn parse_deepseek(doc: &Value) -> Vec<Value> {
    doc.get("balance_infos")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|i| {
                    let cur = i.get("currency")?.as_str()?;
                    let left = num(i.get("total_balance")?)?;
                    let granted = i.get("granted_balance").and_then(num).filter(|g| *g > 0.0);
                    Some(balance(
                        cur,
                        left,
                        None,
                        None,
                        granted
                            .map(|_| "dont crédit offert")
                            .or(Some("solde du compte")),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// `/users/me/balance` de Moonshot : `{"data": {"available_balance": 49.58, ...}}`.
pub(crate) fn parse_moonshot(doc: &Value, currency: &str) -> Option<Value> {
    let d = doc.get("data")?;
    let left = num(d.get("available_balance")?)?;
    Some(balance(
        currency,
        left,
        None,
        None,
        Some("solde disponible"),
    ))
}

async fn get_json(
    client: &reqwest::Client,
    url: &str,
    key: &str,
    extras: &neo_store::config::ProviderExtras,
) -> Result<Value, String> {
    let mut req = client
        .get(url)
        .query(&extras.query)
        .header("accept", "application/json")
        .bearer_auth(key);
    for (k, v) in &extras.headers {
        req = req.header(k, v);
    }
    let res = req.send().await.map_err(|e| {
        if e.is_timeout() {
            "le provider ne répond pas".to_owned()
        } else {
            "le provider est injoignable".to_owned()
        }
    })?;
    let status = res.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err("clé refusée ou sans droit de lire le solde".to_owned());
    }
    if !status.is_success() {
        return Err(format!("le provider répond {}", status.as_u16()));
    }
    let body = res
        .bytes()
        .await
        .map_err(|_| "réponse illisible".to_owned())?;
    if body.len() > 256 * 1024 {
        return Err("réponse trop grande".to_owned());
    }
    serde_json::from_slice::<Value>(&body).map_err(|_| "réponse illisible".to_owned())
}

/// Le(s) solde(s) d'un provider, ou la raison pour laquelle on n'en a pas.
async fn remote(
    cfg: &Config,
    home: &std::path::Path,
    name: &str,
    p: &ProviderEntry,
) -> Result<Vec<Value>, String> {
    let Some(fl) = flavor(&p.base_url) else {
        return Err("unsupported".to_owned());
    };
    let key = match cfg.provider_bearer(home, name).await {
        Ok(Some(k)) => k,
        _ => return Err("aucune clé d'API n'est renseignée".to_owned()),
    };
    let extras = cfg
        .provider_extras(home, name)
        .ok_or_else(|| "une variable des en-têtes du provider manque".to_owned())?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(TIMEOUT)
        .user_agent(concat!("neo/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "client HTTP indisponible".to_owned())?;
    let base = p.base_url.trim_end_matches('/');
    match fl {
        Flavor::OpenRouter => {
            let credits = get_json(&client, &format!("{base}/credits"), &key, &extras).await;
            let keyinfo = get_json(&client, &format!("{base}/key"), &key, &extras).await;
            let mut out: Vec<Value> = Vec::new();
            if let Ok(d) = &credits {
                out.extend(parse_openrouter_credits(d));
            }
            if let Ok(d) = &keyinfo {
                out.extend(parse_openrouter_key(d));
            }
            if out.is_empty() {
                return Err(credits
                    .err()
                    .or(keyinfo.err())
                    .unwrap_or_else(|| "réponse inattendue".to_owned()));
            }
            Ok(out)
        }
        Flavor::DeepSeek => {
            let origin = base
                .split_once("://")
                .map(|(s, r)| format!("{s}://{}", r.split('/').next().unwrap_or(r)))
                .unwrap_or_else(|| base.to_owned());
            let doc = get_json(&client, &format!("{origin}/user/balance"), &key, &extras).await?;
            let v = parse_deepseek(&doc);
            if v.is_empty() {
                Err("réponse inattendue".to_owned())
            } else {
                Ok(v)
            }
        }
        Flavor::Moonshot => {
            let doc = get_json(&client, &format!("{base}/users/me/balance"), &key, &extras).await?;
            let cur = if host_of(base).is_some_and(|h| h.ends_with(".cn")) {
                "CNY"
            } else {
                "USD"
            };
            parse_moonshot(&doc, cur)
                .map(|b| vec![b])
                .ok_or_else(|| "réponse inattendue".to_owned())
        }
    }
}

/// Les providers regroupés par compte : même adresse et même clé, une seule entrée (noms, le déclaré en
/// tête). Sans clé ou en harnais, chacun reste seul. La clé ne sert qu'à comparer.
async fn accounts(
    cfg: &Config,
    home: &std::path::Path,
    providers: &BTreeMap<String, ProviderEntry>,
) -> Vec<(Vec<String>, ProviderEntry)> {
    let mut out: Vec<(Vec<String>, ProviderEntry)> = Vec::new();
    let mut seen: Vec<Option<(String, String)>> = Vec::new();
    // `default` last, so that a declared provider names the account.
    let ordered = providers
        .iter()
        .filter(|(n, _)| *n != LEGACY_NAME)
        .chain(providers.iter().filter(|(n, _)| *n == LEGACY_NAME));
    for (name, p) in ordered {
        let account = if is_engine_kind(&p.kind) || p.kind == PROVIDER_KIND_ANTHROPIC_VERTEX {
            None
        } else {
            match cfg.provider_bearer(home, name).await {
                Ok(Some(k)) => Some((p.base_url.trim_end_matches('/').to_owned(), k)),
                _ => None,
            }
        };
        match seen.iter().position(|a| account.is_some() && *a == account) {
            Some(i) => out[i].0.push(name.clone()),
            None => {
                seen.push(account);
                out.push((vec![name.clone()], p.clone()));
            }
        }
    }
    out.sort_by(|a, b| a.0[0].cmp(&b.0[0]));
    out
}

/// `GET /api/provider/balance`.
pub(super) async fn get(State(app): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = authed(&app, &headers).await {
        return r;
    }
    done(inner(&app).await)
}

async fn inner(app: &AppState) -> Result<Value, RestError> {
    let home = app
        .db_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .to_path_buf();
    let cfg = load(&home)?;
    let models = cfg.effective_models();
    // Les dollars d'une ligne, et la part que nous chiffrons nous-mêmes (rien de facturé rapporté).
    let usd = |m: &str, i: u64, o: u64, c: u64| {
        let v = neo_store::ledger_usd(cfg.model_price(m), i, o, c).unwrap_or(0.0);
        (v, if c == 0 { v } else { 0.0 })
    };
    // Une ligne porte le nom déclaré, ou l'identifiant brut (sous-agent, modèle renommé depuis).
    let provider_of = |model: &str| {
        models
            .get(model)
            .or_else(|| models.values().find(|m| m.model == model))
            .map(|m| m.provider.clone())
    };

    let mut today: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let mut month: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let add = |of: &mut BTreeMap<String, (f64, f64)>, m: &str, (v, e): (f64, f64)| {
        if let Some(p) = provider_of(m) {
            let sum = of.entry(p).or_default();
            *sum = (sum.0 + v, sum.1 + e);
        }
    };
    let mut today_total = 0.0;
    for (m, i, o, c) in app
        .store
        .ledger_today(None)
        .await
        .map_err(|_| RestError::internal())?
    {
        let v = usd(&m, i, o, c);
        today_total += v.0;
        add(&mut today, &m, v);
    }
    for (_, _, m, i, o, c) in app
        .store
        .ledger_range(None, DAYS)
        .await
        .map_err(|_| RestError::internal())?
    {
        add(&mut month, &m, usd(&m, i, o, c));
    }

    let providers = cfg.effective_providers();
    let accounts = accounts(&cfg, &home, &providers).await;
    let (cfg, home, today, month) = (&cfg, &home, &today, &month);
    let futures = accounts.iter().map(|(names, p)| async move {
        // The declared name carries the row; `default` (synthesized from `llm:`) only tags along.
        let name = &names[0];
        let sum = |of: &BTreeMap<String, (f64, f64)>| {
            names
                .iter()
                .filter_map(|n| of.get(n))
                .fold((0.0, 0.0), |a, v| (a.0 + v.0, a.1 + v.1))
        };
        let engine = is_engine_kind(&p.kind) || p.kind == PROVIDER_KIND_ANTHROPIC_VERTEX;
        let (status, balances, error) = if engine {
            (
                "na",
                Vec::new(),
                Some("pas d'API de solde (harnais externe ou Vertex)".to_owned()),
            )
        } else {
            match remote(cfg, home, name, p).await {
                Ok(b) => ("ok", b, None),
                Err(e) if e == "unsupported" => ("unsupported", Vec::new(), None),
                Err(e) => ("error", Vec::new(), Some(e)),
            }
        };
        json!({
            "name": name,
            "aliases": &names[1..],
            "kind": p.kind,
            "base_url": p.base_url,
            "status": status,
            "balances": balances,
            "error": error,
            "spent_today_usd": sum(today).0,
            "spent_30d_usd": sum(month).0,
            "estimated_today_usd": sum(today).1,
            "estimated_30d_usd": sum(month).1,
        })
    });
    let rows = futures::future::join_all(futures).await;
    let b = &app.config.budget.limits;
    Ok(json!({
        "providers": rows,
        "days": DAYS,
        "budget": {"daily_usd": b.daily_usd, "spent_today_usd": today_total},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flavors_follow_the_host_not_a_substring() {
        assert_eq!(
            flavor("https://openrouter.ai/api/v1"),
            Some(Flavor::OpenRouter)
        );
        assert_eq!(
            flavor("https://api.deepseek.com/v1"),
            Some(Flavor::DeepSeek)
        );
        assert_eq!(flavor("https://api.moonshot.ai/v1"), Some(Flavor::Moonshot));
        assert_eq!(flavor("https://api.moonshot.cn/v1"), Some(Flavor::Moonshot));
        assert_eq!(flavor("https://api.openai.com/v1"), None);
        // Un hôte qui contient seulement le nom ne reçoit jamais la clé d'un autre.
        assert_eq!(flavor("https://openrouter.ai.evil.example/v1"), None);
        assert_eq!(flavor("https://evil.example/openrouter.ai"), None);
        assert_eq!(flavor("http://user@api.deepseek.com.evil.example"), None);
        assert_eq!(flavor("not a url"), None);
    }

    #[test]
    fn openrouter_credits_and_key() {
        let b = parse_openrouter_credits(
            &json!({"data": {"total_credits": 10.0, "total_usage": 3.25}}),
        )
        .unwrap();
        assert_eq!(b["remaining"], 6.75);
        assert_eq!(b["currency"], "USD");
        let k =
            parse_openrouter_key(&json!({"data": {"limit": 20, "limit_remaining": 5}})).unwrap();
        assert_eq!(k["remaining"], 5.0);
        // Une clé sans limite n'a pas de reste à montrer.
        assert!(
            parse_openrouter_key(&json!({"data": {"limit": null, "limit_remaining": null}}))
                .is_none()
        );
        assert!(parse_openrouter_credits(&json!({"data": {}})).is_none());
    }

    #[test]
    fn deepseek_reads_string_amounts_per_currency() {
        let v = parse_deepseek(&json!({"is_available": true, "balance_infos": [
            {"currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00", "topped_up_balance": "100.00"},
            {"currency": "USD", "total_balance": "2.5", "granted_balance": "0", "topped_up_balance": "2.5"}]}));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0]["remaining"], 110.0);
        assert_eq!(v[0]["note"], "dont crédit offert");
        assert_eq!(v[1]["currency"], "USD");
        assert!(parse_deepseek(&json!({})).is_empty());
    }

    #[test]
    fn moonshot_available_balance() {
        let b = parse_moonshot(&json!({"code": 0, "data": {"available_balance": 49.58, "voucher_balance": 46.58, "cash_balance": 3.0}}), "CNY").unwrap();
        assert_eq!(b["remaining"], 49.58);
        assert_eq!(b["currency"], "CNY");
        assert!(parse_moonshot(&json!({"data": {}}), "USD").is_none());
    }
}
