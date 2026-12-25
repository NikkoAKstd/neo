//! Le bilan d'un mois : ce qu'il a coûté, ce qui a pesé, et ce qu'un modèle moins cher aurait pu faire
//! (`GET /api/analytics/month`, et une ligne au journal en début de mois).
//!
//! Les totaux viennent du registre du jour (`usage_ledger`) : conversations supprimées et sous-agents compris. Le détail
//! par conversation vient de `session_model_usage`, pour les conversations CRÉÉES dans le mois et encore là.
//!
//! L'économie est une piste, pas un verdict : seules comptent les conversations courtes, sans aucun outil, là où un petit
//! modèle suffit le plus souvent. Le modèle proposé est celui que la personne a choisi pour les demandes simples
//! (`routing.auto.simple`), sinon le moins cher de ses modèles déclarés, assez capable d'après le classement quand il est
//! connu. Rien n'est demandé à personne : ni appel à un modèle, ni prix lu en ligne.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use neo_core::model_meta::Price;
use neo_store::config::Config;
use neo_store::{ledger_usd, MonthUsage, Spent, Store};
use serde::Serialize;
use serde_json::json;

/// Une conversation courte : au plus ces messages de la personne et ces jetons, sans aucun outil.
const LIGHT_MESSAGES: u64 = 6;
const LIGHT_OUTPUT: u64 = 6_000;
const LIGHT_INPUT: u64 = 60_000;
/// Sous cette part du score du modèle utilisé, un modèle n'est pas proposé.
const CAPABLE: f64 = 0.6;
/// Une piste qui économise moins (en dollars, et en part du coût) ne vaut pas une ligne.
const WORTH_USD: f64 = 0.01;
const WORTH_SHARE: f64 = 0.3;
const LISTED: usize = 5;
const EXAMPLES: usize = 3;

pub const EVENT: &str = "spend.month";
const MONTHS: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

/// La somme ; 0 quand il n'y a rien (celle de zéro `f64` vaut -0, que l'écran montrerait).
fn total(usd: impl Iterator<Item = f64>) -> f64 {
    usd.sum::<f64>() + 0.0
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Named {
    pub id: String,
    pub title: String,
    pub model: String,
    pub usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Saving {
    pub from: String,
    pub to: String,
    pub conversations: usize,
    /// Ce qu'elles ont coûté, et ce qu'elles auraient coûté avec `to`.
    pub usd: f64,
    pub would_usd: f64,
    /// Les plus chères, pour en juger.
    pub examples: Vec<Named>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    /// `AAAA-MM`.
    pub month: String,
    /// Le mois n'est pas fini : `previous_usd` s'arrête au même jour du mois d'avant.
    pub partial: bool,
    pub total_usd: f64,
    pub previous_usd: f64,
    pub by_model: Vec<ModelCost>,
    /// Des jetons comptés, mais pas de dollars : aucun prix connu.
    pub unpriced: Vec<String>,
    pub conversations: Vec<Named>,
    pub savings: Vec<Saving>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelCost {
    pub model: String,
    pub usd: f64,
}

impl Report {
    pub fn saved(&self) -> f64 {
        total(self.savings.iter().map(|s| s.usd - s.would_usd))
    }
}

/// Le premier jour de `AAAA-MM` ; `None` : illisible.
pub fn parse_month(s: &str) -> Option<NaiveDate> {
    (s.len() == 7)
        .then(|| NaiveDate::parse_from_str(&format!("{s}-01"), "%Y-%m-%d").ok())
        .flatten()
}

fn day(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

fn millis(d: NaiveDate) -> i64 {
    d.and_time(chrono::NaiveTime::MIN)
        .and_utc()
        .timestamp_millis()
}

/// Le bilan du mois qui commence le `first`. `owner` : isolation entre comptes, seulement ses conversations.
pub async fn report(
    store: &Store,
    cfg: &Config,
    home: &Path,
    first: NaiveDate,
    today: NaiveDate,
    profile: Option<&str>,
    owner: Option<&str>,
) -> neo_store::Result<Report> {
    let next = first + Months::new(1);
    let before = first - Months::new(1);
    let partial = today < next;
    // Un mois en cours se compare aux mêmes jours du mois d'avant.
    let until = match partial {
        true => (before + Days::new(u64::from(today.day()))).min(first),
        false => first,
    };
    let rows = store
        .ledger_between(profile, &day(first), &day(next))
        .await?;
    let old = store
        .ledger_between(profile, &day(before), &day(until))
        .await?;
    let usd = |r: &(String, Spent)| ledger_usd(cfg.model_price(&r.0), &r.1);
    let mut by_model: Vec<ModelCost> = rows
        .iter()
        .filter_map(|r| {
            Some(ModelCost {
                model: r.0.clone(),
                usd: usd(r)?,
            })
        })
        .filter(|m| m.usd > 0.0)
        .collect();
    by_model.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    let used = store
        .month_usage(millis(first), millis(next), profile, owner)
        .await?;
    Ok(Report {
        month: first.format("%Y-%m").to_string(),
        partial,
        total_usd: total(by_model.iter().map(|m| m.usd)),
        previous_usd: total(old.iter().filter_map(usd)),
        by_model,
        unpriced: rows
            .iter()
            .filter(|r| r.1.tokens() > 0 && usd(r).is_none())
            .map(|r| r.0.clone())
            .collect(),
        conversations: costly(&used, cfg),
        savings: savings(&used, cfg, home),
    })
}

fn row_usd(u: &MonthUsage, cfg: &Config) -> f64 {
    ledger_usd(cfg.model_price(&u.model), &u.spent).unwrap_or(0.0)
}

fn named(u: &MonthUsage, usd: f64) -> Named {
    Named {
        id: u.session.clone(),
        title: u.title.clone(),
        model: u.model.clone(),
        usd,
    }
}

/// Les conversations les plus chères, chacune avec le modèle qui y a le plus coûté.
fn costly(used: &[MonthUsage], cfg: &Config) -> Vec<Named> {
    let mut all: BTreeMap<&str, (Named, f64)> = BTreeMap::new();
    for u in used.iter().filter(|u| !u.hidden) {
        let v = row_usd(u, cfg);
        let e = all
            .entry(&u.session)
            .or_insert_with(|| (named(u, 0.0), 0.0));
        e.0.usd += v;
        if v > e.1 {
            e.0.model.clone_from(&u.model);
            e.1 = v;
        }
    }
    let mut out: Vec<Named> = all.into_values().map(|e| e.0).collect();
    out.retain(|n| n.usd > 0.0);
    out.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    out.truncate(LISTED);
    out
}

/// Le modèle à essayer à la place de `model` pour une demande simple, et son prix.
fn cheaper(cfg: &Config, home: &Path, model: &str) -> Option<(String, Price)> {
    let models = cfg.effective_models();
    let id = |m: &str| {
        models
            .get(m)
            .map_or_else(|| m.to_owned(), |e| e.model.clone())
    };
    let now = cfg.model_price(model)?;
    let sum = |p: Price| p.input + p.output;
    if let Some(a) = &cfg.routing.auto {
        let p = cfg.model_price(&a.simple)?;
        return (id(&a.simple) != id(model) && sum(p) < sum(now)).then(|| (a.simple.clone(), p));
    }
    let score = |m: &str| crate::model_ranking::score(home, &id(m));
    let mine = score(model);
    let r = &cfg.routing;
    let special: BTreeSet<&str> = [&r.voice, &r.speech, &r.image, &r.video]
        .into_iter()
        .flatten()
        .map(String::as_str)
        .collect();
    models
        .iter()
        .filter(|(alias, e)| {
            e.supports_tools != Some(false)
                && !special.contains(alias.as_str())
                && !cfg.is_engine_model(alias)
                && cfg.provider_credentials_set(home, &e.provider)
        })
        .filter(|(alias, _)| match (mine, score(alias)) {
            (Some(a), Some(b)) => b >= a * CAPABLE,
            // Rien ne dit qu'il est trop faible : la page invite à en juger.
            _ => true,
        })
        .filter_map(|(alias, _)| Some((alias.clone(), cfg.model_price(alias)?)))
        .filter(|(alias, p)| id(alias) != id(model) && sum(*p) < sum(now))
        .min_by(|a, b| sum(a.1).total_cmp(&sum(b.1)))
}

fn savings(used: &[MonthUsage], cfg: &Config, home: &Path) -> Vec<Saving> {
    // Par conversation : tous ses modèles comptent dans sa taille.
    let mut size: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for u in used {
        let e = size.entry(&u.session).or_default();
        e.0 += u.spent.input;
        e.1 += u.spent.output;
    }
    let light = |u: &&MonthUsage| {
        let (input, output) = size.get(u.session.as_str()).copied().unwrap_or_default();
        !u.hidden
            && u.tool_results == 0
            && u.messages <= LIGHT_MESSAGES
            && input <= LIGHT_INPUT
            && output <= LIGHT_OUTPUT
            // Le routage automatique a déjà choisi.
            && cfg.auto_routing_for(&u.session_model).is_none()
    };
    let mut groups: BTreeMap<&str, Vec<&MonthUsage>> = BTreeMap::new();
    for u in used.iter().filter(light) {
        groups.entry(&u.model).or_default().push(u);
    }
    let mut out = Vec::new();
    for (model, rows) in groups {
        let Some((to, price)) = cheaper(cfg, home, model) else {
            continue;
        };
        let mut all: Vec<Named> = rows.iter().map(|u| named(u, row_usd(u, cfg))).collect();
        all.sort_by(|a, b| b.usd.total_cmp(&a.usd));
        let usd: f64 = all.iter().map(|n| n.usd).sum();
        let would_usd: f64 = rows
            .iter()
            .map(|u| price.usd(u.spent.input, u.spent.output, u.spent.cached))
            .sum();
        if usd - would_usd < WORTH_USD || usd - would_usd < usd * WORTH_SHARE {
            continue;
        }
        let conversations = all.len();
        all.truncate(EXAMPLES);
        out.push(Saving {
            from: model.to_owned(),
            to,
            conversations,
            usd,
            would_usd,
            examples: all,
        });
    }
    out.sort_by(|a, b| (b.usd - b.would_usd).total_cmp(&(a.usd - a.would_usd)));
    out.truncate(LISTED);
    out
}

/// Combien de jours, en début de mois, le bilan du mois passé peut encore être posé : un serveur éteint le 1er ne le
/// manque pas, un serveur installé le 20 n'en pose pas.
const POST_DAYS: u32 = 7;

/// Pose une fois au journal le bilan du mois passé, s'il a coûté quelque chose.
pub async fn post_last_month(store: &Store, cfg: &Config, home: &Path) -> neo_store::Result<bool> {
    post(store, cfg, home, Utc::now().date_naive()).await
}

async fn post(
    store: &Store,
    cfg: &Config,
    home: &Path,
    today: NaiveDate,
) -> neo_store::Result<bool> {
    let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap_or(today);
    let last = first - Months::new(1);
    let month = last.format("%Y-%m").to_string();
    if today.day() > POST_DAYS {
        return Ok(false);
    }
    let posted = store.feed_list(1, None, Some(EVENT)).await?;
    if posted.iter().any(|e| e.data["month"] == month) {
        return Ok(false);
    }
    let r = report(store, cfg, home, last, today, None, None).await?;
    if r.total_usd < WORTH_USD {
        return Ok(false);
    }
    let data = json!({
        "month": month,
        "usd": r.total_usd,
        "previous_usd": r.previous_usd,
        "could_save_usd": r.saved(),
    });
    let name = MONTHS[last.month0() as usize % 12];
    let usd = format!("{:.2}", r.total_usd).replace('.', ",");
    let title = format!("Dépenses de {name} {} : {usd} $", last.year());
    store.feed_add(EVENT, "", &title, &data).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neo_store::config::{AutoRouting, ModelEntry};

    fn cfg(models: &[(&str, f64)]) -> Config {
        let mut c = Config::default_for(Path::new("/nonexistent"));
        // Sans clé attendue : le test ne dépend pas de celles de la machine.
        c.llm.api_key_env.clear();
        for (name, price) in models {
            c.models.insert(
                (*name).to_owned(),
                ModelEntry {
                    provider: "default".into(),
                    model: format!("{name}-id"),
                    price_input: Some(*price),
                    price_output: Some(*price),
                    ..Default::default()
                },
            );
        }
        c
    }

    fn used(session: &str, model: &str, output: u64, tools: u64) -> MonthUsage {
        MonthUsage {
            session: session.into(),
            title: format!("Title {session}"),
            session_model: model.into(),
            hidden: false,
            model: model.into(),
            spent: Spent::new(10_000, output, 0),
            messages: 2,
            tool_results: tools,
        }
    }

    #[test]
    fn only_short_conversations_without_tools_are_a_lead() {
        let c = cfg(&[("dear", 10.0), ("cheap", 0.1)]);
        let home = Path::new("/nonexistent");
        let rows = [
            used("a", "dear", 1_000, 0),
            used("b", "dear", 5_000, 0),
            used("tools", "dear", 1_000, 3),
            used("long", "dear", 50_000, 0),
            used("already", "cheap", 1_000, 0),
        ];
        let s = savings(&rows, &c, home);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(
            (s[0].from.as_str(), s[0].to.as_str(), s[0].conversations),
            ("dear", "cheap", 2)
        );
        assert!((s[0].usd - 0.26).abs() < 1e-9, "{s:?}");
        assert!((s[0].would_usd - 0.0026).abs() < 1e-9, "{s:?}");
        assert_eq!(s[0].examples[0].id, "b", "the dearest first");
        // The longest one is the dearest conversation of the month.
        assert_eq!(costly(&rows, &c)[0].id, "long");
    }

    #[test]
    fn the_model_the_person_chose_for_simple_requests_wins() {
        let mut c = cfg(&[("dear", 10.0), ("mine", 2.0), ("cheap", 1.0)]);
        let auto = AutoRouting {
            simple: "mine".into(),
            ..Default::default()
        };
        c.routing.auto = Some(auto);
        let home = Path::new("/nonexistent");
        assert_eq!(cheaper(&c, home, "dear").unwrap().0, "mine");
        assert!(cheaper(&c, home, "mine").is_none());
        // What the automatic routing served is not second-guessed.
        let mut routed = used("a", "dear", 5_000, 0);
        routed.session_model = "auto".into();
        assert!(savings(&[routed], &c, home).is_empty());
    }

    #[tokio::test]
    async fn the_month_that_ended_is_posted_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let c = cfg(&[("dear", 10.0)]);
        // The ledger is written at today's date: the month that ended is this one, seen from the next.
        store
            .ledger_add("default", "dear", Spent::new(1_000_000, 0, 0))
            .await
            .unwrap();
        let now = Utc::now().date_naive();
        let next = now.with_day(1).unwrap() + Months::new(1);
        let late = next + Days::new(20);
        assert!(!post(&store, &c, dir.path(), late).await.unwrap());
        assert!(post(&store, &c, dir.path(), next).await.unwrap());
        assert!(!post(&store, &c, dir.path(), next).await.unwrap());
        let e = store.feed_list(5, None, Some(EVENT)).await.unwrap();
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].data["usd"], 10.0);
        // The month after had no expense: nothing to say.
        let after = next + Months::new(1);
        assert!(!post(&store, &c, dir.path(), after).await.unwrap());
    }

    #[tokio::test]
    async fn someone_isolated_only_reads_their_own_titles() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let c = cfg(&[("dear", 10.0)]);
        for owner in ["ada", "bob"] {
            let new = neo_store::NewSession {
                model: "dear".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            };
            let s = store.create_session(new).await.unwrap();
            store.session_claim(&s.id, owner).await.unwrap();
            store
                .record_compare_usage(&s.id, "dear", Spent::new(1_000_000, 0, 0))
                .await
                .unwrap();
        }
        let today = Utc::now().date_naive();
        let first = today.with_day(1).unwrap();
        let of = |who| report(&store, &c, dir.path(), first, today, None, who);
        assert_eq!(of(None).await.unwrap().conversations.len(), 2);
        assert_eq!(of(Some("ada")).await.unwrap().conversations.len(), 1);
        assert_eq!(of(Some("eve")).await.unwrap().conversations.len(), 0);

        // A month without a cent is 0, not the "-0" of an empty sum.
        let old = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        let r = report(&store, &c, dir.path(), old, today, None, None);
        let r = r.await.unwrap();
        assert!(r.total_usd.is_sign_positive() && r.previous_usd.is_sign_positive());
        assert!(r.saved().is_sign_positive());
    }

    #[test]
    fn a_month_is_read_strictly() {
        assert!(parse_month("2026-11").is_some());
        for bad in ["2026-13", "2026-1", "2026-11-01", "", "abcd-ef"] {
            assert!(parse_month(bad).is_none(), "{bad}");
        }
    }
}
