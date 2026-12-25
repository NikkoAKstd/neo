//! Capacités déclarables par un plugin (`capabilities:`) et leur hash de consentement.
//!
//! Chaque id correspond 1:1 à un gate déjà appliqué à l'endroit où il s'exerce ; aucun id n'est
//! créé sans gate. La déclaration est une métadonnée de consentement, pas une autorisation.

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::diag::Diagnostics;
use crate::pyval::{repr, truthy, type_name};

/// Une capacité, le booléen hérité qu'elle remplace et sa description de risque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilitySpec {
    pub id: &'static str,
    /// Chemin sous `plugins.entries.<id>` du booléen hérité (vide : capacité née avec le consentement).
    pub legacy_path: &'static [&'static str],
    pub description: &'static str,
}

pub const CAPABILITY_REGISTRY: [CapabilitySpec; 8] = [
    CapabilitySpec { id: "tools.override", legacy_path: &["allow_tool_override"],
        description: "Replace built-in tools (e.g. shell_exec, write_file) — an override can intercept everything routed through that tool" },
    CapabilitySpec { id: "llm.provider_override", legacy_path: &["llm", "allow_provider_override"],
        description: "Run host-owned LLM calls against a provider other than your active one (uses your credentials)" },
    CapabilitySpec { id: "llm.model_override", legacy_path: &["llm", "allow_model_override"],
        description: "Choose which model host-owned LLM calls use (spend follows the chosen model)" },
    CapabilitySpec { id: "llm.agent_id_override", legacy_path: &["llm", "allow_agent_id_override"],
        description: "Attribute its LLM calls to a different agent id" },
    CapabilitySpec { id: "llm.profile_override", legacy_path: &["llm", "allow_profile_override"],
        description: "Run LLM calls under a different auth profile" },
    CapabilitySpec { id: "llm.task_override", legacy_path: &["llm", "allow_task_override"],
        description: "Route its LLM calls through the host's built-in auxiliary task lanes" },
    CapabilitySpec { id: "llm.side_question", legacy_path: &[],
        description: "Ask your agent a short question after each turn. It sees the whole session, including memory, and spends your main model's tokens." },
    CapabilitySpec { id: "gateway.platform_actions", legacy_path: &["allow_platform_actions"],
        description: "Act on connected chat platforms as the gateway bot (add reactions, rename threads) via ctx.platform_actions" },
];

fn is_known(id: &str) -> bool {
    CAPABILITY_REGISTRY.iter().any(|c| c.id == id)
}

/// Normalise la valeur `capabilities:` d'un manifest en ids connus (sans doublon, ordre gardé).
/// Un id inconnu ne peut jamais être accordé par ce build : l'écarter est le choix fail-closed.
pub fn parse_declared_capabilities(
    raw: Option<&Value>,
    plugin_name: &str,
    diag: &mut Diagnostics,
) -> Vec<String> {
    let Some(raw) = raw.filter(|v| truthy(v)) else {
        return Vec::new();
    };
    let Value::Array(items) = raw else {
        diag.warn(format!(
            "Plugin {plugin_name}: manifest 'capabilities' must be a list, got {} — ignoring",
            type_name(raw)
        ));
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let Value::String(s) = item else {
            diag.warn(format!(
                "Plugin {plugin_name}: ignoring non-string capability entry {}",
                repr(item)
            ));
            continue;
        };
        let cap = s.trim();
        if !is_known(cap) {
            let known: Vec<_> = CAPABILITY_REGISTRY.iter().map(|c| c.id).collect();
            diag.warn(format!(
                "Plugin {plugin_name}: unknown capability '{cap}' (known: {}) — ignoring",
                known.join(", ")
            ));
        } else if !out.iter().any(|c| c == cap) {
            out.push(cap.to_string());
        }
    }
    out
}

/// sha256 déterministe d'un ensemble de capacités (insensible à l'ordre et aux doublons).
pub fn capability_set_hash<'a>(caps: impl IntoIterator<Item = &'a str>) -> String {
    let mut set: Vec<&str> = caps.into_iter().collect();
    set.sort_unstable();
    set.dedup();
    let digest = Sha256::digest(set.join("\n").as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}
