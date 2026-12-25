//! Santé d'un serveur MCP : état, compteur d'échecs consécutifs, délai
//! de redémarrage borné.
//!
//! Un **échec** est ce qui montre que le serveur ne répond pas ou n'existe plus : ouverture
//! ratée, processus mort, appel sans réponse dans le délai, ping sans réponse. Une erreur
//! que le serveur a elle-même renvoyée (erreur JSON-RPC, résultat `isError`) n'en est pas
//! un : il répond. Tout succès (ouverture, appel, ping) remet le compteur à zéro.
//!
//! - 0 échec : `ok` (ou `unknown` tant que rien n'a été observé) ;
//! - [`DEGRADED_AFTER`] échecs de suite : `degraded` — plus aucun outil du serveur n'est
//!   proposé aux **nouvelles** sessions ;
//! - `max_consecutive_failures` échecs de suite (ou trop de morts, voir `pool.rs`) :
//!   `disabled` jusqu'à intervention (`reload.mcp` ou test) ;
//! - à partir du deuxième échec de suite, la relance attend un délai qui double
//!   (`restart_backoff_base` · 2^(n-2)), borné par `restart_backoff_max`.
//!
//! Le dernier message d'erreur gardé est court, sans caractère de contrôle et expurgé des
//! secrets du serveur ; il ne contient ni URL ni contenu d'appel.

use std::time::Duration;

use super::{clip, redact};

/// Échecs de suite à partir desquels le serveur est « dégradé ».
pub const DEGRADED_AFTER: u32 = 2;
/// Longueur du dernier message d'erreur gardé, au plus (octets).
pub const LAST_ERROR_MAX: usize = 160;

/// État de santé exposé par `GET /api/mcp/servers` (`health`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Rien d'observé depuis le démarrage du serveur hôte.
    Unknown,
    Ok,
    Degraded,
    /// Désactivé jusqu'à intervention (`reload.mcp` ou test).
    Disabled,
}

impl Health {
    pub fn as_str(self) -> &'static str {
        match self {
            Health::Unknown => "unknown",
            Health::Ok => "ok",
            Health::Degraded => "degraded",
            Health::Disabled => "disabled",
        }
    }

    /// Vrai si les outils du serveur sont proposés aux nouvelles sessions.
    pub fn offers_tools(self) -> bool {
        matches!(self, Health::Unknown | Health::Ok)
    }
}

/// Instantané de la santé d'un serveur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthInfo {
    pub state: Health,
    pub consecutive_failures: u32,
    /// Relances faites après un échec depuis le démarrage (ou le dernier `reload`).
    pub restarts: u32,
    pub last_error: Option<String>,
}

impl Default for HealthInfo {
    fn default() -> Self {
        HealthInfo {
            state: Health::Unknown,
            consecutive_failures: 0,
            restarts: 0,
            last_error: None,
        }
    }
}

/// Réglages de la surveillance (`mcp.*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthSettings {
    /// Période du `ping` des serveurs vivants ; zéro : aucun ping actif.
    pub ping_interval: Duration,
    /// Délai d'un ping.
    pub ping_timeout: Duration,
    /// Échecs de suite qui désactivent le serveur.
    pub max_consecutive_failures: u32,
    pub restart_backoff_base: Duration,
    pub restart_backoff_max: Duration,
}

impl Default for HealthSettings {
    fn default() -> Self {
        HealthSettings {
            ping_interval: Duration::ZERO,
            ping_timeout: Duration::from_secs(10),
            max_consecutive_failures: 5,
            restart_backoff_base: Duration::from_secs(1),
            restart_backoff_max: Duration::from_secs(30),
        }
    }
}

impl HealthSettings {
    /// Attente avant la relance qui suit `failures` échecs de suite : rien jusqu'au premier,
    /// puis `base`, `2·base`, … borné par `max`.
    pub fn backoff(&self, failures: u32) -> Duration {
        if failures < 2 || self.restart_backoff_base.is_zero() {
            return Duration::ZERO;
        }
        let shift = (failures - 2).min(20);
        self.restart_backoff_base
            .saturating_mul(1u32 << shift)
            .min(self.restart_backoff_max)
    }
}

/// Le message d'erreur gardé : une ligne, expurgée, coupée.
pub(crate) fn short_error(text: &str, secrets: &[String]) -> String {
    let one_line: String = redact(text, secrets)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    clip(one_line.trim(), LAST_ERROR_MAX)
}

/// Observateur des changements de santé (journal sans contenu côté serveur).
pub trait McpObserver: Send + Sync {
    fn health_changed(&self, server: &str, from: Health, to: Health, failures: u32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_from_the_second_failure_and_is_bounded() {
        let s = HealthSettings {
            restart_backoff_base: Duration::from_secs(2),
            restart_backoff_max: Duration::from_secs(20),
            ..HealthSettings::default()
        };
        let secs = |n| s.backoff(n).as_secs();
        assert_eq!([secs(0), secs(1)], [0, 0]);
        assert_eq!([secs(2), secs(3), secs(4), secs(5)], [2, 4, 8, 16]);
        assert_eq!([secs(6), secs(100), secs(u32::MAX)], [20, 20, 20]);
    }

    #[test]
    fn a_zero_base_means_no_wait() {
        let s = HealthSettings {
            restart_backoff_base: Duration::ZERO,
            ..HealthSettings::default()
        };
        assert_eq!(s.backoff(9), Duration::ZERO);
    }

    #[test]
    fn last_error_is_one_short_redacted_line() {
        let e = short_error(
            "boom\nsecret-token-1234 failed\t!",
            &["secret-token-1234".into()],
        );
        assert_eq!(e, "boom *** failed !");
        let long = short_error(&"x".repeat(1000), &[]);
        assert!(long.len() <= LAST_ERROR_MAX + 3);
    }

    #[test]
    fn only_unknown_and_ok_offer_tools() {
        assert!(Health::Unknown.offers_tools() && Health::Ok.offers_tools());
        assert!(!Health::Degraded.offers_tools() && !Health::Disabled.offers_tools());
    }
}
