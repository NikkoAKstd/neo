//! Budget d'un tour : un plafond de tours d'outils, de tokens et/ou de dollars, posé par session
//! (la CLI `--max-turns`, `--max-tokens`, `--max-budget-usd`). Le tour qui le dépasse n'est pas
//! coupé net : les outils sont retirés et le modèle répond en clair avec ce qui est fait, comme pour
//! le plafond de tours d'outils. Jamais persisté ; ne concerne que l'agent principal (les tokens des
//! sous-agents ne sont pas comptés).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::agent::TurnUsage;
use crate::model_meta::Price;

/// Sessions avec un budget au plus (la borne protège la mémoire).
const MAX_SESSIONS: usize = 1000;

/// Ce qui a arrêté le tour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Rounds,
    Tokens,
    Cost,
    /// Le budget du jour est épuisé : le tour n'a même pas commencé.
    Daily,
}

impl Limit {
    pub fn as_str(self) -> &'static str {
        match self {
            Limit::Rounds => "rounds",
            Limit::Tokens => "tokens",
            Limit::Cost => "cost",
            Limit::Daily => "daily",
        }
    }
}

/// Les plafonds d'UN tour. Un champ absent n'est pas limité.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnBudget {
    /// Tours d'outils (au plus le réglage `tools.max_rounds`, jamais plus).
    pub max_rounds: Option<usize>,
    /// Tokens (invite + réponse) cumulés sur les appels du tour.
    pub max_tokens: Option<u64>,
    /// Dollars, d'après le prix du modèle.
    pub max_cost_usd: Option<f64>,
    pub price: Price,
}

impl TurnBudget {
    pub fn is_empty(&self) -> bool {
        self.max_rounds.is_none() && self.max_tokens.is_none() && self.max_cost_usd.is_none()
    }

    /// Dollars dépensés par `u` au prix du modèle.
    pub fn cost_usd(&self, u: &TurnUsage) -> f64 {
        // No price given: what the calls themselves were billed.
        if self.price == Price::default() {
            return u.cost_nusd as f64 / 1e9;
        }
        self.price
            .usd(u.prompt.into(), u.completion.into(), u.cached.into())
    }

    /// Le plafond de tokens ou de dollars que `u` dépasse (le tour en cours compris).
    pub fn exceeded(&self, u: &TurnUsage) -> Option<Limit> {
        if let Some(max) = self.max_tokens {
            if u64::from(u.prompt) + u64::from(u.completion) >= max {
                return Some(Limit::Tokens);
            }
        }
        if let Some(max) = self.max_cost_usd {
            if self.cost_usd(u) >= max {
                return Some(Limit::Cost);
            }
        }
        None
    }
}

/// Où le serveur dit les plafonds d'une session et si le budget du jour est épuisé (config
/// `budget:`). Consulté au début de chaque tour de l'agent principal.
#[async_trait::async_trait]
pub trait BudgetPolicy: Send + Sync {
    /// Les plafonds d'un tour de `session`, `None` : aucun.
    async fn turn_budget(&self, session: &str) -> Option<TurnBudget>;
    /// Like [`BudgetPolicy::turn_budget`] for a turn that runs on `model`, not on the session's
    /// (`routing.auto`): the dollar ceiling counts at that model's price.
    async fn turn_budget_on(&self, session: &str, _model: &str) -> Option<TurnBudget> {
        self.turn_budget(session).await
    }
    /// `Some(raison)` : le budget du jour de `session` (ou global) est épuisé, aucun tour ne démarre.
    async fn daily_exhausted(&self, session: &str) -> Option<String>;
}

/// La consigne donnée au modèle une fois le budget dépassé (pour cette requête seulement).
pub fn notice(limit: Limit) -> String {
    format!(
        "[system notice] The {} budget for this run is used up, so no tool is available any more. \
         Reply in plain text: what is done and what is left. Do not write tool calls.",
        limit.as_str()
    )
}

/// Le refus d'un appel d'outil arrivé après le dépassement.
pub fn refusal(limit: Limit) -> String {
    format!(
        "error: the {} budget for this run is used up; answer without calling tools",
        limit.as_str()
    )
}

/// Ce que lit l'utilisateur quand la réponse de clôture est inutilisable.
pub fn closing_fallback(limit: Limit) -> String {
    format!(
        "I stopped before finishing because the {} budget for this run was used up.",
        limit.as_str()
    )
}

#[derive(Debug, Default)]
struct Entry {
    budget: TurnBudget,
    hit: Option<Limit>,
    /// A call was refused because of it: the turn ended short of what it was doing.
    cut: bool,
}

/// Les budgets des sessions (id stocké). Bon marché à cloner : l'état est partagé.
#[derive(Debug, Clone, Default)]
pub struct Budgets(Arc<Mutex<HashMap<String, Entry>>>);

impl Budgets {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Pose (ou retire, avec `None` ou un budget vide) le budget d'une session. `false` : trop de
    /// sessions, rien n'est changé.
    pub fn set(&self, session: &str, budget: Option<TurnBudget>) -> bool {
        let mut g = self.lock();
        match budget.filter(|b| !b.is_empty()) {
            Some(b) => {
                if !g.contains_key(session) && g.len() >= MAX_SESSIONS {
                    return false;
                }
                g.insert(
                    session.to_owned(),
                    Entry {
                        budget: b,
                        hit: None,
                        cut: false,
                    },
                );
            }
            None => {
                g.remove(session);
            }
        }
        true
    }

    /// Début d'un tour : le budget de la session, et l'arrêt du tour précédent est oublié.
    pub fn begin_turn(&self, session: &str) -> Option<TurnBudget> {
        let mut g = self.lock();
        let e = g.get_mut(session)?;
        e.hit = None;
        e.cut = false;
        // An entry that only remembers what stopped a turn (configured budgets) is no budget.
        (!e.budget.is_empty()).then(|| e.budget.clone())
    }

    /// Note ce qui a arrêté le tour (budget posé sur la session ou venu de la configuration).
    pub fn mark_hit(&self, session: &str, limit: Limit) {
        let mut g = self.lock();
        if !g.contains_key(session) && g.len() >= MAX_SESSIONS {
            return;
        }
        g.entry(session.to_owned())
            .or_insert_with(|| Entry {
                budget: TurnBudget::default(),
                hit: None,
                cut: false,
            })
            .hit
            .get_or_insert(limit);
    }

    /// A call of the running turn was refused because of its budget.
    pub fn mark_cut(&self, session: &str) {
        if let Some(e) = self.lock().get_mut(session) {
            e.cut = true;
        }
    }

    /// What cut the last turn short, when a call of it was refused for its budget.
    pub fn cut(&self, session: &str) -> Option<Limit> {
        self.lock()
            .get(session)
            .filter(|e| e.cut)
            .and_then(|e| e.hit)
    }

    /// Ce qui a arrêté le dernier tour, s'il l'a été.
    pub fn hit(&self, session: &str) -> Option<Limit> {
        self.lock().get(session).and_then(|e| e.hit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(p: u32, c: u32) -> TurnUsage {
        TurnUsage {
            prompt: p,
            completion: c,
            ..Default::default()
        }
    }

    #[test]
    fn tokens_and_cost_are_compared_with_what_the_turn_spent() {
        let b = TurnBudget {
            max_tokens: Some(1000),
            ..Default::default()
        };
        assert_eq!(b.exceeded(&usage(600, 300)), None);
        assert_eq!(b.exceeded(&usage(600, 400)), Some(Limit::Tokens));
        let c = TurnBudget {
            max_cost_usd: Some(0.01),
            price: Price {
                input: 1.0,
                output: 3.0,
                cache_read: Some(0.1),
            },
            ..Default::default()
        };
        // 1000 in = $0.001, 3000 out = $0.009: exactly $0.010.
        assert_eq!(c.exceeded(&usage(1000, 2999)), None);
        assert_eq!(c.exceeded(&usage(1000, 3000)), Some(Limit::Cost));
        // The same turn, its input read from the cache: under the ceiling.
        let mut u = usage(1000, 3000);
        u.cached = 1000;
        assert_eq!(c.exceeded(&u), None);
    }

    #[test]
    fn a_session_budget_is_set_cleared_and_remembers_what_stopped_it() {
        let m = Budgets::default();
        assert!(m.begin_turn("a").is_none());
        let b = TurnBudget {
            max_rounds: Some(3),
            ..Default::default()
        };
        assert!(m.set("a", Some(b.clone())));
        assert_eq!(m.begin_turn("a"), Some(b));
        m.mark_hit("a", Limit::Tokens);
        m.mark_hit("a", Limit::Cost);
        assert_eq!(m.hit("a"), Some(Limit::Tokens));
        // A new turn forgets it; an empty budget removes the entry.
        m.begin_turn("a");
        assert_eq!(m.hit("a"), None);
        assert!(m.set("a", Some(TurnBudget::default())));
        assert!(m.begin_turn("a").is_none());
        // A configured budget (no entry) still remembers what stopped the turn, without being a budget.
        m.mark_hit("nobody", Limit::Rounds);
        assert_eq!(m.hit("nobody"), Some(Limit::Rounds));
        assert!(m.begin_turn("nobody").is_none());
        assert_eq!(m.hit("nobody"), None);
    }
}
