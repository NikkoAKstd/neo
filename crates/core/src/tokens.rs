//! Estimation du nombre de tokens d'une requête.
//!
//! Reprend `estimate_tokens_rough` de l'upstream : un point de code CJK/Hangul/kana vaut ~1 token,
//! tout le reste `ceil(octets UTF-8 / 4)` (corrige le sous-comptage du cyrillique, de l'arabe…).
//! Par message : un surcoût fixe ([`MESSAGE_OVERHEAD_TOKENS`], rôle et délimiteurs) et les appels
//! d'outils comptés sur leur JSON. Définitions d'outils : nom + description + paramètres (JSON).
//!
//! Quand le fournisseur a rendu un usage réel, [`estimate_with_anchor`] le prend pour référence :
//! `prompt_tokens` de la dernière requête + `completion_tokens` (la réponse qui la suit) + estimation
//! de ce qui s'est ajouté depuis. Sans usage, estimation pure.

use serde_json::Value;

use crate::llm::ChatMessage;

/// Surcoût par message (rôle, séparateurs), en tokens.
pub const MESSAGE_OVERHEAD_TOKENS: u64 = 4;
/// Un token par bloc d'identifiant d'appel d'outil (`tool_call_id`).
const TOOL_ID_TOKENS: u64 = 3;

/// Points de code qui coûtent ~1 token chacun (plages de `_CJK_DENSE_RE` de l'upstream).
pub fn is_cjk_dense(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11ff | 0x2e80..=0x9fff | 0xa960..=0xa97f | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef)
}

/// Tokens d'un texte (≥ 1 pour un texte non vide).
pub fn estimate_text(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    if text.is_ascii() {
        return (text.len() as u64).div_ceil(4);
    }
    let (mut dense, mut bytes) = (0u64, 0u64);
    for c in text.chars() {
        if is_cjk_dense(c) {
            dense += 1;
        } else {
            bytes += c.len_utf8() as u64;
        }
    }
    dense + bytes.div_ceil(4)
}

/// Tokens d'un message de requête (contenu, appels d'outils, surcoût).
pub fn estimate_message(m: &ChatMessage) -> u64 {
    let mut n = MESSAGE_OVERHEAD_TOKENS + estimate_text(&m.content);
    if let Some(calls) = &m.tool_calls {
        n += estimate_text(&calls.to_string());
    }
    if m.tool_call_id.is_some() {
        n += TOOL_ID_TOKENS;
    }
    n
}

pub fn estimate_messages(ms: &[ChatMessage]) -> u64 {
    ms.iter().map(estimate_message).sum()
}

/// Tokens des définitions d'outils offertes (nom + description + paramètres en JSON compact).
pub fn estimate_tools(defs: &[Value]) -> u64 {
    let mut chars = 0usize;
    for d in defs {
        let f = d.get("function").unwrap_or(d);
        for k in ["name", "description"] {
            if let Some(s) = f.get(k).and_then(Value::as_str) {
                chars += s.chars().count();
            }
        }
        if let Some(p) = f.get("parameters") {
            chars += p.to_string().chars().count();
        }
    }
    (chars as u64).div_ceil(4)
}

/// Requête complète : invite système + messages + outils.
pub fn estimate_request(system: &str, messages: &[ChatMessage], tools: &[Value]) -> u64 {
    estimate_text(system) + estimate_messages(messages) + estimate_tools(tools)
}

/// Dernier usage réel rendu par le fournisseur et ce qu'il couvrait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageAnchor {
    /// `prompt_tokens` de la requête.
    pub prompt: u64,
    /// `completion_tokens` de la réponse (le message qui suit la requête).
    pub completion: u64,
    /// Nombre de messages de la requête (le message de réponse est le suivant).
    pub messages: usize,
}

/// D'où vient une estimation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstimateSource {
    /// Usage réel du fournisseur + estimation de l'ajout.
    Provider,
    /// Estimation par caractères.
    Estimated,
}

impl EstimateSource {
    pub fn as_str(self) -> &'static str {
        match self {
            EstimateSource::Provider => "provider_usage",
            EstimateSource::Estimated => "estimated",
        }
    }
}

/// Tokens de la prochaine requête. Avec une ancre valide (`prompt > 0` et pas plus de messages
/// qu'il n'y en a), `prompt + completion + estimation des messages au-delà de la réponse` ; sinon
/// l'estimation pure de `system`, `messages` et `tools`. `messages` ne contient PAS l'invite système.
pub fn estimate_with_anchor(
    anchor: Option<UsageAnchor>,
    system: &str,
    messages: &[ChatMessage],
    tools: &[Value],
) -> (u64, EstimateSource) {
    if let Some(a) = anchor.filter(|a| a.prompt > 0 && a.messages <= messages.len()) {
        let after = messages.get(a.messages + 1..).unwrap_or(&[]);
        return (
            a.prompt + a.completion + estimate_messages(after),
            EstimateSource::Provider,
        );
    }
    (
        estimate_request(system, messages, tools),
        EstimateSource::Estimated,
    )
}
