//! Budgets (`budget:` de `config.yaml`) : plafonds par tour et par jour, globaux ou par profil.
//! Réglage humain, au plancher de l'outil `config` : l'agent ne relève pas son propre plafond.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Plafonds d'un profil (ou du global). Un champ absent n'est pas limité.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Tours d'outils par tour de l'agent (au plus `tools.max_rounds`).
    pub turn_rounds: Option<usize>,
    /// Tokens (invite + réponse) d'un tour.
    pub turn_tokens: Option<u64>,
    /// Dollars d'un tour (prix `price_input` / `price_output` du modèle).
    pub turn_usd: Option<f64>,
    /// Tokens d'un jour UTC (agent principal et sous-agents).
    pub daily_tokens: Option<u64>,
    /// Dollars d'un jour UTC.
    pub daily_usd: Option<f64>,
}

impl Limits {
    pub fn is_empty(&self) -> bool {
        *self == Limits::default()
    }

    /// Les plafonds de `self`, complétés par `base` pour ce qui est absent.
    pub fn over(&self, base: &Limits) -> Limits {
        Limits {
            turn_rounds: self.turn_rounds.or(base.turn_rounds),
            turn_tokens: self.turn_tokens.or(base.turn_tokens),
            turn_usd: self.turn_usd.or(base.turn_usd),
            daily_tokens: self.daily_tokens.or(base.daily_tokens),
            daily_usd: self.daily_usd.or(base.daily_usd),
        }
    }

    fn validate(&self, at: &str) -> Result<(), ConfigError> {
        let bad = |k: &str| ConfigError::Invalid(format!("{at}{k} must be a positive number"));
        for (k, v) in [("turn_usd", self.turn_usd), ("daily_usd", self.daily_usd)] {
            if v.is_some_and(|v| !(v.is_finite() && v > 0.0)) {
                return Err(bad(k));
            }
        }
        if self.turn_rounds == Some(0) {
            return Err(bad("turn_rounds"));
        }
        if self.turn_tokens == Some(0) {
            return Err(bad("turn_tokens"));
        }
        if self.daily_tokens == Some(0) {
            return Err(bad("daily_tokens"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BudgetSettings {
    #[serde(flatten)]
    pub limits: Limits,
    /// Plafonds propres à un profil : ils remplacent champ par champ ceux du global.
    pub profiles: BTreeMap<String, Limits>,
}

// Les flottants sont finis et positifs (voir `validate`) : l'égalité est une relation d'équivalence.
impl Eq for BudgetSettings {}

impl BudgetSettings {
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.limits.validate("budget.")?;
        for (name, l) in &self.profiles {
            l.validate(&format!("budget.profiles.{name}."))?;
        }
        Ok(())
    }

    /// Les plafonds qui valent pour `profile`.
    pub fn for_profile(&self, profile: &str) -> Limits {
        match self.profiles.get(profile) {
            Some(own) => own.over(&self.limits),
            None => self.limits.clone(),
        }
    }

    /// Un plafond en dollars est-il posé quelque part ?
    pub fn uses_usd(&self) -> bool {
        std::iter::once(&self.limits)
            .chain(self.profiles.values())
            .any(|l| l.turn_usd.is_some() || l.daily_usd.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_overrides_field_by_field() {
        let s = BudgetSettings {
            limits: Limits {
                turn_tokens: Some(1000),
                daily_usd: Some(5.0),
                ..Default::default()
            },
            profiles: BTreeMap::from([(
                "work".into(),
                Limits {
                    turn_tokens: Some(50),
                    ..Default::default()
                },
            )]),
        };
        let w = s.for_profile("work");
        assert_eq!((w.turn_tokens, w.daily_usd), (Some(50), Some(5.0)));
        assert_eq!(s.for_profile("other").turn_tokens, Some(1000));
        assert!(s.uses_usd());
    }

    #[test]
    fn nonsense_is_refused() {
        let mut s = BudgetSettings::default();
        assert!(s.validate().is_ok());
        s.limits.turn_usd = Some(-1.0);
        assert!(s.validate().unwrap_err().to_string().contains("turn_usd"));
        s.limits.turn_usd = None;
        s.profiles.insert(
            "p".into(),
            Limits {
                daily_tokens: Some(0),
                ..Default::default()
            },
        );
        assert!(s
            .validate()
            .unwrap_err()
            .to_string()
            .contains("budget.profiles.p.daily_tokens"));
    }

    #[test]
    fn the_yaml_shape_is_flat_with_a_profiles_map() {
        let s: BudgetSettings = serde_saphyr::from_str(
            "turn_tokens: 200000\ndaily_usd: 2.5\nprofiles:\n  work:\n    daily_usd: 10\n",
        )
        .unwrap();
        assert_eq!(s.limits.turn_tokens, Some(200_000));
        assert_eq!(s.for_profile("work").daily_usd, Some(10.0));
        assert!(serde_saphyr::from_str::<BudgetSettings>("turn_tokenz: 1\n").is_err());
    }
}
