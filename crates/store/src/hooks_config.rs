//! Réglage `hooks` : des commandes déclarées par l'HUMAIN, lancées dans le
//! démon d'outils à certains moments d'un tour. Au plancher de l'outil `config` : l'agent ne les
//! écrit jamais. Vide par défaut : rien ne change.
//!
//! Événements : `pre_tool_call` (peut refuser et, si `allow_modify`, réécrire les arguments),
//! `post_tool_call`, `turn_end`, `session_start`, `session_end`, `post_compact`, `notification`, `plan_approved` (informatifs).

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Hooks au plus par événement.
pub const MAX_HOOKS_PER_EVENT: usize = 4;
/// Délai (secondes) d'un hook : 1..=30.
pub const HOOK_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 1..=30;

/// Un hook : une ligne de commande (`sh -c`, dans le démon d'outils).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HookEntry {
    /// La commande. L'événement arrive en JSON sur son entrée standard.
    pub command: String,
    /// Noms d'outils concernés (`pre_tool_call`, `post_tool_call`) ; vide : tous.
    pub tools: Vec<String>,
    /// Motif de noms d'outils (expression régulière couvrant le nom entier, `a|b` alterne ; comme le
    /// `matcher` d'upstream), `pre_tool_call` et `post_tool_call` seulement. Se cumule avec `tools`
    /// (les deux doivent convenir). Absent ou blanc : tous.
    pub matcher: Option<String>,
    /// Délai propre, secondes (1..=30) ; absent : `hooks.timeout_s`.
    pub timeout_s: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HooksSettings {
    /// Délai par défaut d'un hook, secondes (1..=30).
    pub timeout_s: u64,
    /// Que fait `pre_tool_call` quand le hook dépasse son délai ou ne peut pas s'exécuter :
    /// `deny` (défaut, l'appel est refusé) ou `allow`.
    pub on_timeout: String,
    /// Un hook `pre_tool_call` peut-il RÉÉCRIRE les arguments (sortie JSON `{"action":"modify",
    /// "args":{...}}`) ? Faux par défaut : une réécriture est alors un refus. Une réécriture
    /// repasse par la validation, l'approbation et le plancher habituels.
    pub allow_modify: bool,
    /// Avant chaque appel d'outil (après les contrôles du serveur, avant la carte d'approbation) :
    /// un code de sortie non nul REFUSE l'appel (message borné).
    pub pre_tool_call: Vec<HookEntry>,
    /// Avant la première requête d'inférence d'un tour : un code de sortie non nul (ou une sortie JSON
    /// `{"action":"block","message"}`) REFUSE le tour, aucune requête n'est envoyée au fournisseur.
    pub pre_llm_call: Vec<HookEntry>,
    /// Après chaque appel d'outil : informatif, ne bloque jamais, n'attend pas.
    pub post_tool_call: Vec<HookEntry>,
    /// À la fin d'un tour terminé : informatif, ne bloque jamais, n'attend pas.
    pub turn_end: Vec<HookEntry>,
    /// Au premier tour d'une session : informatif, ne bloque jamais, n'attend pas.
    pub session_start: Vec<HookEntry>,
    /// À la fin de chaque tour, quelle qu'en soit l'issue : informatif, ne bloque jamais, n'attend pas.
    pub session_end: Vec<HookEntry>,
    /// Après chaque compaction du contexte (automatique ou `session.compress`) : informatif, ne bloque
    /// jamais, n'attend pas. Il NE PEUT PAS injecter de texte : pour qu'un texte reste devant le modèle
    /// malgré la compaction, un plugin déclare `bootstrap` (voir `docs/fr/contributing/notes/workspaces.md`).
    pub post_compact: Vec<HookEntry>,
    /// Quand l'agent attend l'humain (une carte d'approbation, ou le plan à approuver) : informatif,
    /// ne bloque jamais, n'attend pas. `extra.kind` : `approval` ou `plan`. Pour envoyer une notification.
    pub notification: Vec<HookEntry>,
    /// Quand l'humain approuve le plan du mode plan (le mode plan est levé) : informatif, ne bloque
    /// jamais, n'attend pas.
    pub plan_approved: Vec<HookEntry>,
}

impl Default for HooksSettings {
    fn default() -> Self {
        Self {
            timeout_s: 10,
            on_timeout: "deny".into(),
            allow_modify: false,
            pre_tool_call: Vec::new(),
            pre_llm_call: Vec::new(),
            post_tool_call: Vec::new(),
            turn_end: Vec::new(),
            session_start: Vec::new(),
            session_end: Vec::new(),
            post_compact: Vec::new(),
            notification: Vec::new(),
            plan_approved: Vec::new(),
        }
    }
}

impl HooksSettings {
    pub fn is_empty(&self) -> bool {
        self.pre_tool_call.is_empty()
            && self.pre_llm_call.is_empty()
            && self.post_tool_call.is_empty()
            && self.turn_end.is_empty()
            && self.session_start.is_empty()
            && self.session_end.is_empty()
            && self.post_compact.is_empty()
            && self.notification.is_empty()
            && self.plan_approved.is_empty()
    }

    /// `on_timeout: allow` ?
    pub fn allow_on_timeout(&self) -> bool {
        self.on_timeout == "allow"
    }

    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: String| Err(ConfigError::Invalid(format!("hooks: {m}")));
        if !HOOK_TIMEOUT_RANGE.contains(&self.timeout_s) {
            return bad(format!(
                "timeout_s must be in {}..={}",
                HOOK_TIMEOUT_RANGE.start(),
                HOOK_TIMEOUT_RANGE.end()
            ));
        }
        if !matches!(self.on_timeout.as_str(), "allow" | "deny") {
            return bad("on_timeout must be `allow` or `deny`".into());
        }
        for (event, list) in [
            ("pre_tool_call", &self.pre_tool_call),
            ("pre_llm_call", &self.pre_llm_call),
            ("post_tool_call", &self.post_tool_call),
            ("turn_end", &self.turn_end),
            ("session_start", &self.session_start),
            ("session_end", &self.session_end),
            ("post_compact", &self.post_compact),
            ("notification", &self.notification),
            ("plan_approved", &self.plan_approved),
        ] {
            if list.len() > MAX_HOOKS_PER_EVENT {
                return bad(format!("{event}: at most {MAX_HOOKS_PER_EVENT} hooks"));
            }
            for (i, h) in list.iter().enumerate() {
                let c = h.command.trim();
                if c.is_empty() || c.len() > 1024 || c.contains(['\n', '\r', '\0']) {
                    return bad(format!(
                        "{event}[{i}].command must be one non-empty line of at most 1024 bytes"
                    ));
                }
                if h.timeout_s
                    .is_some_and(|t| !HOOK_TIMEOUT_RANGE.contains(&t))
                {
                    return bad(format!(
                        "{event}[{i}].timeout_s must be in {}..={}",
                        HOOK_TIMEOUT_RANGE.start(),
                        HOOK_TIMEOUT_RANGE.end()
                    ));
                }
                if h.tools.len() > 16
                    || h.tools.iter().any(|t| {
                        t.is_empty()
                            || t.len() > 64
                            || !t
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    })
                {
                    return bad(format!("{event}[{i}].tools: at most 16 plain tool names"));
                }
                let tool_event = matches!(event, "pre_tool_call" | "post_tool_call");
                if !tool_event && !h.tools.is_empty() {
                    return bad(format!("{event}[{i}].tools does not apply to this event"));
                }
                if let Some(m) = &h.matcher {
                    if !tool_event && !m.trim().is_empty() {
                        return bad(format!(
                            "{event}[{i}].matcher only applies to pre_tool_call and post_tool_call"
                        ));
                    }
                    if let Err(e) = neo_core::hooks::ToolMatcher::parse(m) {
                        return bad(format!("{event}[{i}].matcher: {e}"));
                    }
                }
            }
        }
        Ok(())
    }
}
