//! Le coffre de secrets et le masquage, côté serveur.
//!
//! [`Secrets`] relie : le coffre chiffré (`neo_store::secrets`, enregistré pour le `home` afin que
//! `read_secret` le consulte), la résolution d'un secret par nom et le masquage des valeurs que le
//! serveur connaît. Il ne sort JAMAIS une valeur : ni dans une réponse, ni dans un événement, ni dans
//! un journal.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use neo_core::redact::{redact_with, RedactFn};
use neo_store::config::Config;
use neo_store::secrets::{
    declared_secrets, known_secret_values, register_vault, resolve_secret, Vault,
};
use neo_store::CodeEnvironment;

/// Durée de vie de la liste des valeurs connues (un secret écrit par la route REST l'invalide
/// aussitôt ; un secret ajouté par un autre moyen est pris en compte au plus tard après ce délai).
const KNOWN_TTL: Duration = Duration::from_secs(1);

/// Names in the vault of the secrets of the environments: `CODE_ENV_<environment id>_<NAME>`.
const ENVIRONMENT_PREFIX: &str = "CODE_ENV_";

/// `value` as the usual tools write it encoded: base64 (wherever it starts in the encoded text), hexadecimal,
/// percent-encoded.
fn encoded_forms(value: &str) -> Vec<String> {
    use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
    use base64::Engine;
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    // Characters that depend on the value alone, for each place it can have in a group of three bytes.
    for (before, skip) in [(0, 0), (1, 2), (2, 3)] {
        let mut text = vec![0u8; before];
        text.extend_from_slice(bytes);
        let whole = text.len() * 8 / 6;
        for code in [STANDARD_NO_PAD.encode(&text), URL_SAFE_NO_PAD.encode(&text)] {
            out.push(code[skip..whole].to_owned());
        }
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    out.push(hex.to_uppercase());
    out.push(hex);
    out.push(
        bytes
            .iter()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    char::from(*b).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect(),
    );
    out.sort();
    out.dedup();
    // Too short to be anything but a coincidence.
    out.retain(|f| f.len() >= 8);
    out
}

pub struct Secrets {
    pub home: PathBuf,
    config: Arc<Config>,
    pub vault: Arc<Vault>,
    cache: Mutex<Option<(Instant, Arc<Vec<String>>)>>,
}

impl std::fmt::Debug for Secrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Secrets")
            .field("vault", &self.vault)
            .finish_non_exhaustive()
    }
}

impl Secrets {
    /// Ouvre le coffre d'après la config, l'enregistre pour `home` (dès lors, `read_secret` le
    /// consulte) et prépare le masquage.
    pub fn install(config: Arc<Config>, home: &Path) -> Arc<Secrets> {
        neo_store::secrets_folder::register_folder(home, &config.vault.secrets_folder);
        let vault = Arc::new(Vault::from_config(&config, home));
        register_vault(home, vault.clone());
        Arc::new(Secrets {
            home: home.to_path_buf(),
            config,
            vault,
            cache: Mutex::new(None),
        })
    }

    /// Un secret par nom : `.env`, environnement, puis coffre.
    pub fn resolve(&self, name: &str) -> Option<String> {
        resolve_secret(&self.home, name)
    }

    /// Les valeurs que le serveur connaît (variables déclarées, coffre, clé du coffre).
    pub fn known_values(&self) -> Arc<Vec<String>> {
        let mut g = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < KNOWN_TTL {
                return v.clone();
            }
            // The data folder is not there: its `.env` would read as empty, and nothing would be masked any more.
            if !self.home.join(neo_store::config::CONFIG_FILE).exists() {
                return v.clone();
            }
        }
        let mut fresh = known_secret_values(&self.config, &self.home);
        // The commands of a code session hold the secrets of their environment: whoever writes the command
        // could print one encoded.
        let names: Vec<String> = self.environment_names();
        for (_, v) in self.vault.pick(&names) {
            fresh.extend(encoded_forms(&v));
        }
        let fresh = Arc::new(fresh);
        *g = Some((Instant::now(), fresh.clone()));
        fresh
    }

    fn environment_names(&self) -> Vec<String> {
        let mut names = self.vault.names();
        names.retain(|n| n.starts_with(ENVIRONMENT_PREFIX));
        names
    }

    // ------------------------------------------------------------ the secrets of the mode Code

    fn environment_name(environment: &str, name: &str) -> String {
        format!("{ENVIRONMENT_PREFIX}{environment}_{name}")
    }

    /// Why an environment cannot hold secrets, if so: no vault, or nothing hides them from the agent.
    pub fn environment_refusal(&self) -> Option<String> {
        if !self.config.security.redact_tool_output {
            return Some("security.redact_tool_output is off: the agent would read them".into());
        }
        self.vault.unavailable_reason().map(|w| w.to_string())
    }

    /// The secret variables of `e`, for its commands. Nothing when nothing would hide them.
    pub fn of_environment(&self, e: &CodeEnvironment) -> Vec<(String, String)> {
        if self.environment_refusal().is_some() {
            return Vec::new();
        }
        let start = Self::environment_name(&e.id, "").len();
        let names: Vec<String> = e
            .secrets
            .iter()
            .map(|n| Self::environment_name(&e.id, n))
            .collect();
        let found = self.vault.pick(&names).into_iter();
        found.map(|(n, v)| (n[start..].to_owned(), v)).collect()
    }

    pub fn set_of_environment(&self, id: &str, name: &str, value: &str) -> Result<(), String> {
        let done = self.vault.set(&Self::environment_name(id, name), value);
        self.invalidate();
        done.map_err(|e| format!("{name} cannot be kept: {e}"))
    }

    /// Forgets the secrets of an environment, but those named in `keep`.
    pub fn forget_of_environment(&self, id: &str, keep: &std::collections::BTreeSet<String>) {
        let start = Self::environment_name(id, "");
        for n in self.environment_names() {
            if n.strip_prefix(&start).is_some_and(|k| !keep.contains(k)) {
                let _ = self.vault.remove(&n);
            }
        }
        self.invalidate();
    }

    /// À appeler après toute écriture dans le coffre.
    pub fn invalidate(&self) {
        *self.cache.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    /// Le texte sans valeur connue ni forme de secret.
    pub fn redact(&self, text: &str) -> String {
        redact_with(text, &self.known_values())
    }

    /// Seulement les valeurs connues (sans les formes), pour les outils qui rendent les mots de
    /// l'utilisateur tels quels.
    pub fn known_only_fn(self: &Arc<Self>) -> RedactFn {
        let s = self.clone();
        Arc::new(move |t: &str| neo_core::redact::redact_known(t, &s.known_values()))
    }

    /// Le masquage comme fonction partageable (boucle d'agent, journaux).
    pub fn redact_fn(self: &Arc<Self>) -> RedactFn {
        let s = self.clone();
        Arc::new(move |t: &str| s.redact(t))
    }

    /// Les variables que la config déclare (les seules que le coffre accepte) : celles du démarrage et
    /// celles que `config.yaml` nomme depuis (providers et serveurs MCP ajoutés à chaud).
    pub fn declared(
        &self,
    ) -> std::collections::BTreeMap<String, neo_store::secrets::DeclaredSecret> {
        let mut out = declared_secrets(&self.config);
        if let Ok(now) = Config::load(&self.home) {
            out.extend(declared_secrets(&now));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn a_secret_is_found_again_under_the_usual_encodings() {
        let secret = "sk/live+9f?3a7é";
        let forms = encoded_forms(secret);
        let b64 = base64::engine::general_purpose::STANDARD;
        for around in ["", "x", "xy", "xyz"] {
            let text = b64.encode(format!("{around}{secret}{around}"));
            let masked = neo_core::redact::redact_known(&text, &forms);
            assert!(masked.contains("[REDACTED]"), "{around}: {masked}");
            // What stays around the mask is not enough to read a piece of it.
            assert!(masked.replace("[REDACTED]", "").len() <= 14, "{masked}");
        }
        let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
        assert_eq!(neo_core::redact::redact_known(&hex, &forms), "[REDACTED]");
    }
}
