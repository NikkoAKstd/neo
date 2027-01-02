//! Each person's own key for a model provider (#167, `providers.<name>.keys`). The keys are in the vault, one entry
//! per person and provider, and are used for the turns of their owner only: the calls neo makes beside a turn (titles,
//! summaries, routing, memory) and the work nobody owns use the shared key.

use std::collections::BTreeMap;

use neo_core::llm::KeyChoice;
use neo_store::config::Config;
use neo_store::secrets::{Vault, VaultError};

use crate::extensions::person_key;

const PREFIX: &str = "NEO_MODEL_KEY_";

/// The providers where people put their own key, and whether it is required (`keys: personal`). None in
/// `personal` mode: there is one person, whose key is the server's.
pub fn providers(config: &Config) -> Vec<(String, bool)> {
    if !config.deployment.mode.is_enterprise() {
        return Vec::new();
    }
    config
        .effective_providers()
        .into_iter()
        .filter_map(|(name, p)| p.personal_keys().map(|required| (name, required)))
        .collect()
}

/// The name of the vault entry of `login` for `provider`.
pub fn entry(login: &str, provider: &str) -> String {
    format!("{PREFIX}{}_{}", person_key(login), person_key(provider))
}

/// The keys the turns of `login` are paid with, where they are not the shared ones.
pub fn choices(config: &Config, vault: Option<&Vault>, login: &str) -> BTreeMap<String, KeyChoice> {
    providers(config)
        .into_iter()
        .filter_map(
            |(name, required)| match vault.and_then(|v| v.get(&entry(login, &name))) {
                Some(key) => Some((name, KeyChoice::Own(key))),
                None => required.then_some((name, KeyChoice::Missing)),
            },
        )
        .collect()
}

/// Removes every key of `login`, whatever the providers are now.
pub fn forget(vault: &Vault, login: &str) -> Result<(), VaultError> {
    let theirs = format!("{PREFIX}{}_", person_key(login));
    for name in vault.names() {
        if name.starts_with(&theirs) {
            vault.remove(&name)?;
        }
    }
    Ok(())
}
