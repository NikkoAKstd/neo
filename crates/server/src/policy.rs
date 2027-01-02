//! Politique effective des sessions en cours (droits par profil).
//!
//! Chaque session a la politique de son profil, résolue et GELÉE à sa création (voir
//! `neo_store::profile_policy`) : ici, la table des politiques installées, par id stocké de
//! session. Une session absente de la table (profil `default` sans politique gelée, ou test qui
//! n'a rien installé) a la politique GLOBALE.
//!
//! Les sous-agents d'une session agissent sous l'id stocké de leur parent : ils trouvent donc la
//! politique du parent, sans rien de plus à faire (voir `subagents/registry.rs`).

use std::collections::BTreeMap;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use neo_core::profile_policy::EffectivePolicy;
use neo_core::ApprovalPolicy;

/// Sessions dont la politique est gardée en mémoire (les plus anciennes sortent ; une session qui
/// reprend un tour est réinstallée avant de s'exécuter).
const MAX_INSTALLED: usize = 16 * 1024;

#[derive(Default)]
struct Table {
    map: HashMap<String, Arc<EffectivePolicy>>,
    order: VecDeque<String>,
}

pub struct SessionPolicies {
    global: Mutex<Arc<EffectivePolicy>>,
    table: Mutex<Table>,
    /// The sign-ins of people, for the commands that run with their own token (`cli_run`, #168). Set once the
    /// server has them.
    pub accounts: std::sync::OnceLock<Arc<dyn PersonalAccounts>>,
    /// Their model keys, set the same way.
    pub model_keys: std::sync::OnceLock<Arc<dyn PersonalKeys>>,
}

/// The model keys of the person a conversation is for (#167).
#[async_trait::async_trait]
pub trait PersonalKeys: Send + Sync {
    async fn keys(&self, session: &str) -> BTreeMap<String, neo_core::llm::KeyChoice>;
    /// Whether a call of `session` to `model` is paid with a key of the person's own.
    async fn paid_by_own(&self, session: &str, model: &str) -> bool;
}

/// The own sign-in of the person a conversation is for.
#[async_trait::async_trait]
pub trait PersonalAccounts: Send + Sync {
    /// The token of `forge` (`github` or `gitlab`) for the conversation `session`, or why there is none.
    async fn token(&self, session: &str, forge: &str) -> Result<String, String>;
    /// The name and address the Git commits of that person carry. `None`: the forge does not say.
    async fn author(&self, session: &str, forge: &str) -> Option<(String, String)>;
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Default for SessionPolicies {
    fn default() -> Self {
        SessionPolicies {
            global: Mutex::new(Arc::new(EffectivePolicy::default())),
            table: Mutex::new(Table::default()),
            accounts: Default::default(),
            model_keys: Default::default(),
        }
    }
}

impl SessionPolicies {
    /// La politique globale (celle de `config.yaml`).
    pub fn global(&self) -> Arc<EffectivePolicy> {
        lock(&self.global).clone()
    }

    pub fn set_global(&self, policy: EffectivePolicy) {
        *lock(&self.global) = Arc::new(policy);
    }

    /// Remplace la part « approbations » du global (le reste est gardé).
    pub fn set_global_approvals(&self, approvals: ApprovalPolicy) {
        let mut g = lock(&self.global);
        let mut p = (**g).clone();
        p.approvals = approvals;
        *g = Arc::new(p);
    }

    /// Remplace les racines et le réseau du global (le reste est gardé).
    pub fn set_global_tools(
        &self,
        roots: Vec<neo_core::roots::RootSpec>,
        network: neo_core::netpolicy::NetSettings,
    ) {
        let mut g = lock(&self.global);
        let mut p = (**g).clone();
        p.roots = roots;
        p.network = network;
        *g = Arc::new(p);
    }

    /// Installe la politique d'une session (id stocké), telle que son profil la donne : une
    /// configuration de profil peut être plus permissive que le global (superposition). Ce qui
    /// borne encore : le plancher dur, les plafonds du démon, et le fait que la politique vient d'une
    /// configuration écrite par une personne et validée (`neo_store::profile_policy::resolve`).
    pub fn install(&self, stored: &str, policy: EffectivePolicy) -> Arc<EffectivePolicy> {
        let bounded = Arc::new(policy);
        let mut t = lock(&self.table);
        if t.map.insert(stored.to_owned(), bounded.clone()).is_none() {
            t.order.push_back(stored.to_owned());
            while t.map.len() > MAX_INSTALLED {
                match t.order.pop_front() {
                    Some(old) => {
                        t.map.remove(&old);
                    }
                    None => break,
                }
            }
        }
        bounded
    }

    pub fn remove(&self, stored: &str) {
        let mut t = lock(&self.table);
        if t.map.remove(stored).is_some() {
            t.order.retain(|k| k != stored);
        }
    }

    /// La politique installée pour cette session, s'il y en a une.
    pub fn get(&self, stored: &str) -> Option<Arc<EffectivePolicy>> {
        lock(&self.table).map.get(stored).cloned()
    }

    /// La politique de la session : installée, sinon la globale.
    pub fn effective(&self, stored: &str) -> Arc<EffectivePolicy> {
        self.get(stored).unwrap_or_else(|| self.global())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neo_core::ApprovalMode;

    #[test]
    fn an_unknown_session_has_the_global_policy() {
        let p = SessionPolicies::default();
        p.set_global_approvals(ApprovalPolicy {
            mode: ApprovalMode::Smart,
            ..ApprovalPolicy::default()
        });
        assert_eq!(p.effective("nope").approvals.mode, ApprovalMode::Smart);
        assert!(p.get("nope").is_none());
    }

    #[test]
    fn an_installed_policy_is_kept_as_its_profile_gives_it_even_when_looser_than_the_global() {
        let p = SessionPolicies::default();
        p.set_global_approvals(ApprovalPolicy {
            mode: ApprovalMode::Manual,
            ..ApprovalPolicy::default()
        });
        let loose = EffectivePolicy {
            approvals: ApprovalPolicy {
                mode: ApprovalMode::Off,
                ..ApprovalPolicy::default()
            },
            ..EffectivePolicy::default()
        };
        let got = p.install("s", loose);
        assert_eq!(got.approvals.mode, ApprovalMode::Off);
        assert_eq!(p.effective("s").approvals.mode, ApprovalMode::Off);
        // une autre session garde le global
        assert_eq!(p.effective("other").approvals.mode, ApprovalMode::Manual);
        p.remove("s");
        assert!(p.get("s").is_none());
    }

    #[test]
    fn the_table_is_bounded() {
        let p = SessionPolicies::default();
        for i in 0..(MAX_INSTALLED + 10) {
            p.install(&format!("s{i}"), EffectivePolicy::deny_all());
        }
        assert!(p.get("s0").is_none());
        assert!(p.get(&format!("s{}", MAX_INSTALLED + 9)).is_some());
        assert_eq!(lock(&p.table).map.len(), MAX_INSTALLED);
    }
}
