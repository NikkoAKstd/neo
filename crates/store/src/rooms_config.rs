//! Réglages de la section `rooms` : les limites du Group Chat de hermex (salons de bots).
//!
//! Chaque message d'un salon peut lancer un tour de modèle (et ses outils) par membre, et les membres
//! peuvent en citer d'autres : ce sont des COÛTS, donc des choix de l'administrateur. Toute la section est
//! AU PLANCHER de l'outil `config` : l'agent ne relève pas ses propres plafonds. Un changement demande un
//! redémarrage.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Plages permises.
pub const MAX_CONCURRENT_TURNS_RANGE: std::ops::RangeInclusive<usize> = 1..=8;
pub const MAX_PENDING_PER_ROOM_RANGE: std::ops::RangeInclusive<usize> = 1..=100;
pub const MAX_ROUNDS_RANGE: std::ops::RangeInclusive<usize> = 1..=20;
pub const MAX_MEMBER_MESSAGES_RANGE: std::ops::RangeInclusive<usize> = 1..=100;
pub const MAX_MEMBERS_RANGE: std::ops::RangeInclusive<usize> = 1..=12;
pub const MAX_TRIGGER_POSTS_RANGE: std::ops::RangeInclusive<usize> = 1..=1000;
pub const MAX_TURNS_PER_DAY_RANGE: std::ops::RangeInclusive<u32> = 0..=1_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoomsSettings {
    /// Interrupteur : faux, les salons disparaissent de l'app (`groups.capabilities` annonce
    /// `driver: false`) et `groups.create` / `groups.send` refusent. Les salons existants se lisent encore.
    pub enabled: bool,
    /// Tours de membres joués en même temps sur tout le serveur (1..=8, défaut 3). Les autres attendent.
    pub max_concurrent_turns: usize,
    /// Messages en attente ou en cours par salon (1..=100, défaut 20) ; au-delà, `groups.send` refuse.
    pub max_pending_per_room: usize,
    /// Tours d'une discussion (1..=20, défaut 6) : le message de l'utilisateur, puis les membres cités.
    pub max_rounds: usize,
    /// Tours de membres d'une discussion, tous tours confondus (1..=100, défaut 30). Un salon peut choisir sa
    /// propre longueur dans ces mêmes plages (`groups.settings`).
    pub max_member_messages: usize,
    /// Membres d'un salon (1..=12, défaut 12).
    pub max_members: usize,
    /// Tours de membres par période de 24 h sur tout le serveur ; 0 : pas de limite (défaut). Au-delà, un
    /// tour échoue d'un `turn.failed` visible qui nomme la limite.
    pub max_turns_per_day: u32,
    /// Messages que des déclencheurs (tâche planifiée, Kanban) peuvent poster dans UN salon par heure (1..=1000,
    /// défaut 30) ; au-delà, ils sont abandonnés (journalisés). Chaque message lance des tours de modèle.
    pub max_trigger_posts_per_hour: usize,
}

impl Default for RoomsSettings {
    fn default() -> Self {
        RoomsSettings {
            enabled: true,
            max_concurrent_turns: 3,
            max_pending_per_room: 20,
            max_rounds: 6,
            max_member_messages: 30,
            max_members: 12,
            max_turns_per_day: 0,
            max_trigger_posts_per_hour: 30,
        }
    }
}

impl RoomsSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let bad = |key: &str, range: String| {
            Err(ConfigError::Invalid(format!(
                "rooms.{key} must be in {range}"
            )))
        };
        if !MAX_CONCURRENT_TURNS_RANGE.contains(&self.max_concurrent_turns) {
            return bad("max_concurrent_turns", "1..=8".into());
        }
        if !MAX_PENDING_PER_ROOM_RANGE.contains(&self.max_pending_per_room) {
            return bad("max_pending_per_room", "1..=100".into());
        }
        if !MAX_ROUNDS_RANGE.contains(&self.max_rounds) {
            return bad("max_rounds", "1..=20".into());
        }
        if !MAX_MEMBER_MESSAGES_RANGE.contains(&self.max_member_messages) {
            return bad("max_member_messages", "1..=100".into());
        }
        if !MAX_MEMBERS_RANGE.contains(&self.max_members) {
            return bad("max_members", "1..=12".into());
        }
        if !MAX_TRIGGER_POSTS_RANGE.contains(&self.max_trigger_posts_per_hour) {
            return bad("max_trigger_posts_per_hour", "1..=1000".into());
        }
        if !MAX_TURNS_PER_DAY_RANGE.contains(&self.max_turns_per_day) {
            return bad("max_turns_per_day", "0..=1000000".into());
        }
        Ok(())
    }
}
