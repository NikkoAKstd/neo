//! Réglages des services externes que SEUL un humain déclare : fournisseur de mémoire HTTP
//! (`memory.http`) et webhooks sortants (`webhooks`). Tout est au plancher de l'outil `config`.
//!
//! Règles communes d'une adresse : `https://<nom de domaine>[:port]/chemin`, sans identifiants, sans
//! adresse IP, sans nom local ; l'hôte est celui contre lequel la politique SSRF de `web_fetch`
//! est appliquée à chaque envoi. Un secret n'est jamais dans la config : seulement le NOM de la
//! variable d'environnement qui le porte.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

/// Hôte (minuscules) d'une adresse de service valide.
pub fn service_url_host(u: &str) -> Result<String, String> {
    let rest = u
        .strip_prefix("https://")
        .ok_or("must start with https://")?;
    if u.len() > 300 || u.contains(['@', ' ', '\\', '#']) || u.chars().any(char::is_control) {
        return Err(
            "must be https://<domain name>[:port]/path (no credentials, spaces or fragment)".into(),
        );
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        Some(_) => return Err("invalid port".into()),
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    let ok = !host.is_empty()
        && host.len() <= 253
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        && !host.ends_with(|c: char| c.is_ascii_digit())
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !(host == "localhost"
            || host.ends_with(".localhost")
            || host.ends_with(".local")
            || host.ends_with(".internal")
            || host.ends_with(".lan")
            || host.ends_with(".localdomain"));
    if !ok {
        return Err("host must be a public domain name (no IP address, no local name)".into());
    }
    Ok(host)
}

/// Nom de variable d'environnement : `[A-Z_][A-Z0-9_]{0,63}`.
pub fn valid_env_var_name(n: &str) -> bool {
    let b = n.as_bytes();
    (1..=64).contains(&b.len())
        && (b[0].is_ascii_uppercase() || b[0] == b'_')
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')
}

fn bad(m: String) -> ConfigError {
    ConfigError::Invalid(m)
}

fn range<T: PartialOrd + Copy + std::fmt::Display>(
    key: &str,
    v: T,
    lo: T,
    hi: T,
) -> Result<(), ConfigError> {
    if (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(bad(format!("{key} must be in {lo}..={hi}")))
    }
}

/// Valeurs de `memory.provider`.
pub const MEMORY_PROVIDERS: [&str; 3] = ["", "local", "http"];

/// Fournisseur de mémoire HTTP JSON (`memory.provider: http`). Désactivé par défaut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemoryHttp {
    /// Base du service (`https://memory.example.com/v1`) : `/recall` et `/retain` y sont ajoutés.
    pub url: String,
    /// Nom de la variable d'environnement de la clé (`Authorization: Bearer`). Vide : sans clé.
    pub api_key_env: String,
    /// Délai d'une requête, secondes (1..=30).
    pub timeout_s: u64,
    /// Extraits gardés par rappel (1..=20).
    pub max_results: usize,
    /// Caractères du contexte injecté au plus (200..=8000).
    pub max_context_chars: usize,
    /// Envoie chaque tour terminé au service (`/retain`). Éteint : seul le rappel sort de l'hôte
    /// (le message de l'utilisateur sert de requête), rien n'est conservé côté service.
    pub sync_turns: bool,
}

impl Default for MemoryHttp {
    fn default() -> Self {
        Self {
            url: String::new(),
            api_key_env: String::new(),
            timeout_s: 5,
            max_results: 5,
            max_context_chars: 2000,
            sync_turns: false,
        }
    }
}

impl MemoryHttp {
    pub(crate) fn validate(&self, provider: &str) -> Result<(), ConfigError> {
        if !MEMORY_PROVIDERS.contains(&provider) {
            return Err(bad(
                "memory.provider must be \"\", \"local\" or \"http\"".into()
            ));
        }
        if provider == "http" || !self.url.is_empty() {
            service_url_host(&self.url).map_err(|m| bad(format!("memory.http.url {m}")))?;
        }
        if !self.api_key_env.is_empty() && !valid_env_var_name(&self.api_key_env) {
            return Err(bad(
                "memory.http.api_key_env must be the NAME of an environment variable (A-Z, 0-9, _)"
                    .into(),
            ));
        }
        range("memory.http.timeout_s", self.timeout_s, 1, 30)?;
        range("memory.http.max_results", self.max_results, 1, 20)?;
        range(
            "memory.http.max_context_chars",
            self.max_context_chars,
            200,
            8000,
        )
    }

    /// Hôte déclaré (minuscules), `None` si l'adresse est vide.
    pub fn host(&self) -> Option<String> {
        service_url_host(&self.url).ok()
    }
}

/// Événements notifiables.
pub const WEBHOOK_EVENTS: [&str; 7] = [
    "cron.run_finished",
    "kanban.task_done",
    "kanban.task_blocked",
    "approval.pending",
    "turn.failed",
    "subagent.finished",
    // A task stopped because its owner may not work any more: this is how administrators are told.
    "task.paused",
];

pub const MAX_WEBHOOKS: usize = 8;

/// Une destination de webhook (`webhooks.targets`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebhookTarget {
    /// Identifiant court (`[a-z0-9-]`, 1 à 32), unique : seul nom dans les journaux.
    pub id: String,
    /// `https://<domaine>/chemin`.
    pub url: String,
    /// Événements envoyés (au moins un), parmi [`WEBHOOK_EVENTS`].
    pub events: Vec<String>,
    /// Nom de la variable d'environnement qui porte le secret de signature HMAC-SHA256. Vide : le
    /// webhook n'est PAS signé (le receveur ne peut pas en authentifier l'origine).
    pub secret_env: String,
    /// Ajoute un extrait (200 caractères) de contenu de conversation au corps. Faux par défaut :
    /// identifiants et statuts seulement.
    pub include_excerpt: bool,
}

/// La section `webhooks` : vide et éteinte par défaut.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WebhookSettings {
    pub targets: Vec<WebhookTarget>,
    /// Délai d'une livraison, secondes (1..=30).
    pub timeout_s: u64,
    /// Tentatives au plus par livraison (1..=6), backoff 1 s, 2 s, 4 s…
    pub max_attempts: u32,
    /// Livraisons en attente au plus (16..=1024) ; au-delà, la plus récente est abandonnée.
    pub queue_size: usize,
    /// Taille du corps JSON au plus, octets (512..=16384).
    pub max_body_bytes: usize,
}

impl Default for WebhookSettings {
    fn default() -> Self {
        Self {
            targets: Vec::new(),
            timeout_s: 5,
            max_attempts: 3,
            queue_size: 64,
            max_body_bytes: 4096,
        }
    }
}

impl WebhookSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        if self.targets.len() > MAX_WEBHOOKS {
            return Err(bad(format!(
                "webhooks.targets has at most {MAX_WEBHOOKS} entries"
            )));
        }
        range("webhooks.timeout_s", self.timeout_s, 1, 30)?;
        range("webhooks.max_attempts", self.max_attempts, 1, 6)?;
        range("webhooks.queue_size", self.queue_size, 16, 1024)?;
        range("webhooks.max_body_bytes", self.max_body_bytes, 512, 16384)?;
        let mut ids = std::collections::BTreeSet::new();
        for (i, t) in self.targets.iter().enumerate() {
            let k = format!("webhooks.targets[{i}]");
            if !crate::skills_config::valid_source_id(&t.id) {
                return Err(bad(format!(
                    "{k}.id must be 1 to 32 characters among a-z 0-9 -"
                )));
            }
            if !ids.insert(t.id.as_str()) {
                return Err(bad(format!("webhooks.targets: duplicate id `{}`", t.id)));
            }
            service_url_host(&t.url).map_err(|m| bad(format!("{k}.url {m}")))?;
            if t.events.is_empty() {
                return Err(bad(format!("{k}.events needs at least one event")));
            }
            for e in &t.events {
                if !WEBHOOK_EVENTS.contains(&e.as_str()) {
                    return Err(bad(format!(
                        "{k}.events: unknown event (known: {})",
                        WEBHOOK_EVENTS.join(", ")
                    )));
                }
            }
            if !t.secret_env.is_empty() && !valid_env_var_name(&t.secret_env) {
                return Err(bad(format!(
                    "{k}.secret_env must be the NAME of an environment variable (A-Z, 0-9, _)"
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod webhook_event_tests {
    use super::*;

    #[test]
    fn a_paused_task_can_be_sent_to_a_webhook() {
        let target = WebhookTarget {
            id: "admins".into(),
            url: "https://example.org/hook".into(),
            events: vec!["task.paused".into()],
            ..Default::default()
        };
        let settings = WebhookSettings {
            targets: vec![target],
            ..Default::default()
        };
        settings.validate().unwrap();
    }
}
