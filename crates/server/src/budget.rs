//! Les budgets de `config.yaml` (`budget:`), appliqués à chaque tour de l'agent principal : plafonds par
//! tour (tours d'outils, tokens, dollars) et par jour UTC (tokens, dollars ; agent principal et
//! sous-agents), globaux ou par profil. Les dollars viennent de `price_input` / `price_output` du
//! modèle (par million de tokens) : un modèle sans prix ne coûte rien à ce compte, et le démarrage le
//! signale.

use std::sync::Arc;

use neo_core::budget::{BudgetPolicy, TurnBudget};
use neo_store::budget_config::Limits;
use neo_store::config::Config;
use neo_store::{SessionId, Spent, Store};

/// Why nothing runs any more in the conversations of a disabled login.
pub const ACCOUNT_CLOSED: &str =
    "The account this conversation belongs to is closed. Nothing was run; an administrator can open it again, or give the conversation to someone else.";

pub struct ServerBudget {
    store: Store,
    config: Arc<Config>,
}

impl ServerBudget {
    pub fn new(store: Store, config: Arc<Config>) -> ServerBudget {
        ServerBudget { store, config }
    }

    async fn session(&self, session: &str) -> Option<(String, String)> {
        let r = self
            .store
            .get_session(&SessionId(session.to_owned()))
            .await
            .ok()?;
        Some((r.profile, r.model))
    }

    /// Les noms des modèles déclarés sans prix, quand un plafond en dollars est posé : le démarrage les
    /// signale, car ce plafond ne pourrait pas les compter.
    pub fn unpriced_models(config: &Config) -> Vec<String> {
        if !config.budget.uses_usd() {
            return Vec::new();
        }
        config
            .effective_models()
            .into_iter()
            // The routing alias is never called: its tiers are what costs.
            .filter(|(n, _)| {
                config.auto_routing_for(n).is_none() && config.model_price(n).is_none()
            })
            .map(|(n, _)| n)
            .collect()
    }

    fn spent_usd(&self, rows: &[(String, Spent)]) -> f64 {
        rows.iter()
            .filter_map(|(model, s)| neo_store::ledger_usd(self.config.model_price(model), s))
            .sum()
    }

    /// `Some(raison)` quand `rows` dépasse un plafond du jour.
    fn over_daily(&self, rows: &[(String, Spent)], l: &Limits, scope: &str) -> Option<String> {
        let tokens: u64 = rows.iter().map(|(_, s)| s.tokens()).sum();
        if l.daily_tokens.is_some_and(|max| tokens >= max) {
            return Some(format!(
                "The daily token budget ({scope}) is used up: {tokens} tokens today. Nothing was run; try again tomorrow (UTC), or ask the administrator to raise `budget.daily_tokens`."
            ));
        }
        let usd = self.spent_usd(rows);
        if l.daily_usd.is_some_and(|max| usd >= max) {
            return Some(format!(
                "The daily spending budget ({scope}) is used up: ${usd:.2} today. Nothing was run; try again tomorrow (UTC), or ask the administrator to raise `budget.daily_usd`."
            ));
        }
        None
    }
}

#[async_trait::async_trait]
impl BudgetPolicy for ServerBudget {
    async fn turn_budget(&self, session: &str) -> Option<TurnBudget> {
        let (_, model) = self.session(session).await?;
        self.turn_budget_on(session, &model).await
    }

    async fn turn_budget_on(&self, session: &str, model: &str) -> Option<TurnBudget> {
        let (profile, _) = self.session(session).await?;
        let model = model.to_owned();
        let l = self.config.budget.for_profile(&profile);
        let price = self.config.model_price(&model);
        let b = TurnBudget {
            max_rounds: l.turn_rounds,
            max_tokens: l.turn_tokens,
            // Without a price a dollar ceiling counts nothing (startup warns about it).
            max_cost_usd: l.turn_usd.filter(|_| price.is_some()),
            price: price.unwrap_or_default(),
        };
        (!b.is_empty()).then_some(b)
    }

    async fn daily_exhausted(&self, session: &str) -> Option<String> {
        let id = SessionId(session.to_owned());
        if crate::governance::owner_closed(&self.store, &self.config, &id).await {
            return Some(ACCOUNT_CLOSED.to_owned());
        }
        // Mode `enterprise` : le plafond du login propriétaire de la session passe d'abord.
        if self.config.deployment.mode.is_enterprise() {
            if let Ok(Some(owner)) = self.store.session_owner(&id).await {
                // Asked at every turn: leaving a group closes the agent at once.
                if !self.config.enterprise.agent_access.is_empty() {
                    let (agent, _) = self.session(session).await?;
                    if !crate::governance::may_use_agent(&self.store, &self.config, &owner, &agent)
                        .await
                    {
                        return Some(crate::governance::AGENT_CLOSED.to_owned());
                    }
                }
                if let Some(why) =
                    crate::governance::user_daily_exhausted(&self.store, &self.config, &owner).await
                {
                    return Some(why);
                }
            }
        }
        let b = &self.config.budget;
        if b.limits.daily_tokens.is_none()
            && b.limits.daily_usd.is_none()
            && b.profiles
                .values()
                .all(|l| l.daily_tokens.is_none() && l.daily_usd.is_none())
        {
            return None;
        }
        let (profile, _) = self.session(session).await?;
        let own = b.for_profile(&profile);
        // The profile's own ceiling is checked against what the profile spent, the global one against
        // everything.
        if b.profiles.contains_key(&profile) {
            let rows = self.store.ledger_today(Some(&profile)).await.ok()?;
            if let Some(why) = self.over_daily(&rows, &own, &format!("profile {profile}")) {
                return Some(why);
            }
        }
        let rows = self.store.ledger_today(None).await.ok()?;
        self.over_daily(&rows, &b.limits, "all profiles")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(yaml: &str) -> (ServerBudget, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let mut cfg: Config = serde_saphyr::from_str(yaml).unwrap();
        cfg.data_dir = dir.path().to_path_buf();
        (ServerBudget::new(store, Arc::new(cfg)), dir)
    }

    #[test]
    fn dollars_use_the_declared_prices_and_ignore_unpriced_models() {
        let (p, _d) = policy(
            "models:\n  priced: {provider: default, model: x, price_input: 1.0, price_output: 2.0}\n  free: {provider: default, model: y}\n",
        );
        let rows = vec![
            ("priced".to_owned(), Spent::new(1_000_000, 500_000, 0)),
            ("free".to_owned(), Spent::new(9_000_000, 9_000_000, 0)),
        ];
        assert!((p.spent_usd(&rows) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn tokens_read_from_the_cache_count_at_their_price() {
        let (p, _d) = policy(
            "models:\n  said: {provider: default, model: x, price_input: 1.0, price_output: 2.0, price_cache_read: 0.1}\n  known: {provider: default, model: anthropic/claude-opus-5.5, price_input: 8, price_output: 40}\n  unknown: {provider: default, model: y, price_input: 1.0, price_output: 2.0}\n",
        );
        let of = |m: &str| {
            let spent = Spent {
                cached: 900_000,
                ..Spent::new(1_000_000, 0, 0)
            };
            p.spent_usd(&[(m.to_owned(), spent)])
        };
        assert!((of("said") - 0.19).abs() < 1e-9);
        // The published discount (a twentieth), on the price this account declares.
        assert!((of("known") - 1.16).abs() < 1e-9);
        // Unknown: the full price, never a guess that would let a ceiling be passed.
        assert!((of("unknown") - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_cost_billed_by_the_provider_beats_the_price_estimate() {
        let (p, _d) = policy(
            "models:\n  priced: {provider: default, model: x, price_input: 1.0, price_output: 2.0}\n",
        );
        // 3 M tokens d'entrée mis en cache : l'estimation donnerait 3 $, le fournisseur en a facturé 0,21.
        let rows = vec![("priced".to_owned(), Spent::new(3_000_000, 0, 210_000_000))];
        assert!((p.spent_usd(&rows) - 0.21).abs() < 1e-9);
    }

    #[test]
    fn unpriced_models_are_named_only_when_a_dollar_ceiling_exists() {
        let none: Config =
            serde_saphyr::from_str("models:\n  m: {provider: default, model: y}\n").unwrap();
        assert!(ServerBudget::unpriced_models(&none).is_empty());
        let some: Config = serde_saphyr::from_str(
            "budget: {daily_usd: 1}\nmodels:\n  m: {provider: default, model: y}\n",
        )
        .unwrap();
        assert!(ServerBudget::unpriced_models(&some).contains(&"m".to_owned()));
    }

    #[test]
    fn the_routing_alias_is_not_an_unpriced_model() {
        let c: Config = serde_saphyr::from_str(
            "budget: {daily_usd: 1}\nmodels:\n  jev: {provider: default, model: j}\n  t: {provider: default, model: y, price_input: 1, price_output: 1}\nrouting:\n  auto: {router: jev, simple: t, intermediate: t, complex: t}\n",
        )
        .unwrap();
        let u = ServerBudget::unpriced_models(&c);
        assert!(!u.contains(&"auto".to_owned()), "{u:?}");
        assert!(u.contains(&"jev".to_owned()));
    }

    #[tokio::test]
    async fn a_routed_turn_is_priced_at_its_own_model() {
        let (p, _d) = policy(
            "budget: {turn_usd: 1}\nmodels:\n  jev: {provider: default, model: j, price_input: 0.04, price_output: 0}\n  strong: {provider: default, model: y, price_input: 10, price_output: 20}\n",
        );
        let id = p
            .store
            .create_session(neo_store::NewSession {
                model: "jev".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            })
            .await
            .unwrap()
            .id;
        let own = p.turn_budget(&id.0).await.unwrap();
        let routed = p.turn_budget_on(&id.0, "strong").await.unwrap();
        assert!((own.price.input - 0.04).abs() < 1e-9);
        assert!((routed.price.input - 10.0).abs() < 1e-9);
        assert!((routed.price.output - 20.0).abs() < 1e-9);
    }

    #[test]
    fn a_daily_ceiling_is_crossed_by_tokens_or_dollars() {
        let (p, _d) = policy("budget: {daily_tokens: 100}\n");
        let l = p.config.budget.limits.clone();
        assert!(p
            .over_daily(&[("m".into(), Spent::new(60, 39, 0))], &l, "x")
            .is_none());
        assert!(p
            .over_daily(&[("m".into(), Spent::new(60, 40, 0))], &l, "x")
            .unwrap()
            .contains("daily token budget"));
    }
}
