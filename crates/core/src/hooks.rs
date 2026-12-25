//! Hooks d'événements : ce que la boucle d'agent appelle. L'implémentation
//! (le serveur) lance des commandes DÉCLARÉES PAR L'HUMAIN dans le démon d'outils ; la boucle ne sait
//! rien d'elles.
//!
//! Ce qu'un hook `pre_tool_call` peut dire ([`PreVerdict`]) : laisser passer, REFUSER (message
//! borné), ou RÉÉCRIRE les arguments. Une réécriture n'est jamais crue : la boucle la remet dans le
//! chemin habituel (`prepare_args` de l'outil, qui repose les champs du serveur, puis contrôle des
//! arguments requis, puis approbation, plancher et masquage), exactement comme des arguments du
//! modèle. Un hook ne peut donc ni contourner l'approbation ni le plancher.

use std::fmt;

use regex::{Regex, RegexBuilder};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// Réponse d'un hook `pre_tool_call` (tous hooks confondus : le premier refus l'emporte, les
/// réécritures s'enchaînent).
#[derive(Debug, Clone, PartialEq)]
pub enum PreVerdict {
    Allow,
    /// Refus : le message (déjà borné et masqué par l'implémentation) est ce que voit le modèle.
    Deny(String),
    /// Nouveaux arguments (objet JSON). Ils repassent par la validation habituelle de l'outil.
    Rewrite(Value),
}

/// Comment s'est terminé un tour (événement `session_end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnEnd {
    pub completed: bool,
    pub interrupted: bool,
    pub failed: bool,
}

/// Ce que l'événement `post_compact` sait d'une compaction (comptes seulement).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionInfo {
    /// Lignes d'historique remplacées par le résumé.
    pub removed: usize,
    pub before_tokens: u64,
    pub after_tokens: u64,
    /// Déclenchée par le seuil (vrai) ou demandée (faux).
    pub auto: bool,
}

#[async_trait::async_trait]
pub trait ToolHooks: Send + Sync {
    /// Avant un appel d'outil (après l'analyse des arguments, avant la carte d'approbation).
    /// `args` : les arguments du modèle (JSON), tels qu'ils seront vus par l'app (secrets masqués).
    /// `child` : l'appel vient d'un sous-agent. Ne doit pas dépasser un délai fini ; s'arrête sur
    /// `cancel`.
    #[allow(clippy::too_many_arguments)]
    async fn pre_tool_call(
        &self,
        session: &str,
        child: bool,
        call_id: &str,
        tool: &str,
        args: &Value,
        cancel: &CancellationToken,
    ) -> PreVerdict;

    /// Après un appel d'outil, informatif : l'implémentation ne bloque jamais le tour (elle lance et
    /// revient), et ne reçoit que la sortie déjà masquée.
    #[allow(clippy::too_many_arguments)]
    fn post_tool_call(
        &self,
        session: &str,
        child: bool,
        call_id: &str,
        tool: &str,
        args: &Value,
        output: &str,
        error: bool,
    );

    /// Avant la première requête d'inférence d'un tour (jamais pour un sous-agent) : `Some(message)`
    /// REFUSE le tour (aucune requête n'est envoyée au fournisseur). Par défaut : rien ne bloque.
    /// `prompt` : le message de la personne qui ouvre ce tour (le hook le reçoit masqué et borné).
    async fn pre_llm_call(
        &self,
        _session: &str,
        _child: bool,
        _prompt: &str,
        _cancel: &CancellationToken,
    ) -> Option<String> {
        None
    }

    /// Un tour s'est terminé normalement, informatif comme ci-dessus.
    fn turn_end(&self, session: &str, child: bool);

    /// Premier tour d'une session (jamais pour un sous-agent), informatif.
    fn session_start(&self, session: &str, model: &str);

    /// Fin d'un tour, quelle qu'en soit l'issue (jamais pour un sous-agent), informatif.
    fn session_end(&self, session: &str, model: &str, outcome: TurnEnd);

    /// Le contexte de la session vient d'être compacté (automatiquement ou à la demande), informatif :
    /// un hook ne reçoit que des comptes, jamais le texte résumé. Par défaut : rien.
    fn post_compact(&self, _session: &str, _child: bool, _report: &CompactionInfo) {}

    /// L'agent attend l'humain : `kind` vaut `approval` (carte d'approbation) ou `plan` (plan du mode
    /// plan). Informatif. Par défaut : rien.
    fn notification(&self, _session: &str, _child: bool, _kind: &str) {}

    /// L'humain a approuvé le plan : le mode plan est levé. Informatif. Par défaut : rien.
    fn plan_approved(&self, _session: &str) {}
}

/// Motif de noms d'outils d'un hook (`matcher`), sémantique d'upstream (`shell_hooks`) : une
/// expression régulière qui doit couvrir le nom ENTIER (`fullmatch`), `a|b` alterne ; blancs de
/// tête et de queue retirés (un motif de blancs seuls : aucun filtre). Moteur `regex` (temps
/// linéaire, taille bornée) : pas de retour arrière ni d'anticipation.
///
/// Écart assumé : un motif invalide est REFUSÉ à la lecture de la configuration (upstream l'ignore
/// en le traitant comme une égalité littérale : un filtre qui ne filtre pas, sans bruit).
#[derive(Clone)]
pub struct ToolMatcher {
    source: String,
    re: Regex,
}

/// Octets d'un motif au plus.
pub const MAX_MATCHER_BYTES: usize = 256;

impl ToolMatcher {
    /// `Ok(None)` : pas de filtre (vide ou blancs seuls).
    pub fn parse(raw: &str) -> Result<Option<ToolMatcher>, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Ok(None);
        }
        if s.len() > MAX_MATCHER_BYTES || s.chars().any(char::is_control) {
            return Err(format!(
                "a matcher is at most {MAX_MATCHER_BYTES} bytes, without control characters"
            ));
        }
        // `^(?:...)$` : le nom entier (fullmatch), même pour `a|b`.
        let re = RegexBuilder::new(&format!("^(?:{s})$"))
            .size_limit(1 << 20)
            .dfa_size_limit(1 << 20)
            .build()
            .map_err(|_| "the matcher is not a valid regular expression".to_string())?;
        Ok(Some(ToolMatcher {
            source: s.to_owned(),
            re,
        }))
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Le nom d'outil est-il couvert ? (`None` : un événement sans outil ne correspond jamais.)
    pub fn matches(&self, tool: Option<&str>) -> bool {
        tool.is_some_and(|t| self.re.is_match(t))
    }
}

impl fmt::Debug for ToolMatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ToolMatcher({:?})", self.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> ToolMatcher {
        ToolMatcher::parse(s).unwrap().unwrap()
    }

    #[test]
    fn a_matcher_covers_the_whole_name_and_alternates() {
        // test_alternation_matcher, test_regex_fullmatch
        let t = m("terminal|file");
        assert!(t.matches(Some("terminal")) && t.matches(Some("file")));
        assert!(!t.matches(Some("web")));
        let t = m("terminal|delegate_task");
        assert!(!t.matches(Some("terminal_extra")) && !t.matches(Some("xterminal")));
        assert!(!t.matches(None));
    }

    #[test]
    fn surrounding_blanks_are_stripped_and_blank_means_no_filter() {
        // test_matcher_leading_whitespace_stripped, test_whitespace_only_matcher_becomes_none
        assert_eq!(m(" terminal ").source(), "terminal");
        assert!(m(" terminal ").matches(Some("terminal")));
        assert!(ToolMatcher::parse("   ").unwrap().is_none());
        assert!(ToolMatcher::parse("").unwrap().is_none());
    }

    #[test]
    fn an_invalid_or_oversized_pattern_is_refused() {
        assert!(ToolMatcher::parse("terminal(").is_err());
        assert!(ToolMatcher::parse("(?=x)").is_err());
        assert!(ToolMatcher::parse(&"a".repeat(MAX_MATCHER_BYTES + 1)).is_err());
        assert!(ToolMatcher::parse("a\nb").is_err());
    }

    #[test]
    fn a_pathological_pattern_cannot_cost_more_than_linear_time() {
        let t = m("(a+)+$");
        let long = "a".repeat(50_000) + "b";
        assert!(!t.matches(Some(&long)));
    }
}
