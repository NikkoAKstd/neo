//! `semantic`: search by meaning in the documents, in addition to the search by words. On the floor of the `config`
//! tool: with a remote model, the text of the documents leaves the machine.

use serde::{Deserialize, Serialize};

use crate::config::ConfigError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SemanticSettings {
    pub enabled: bool,
    /// A provider declared in `providers` (or `default`), of the kind `openai-compatible`: `/embeddings` is called.
    pub provider: String,
    /// The embedding model, as the provider names it.
    pub model: String,
    /// The machine the text of the documents may be sent to: the host of the provider's address, written again. Not
    /// needed for a model on this machine. Nothing is sent while it is another one.
    pub send_to: String,
    /// What some models want before a question and before a passage (`query: `, `passage: `).
    pub query_prefix: String,
    pub document_prefix: String,
    /// Tokens the index may use per day, 0: no limit.
    pub max_tokens_per_day: u64,
    /// Price of the model, dollars for a million tokens, for the spending.
    pub usd_per_million: f64,
    /// How long a search waits for the model, milliseconds (200..=20000). Past it, the words answer alone.
    pub timeout_ms: u64,
}

impl Eq for SemanticSettings {}

impl Default for SemanticSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: String::new(),
            model: String::new(),
            send_to: String::new(),
            query_prefix: String::new(),
            document_prefix: String::new(),
            max_tokens_per_day: 5_000_000,
            usd_per_million: 0.0,
            timeout_ms: 3000,
        }
    }
}

impl SemanticSettings {
    pub(crate) fn validate(&self) -> Result<(), ConfigError> {
        let checks = [
            (
                !self.enabled || (!self.provider.is_empty() && !self.model.is_empty()),
                "semantic.enabled needs semantic.provider and semantic.model",
            ),
            (
                self.model.len() <= 200 && !self.model.chars().any(char::is_control),
                "semantic.model is not a model name",
            ),
            (
                self.query_prefix.len() <= 200 && self.document_prefix.len() <= 200,
                "semantic prefixes: at most 200 bytes",
            ),
            (
                self.usd_per_million.is_finite() && (0.0..=1000.0).contains(&self.usd_per_million),
                "semantic.usd_per_million must be in 0..=1000",
            ),
            (
                (200..=20_000).contains(&self.timeout_ms),
                "semantic.timeout_ms must be in 200..=20000",
            ),
        ];
        match checks.iter().find(|(ok, _)| !ok) {
            Some((_, why)) => Err(ConfigError::Invalid((*why).into())),
            None => Ok(()),
        }
    }

    /// How the spending and the budget name it.
    pub fn ledger_name(&self) -> String {
        format!("{} (search by meaning)", self.model)
    }

    /// What the vectors depend on: vectors of another one cannot be compared.
    pub fn signature(&self) -> String {
        let prefix = &self.document_prefix;
        format!("{}/{}\n{prefix}", self.provider, self.model)
    }
}
