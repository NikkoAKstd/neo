//! Règles d'automatisation (`automations`) : sur un événement du serveur, lancer une tâche planifiée, sans modèle
//! entre les deux. Le journal (`feed`) voit l'événement d'abord ; ici on ne fait que le comparer aux règles.
//!
//! Garde-fous : délai minimal par règle (`cooldown_s`), plafond global de déclenchements par heure, et une règle ne
//! relance jamais la tâche dont l'événement vient de sortir (pas de boucle `cron.run_finished` → même tâche).

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, Weak};
use std::time::{Duration, Instant};

use neo_store::config::AutomationRule;
use serde_json::Value;

use crate::cron::CronService;

/// Déclenchements au plus par heure, toutes règles confondues, sans `automations_per_hour`.
pub const DEFAULT_PER_HOUR: u32 = 30;

/// Ce qu'un événement déclenche : les tâches à lancer (règle, tâche), et celles que le plafond écarte.
#[derive(Debug, Default)]
pub struct Due {
    pub run: Vec<(String, String)>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug)]
pub struct Skipped {
    pub rule: String,
    pub job: String,
    pub per_hour: usize,
}

pub struct Automations {
    rules: Vec<AutomationRule>,
    per_hour: usize,
    cron: Weak<CronService>,
    last: Mutex<BTreeMap<String, Instant>>,
    fired: Mutex<VecDeque<Instant>>,
}

/// La règle s'applique-t-elle à cet événement ?
pub fn matches(rule: &AutomationRule, event: &str, data: &Value) -> bool {
    if rule.on != event {
        return false;
    }
    if let Some(s) = &rule.status {
        if data.get("status").and_then(Value::as_str) != Some(s.as_str()) {
            return false;
        }
    }
    rule.when
        .iter()
        .all(|(k, v)| data.get(k).and_then(Value::as_str) == Some(v.as_str()))
}

impl Automations {
    /// `None` sans règle.
    pub fn new(
        rules: &[AutomationRule],
        per_hour: Option<u32>,
        cron: Weak<CronService>,
    ) -> Option<Automations> {
        (!rules.is_empty()).then(|| Automations {
            rules: rules.to_vec(),
            per_hour: per_hour.unwrap_or(DEFAULT_PER_HOUR) as usize,
            cron,
            last: Mutex::default(),
            fired: Mutex::default(),
        })
    }

    /// Les règles à lancer pour cet événement (cooldown et plafond appliqués), comme identifiants de tâches.
    pub fn due(&self, event: &str, data: &Value) -> Due {
        let now = Instant::now();
        let mut out = Due::default();
        for r in self.rules.iter().filter(|r| matches(r, event, data)) {
            if data.get("job_id").and_then(Value::as_str) == Some(r.run_job.as_str()) {
                continue;
            }
            let mut last = self.last.lock().unwrap();
            if last
                .get(&r.name)
                .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(r.cooldown_s))
            {
                continue;
            }
            let mut fired = self.fired.lock().unwrap();
            while fired
                .front()
                .is_some_and(|t| now.duration_since(*t) > Duration::from_secs(3600))
            {
                fired.pop_front();
            }
            if fired.len() >= self.per_hour {
                out.skipped.push(Skipped {
                    rule: r.name.clone(),
                    job: r.run_job.clone(),
                    per_hour: self.per_hour,
                });
                continue;
            }
            fired.push_back(now);
            last.insert(r.name.clone(), now);
            out.run.push((r.name.clone(), r.run_job.clone()));
        }
        out
    }

    /// Lance les tâches dues ; l'échec d'un lancement n'est que noté (la règle n'a pas d'autre effet).
    /// Rend celles que le plafond horaire a écartées.
    pub fn run(&self, event: &str, data: &Value) -> Vec<Skipped> {
        let Due { run, skipped } = self.due(event, data);
        let Some(cron) = self.cron.upgrade() else {
            return skipped;
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return skipped;
        };
        for (rule, job) in run {
            let cron = cron.clone();
            rt.spawn(async move {
                if let Err(e) = cron.trigger(&job).await {
                    eprintln!("neo-server: automation {rule}: job {job} not started ({e:?})");
                }
            });
        }
        skipped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule() -> AutomationRule {
        AutomationRule {
            name: "r".into(),
            on: "cron.run_finished".into(),
            status: Some("failed".into()),
            when: [("job_id".to_owned(), "a".to_owned())].into(),
            run_job: "b".into(),
            ..AutomationRule::default()
        }
    }

    #[test]
    fn matching_checks_event_status_and_fields() {
        let r = rule();
        let d = json!({"job_id": "a", "status": "failed"});
        assert!(matches(&r, "cron.run_finished", &d));
        assert!(!matches(&r, "turn.failed", &d));
        assert!(!matches(
            &r,
            "cron.run_finished",
            &json!({"job_id": "a", "status": "succeeded"})
        ));
        assert!(!matches(
            &r,
            "cron.run_finished",
            &json!({"job_id": "z", "status": "failed"})
        ));
    }

    #[test]
    fn cooldown_loop_and_hourly_cap() {
        let a = Automations::new(&[rule()], None, Weak::new()).unwrap();
        let d = json!({"job_id": "a", "status": "failed"});
        assert_eq!(a.due("cron.run_finished", &d).run.len(), 1);
        assert!(a.due("cron.run_finished", &d).run.is_empty(), "cooldown");
        // The event of the job the rule launches never relaunches it.
        let mut r = rule();
        r.when.clear();
        let a = Automations::new(&[r], None, Weak::new()).unwrap();
        assert!(a
            .due(
                "cron.run_finished",
                &json!({"job_id": "b", "status": "failed"})
            )
            .run
            .is_empty());
    }

    #[test]
    fn a_rule_past_the_hourly_limit_is_reported_not_dropped() {
        let mut r = rule();
        r.cooldown_s = 0;
        let a = Automations::new(&[r], Some(2), Weak::new()).unwrap();
        let d = json!({"job_id": "a", "status": "failed"});
        for _ in 0..2 {
            assert_eq!(a.due("cron.run_finished", &d).run.len(), 1);
        }
        let due = a.due("cron.run_finished", &d);
        assert!(due.run.is_empty());
        assert_eq!(due.skipped[0].per_hour, 2);
    }
}
