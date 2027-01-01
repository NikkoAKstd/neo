//! `interface:` : ce que l'interface web montre par défaut. Chaque personne peut choisir autrement dans son navigateur.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// `interface.reasoning` : le raisonnement que certains modèles publient avant de répondre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningView {
    /// Seulement « Réflexion… 12 s » pendant l'attente.
    #[default]
    Hidden,
    /// Une ligne à ouvrir.
    Collapsed,
    /// Ouvert pendant que le modèle réfléchit, replié ensuite.
    Shown,
}

/// Plus longue durée acceptée pour `interface.share_days`.
pub const SHARE_DAYS_MAX: u32 = 365;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InterfaceSettings {
    pub reasoning: ReasoningView,
    /// Durée la plus longue d'un lien vers une conversation, en jours ; 0 : pas de lien.
    pub share_days: u32,
    /// Whether people can rate the answers (#160).
    pub ratings: bool,
}

impl InterfaceSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if self.share_days > SHARE_DAYS_MAX {
            return Err(ConfigError::Invalid(format!(
                "interface.share_days must be in 0..={SHARE_DAYS_MAX}"
            )));
        }
        Ok(())
    }
}

impl Default for InterfaceSettings {
    fn default() -> Self {
        Self {
            reasoning: ReasoningView::default(),
            share_days: 30,
            ratings: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_never_lasts_more_than_a_year() {
        let mut i = InterfaceSettings::default();
        assert!(i.validate().is_ok());
        for (days, ok) in [
            (0, true),
            (SHARE_DAYS_MAX, true),
            (SHARE_DAYS_MAX + 1, false),
        ] {
            i.share_days = days;
            assert_eq!(i.validate().is_ok(), ok, "{days}");
        }
    }
}
