//! neo-testkit : faux LLM compatible OpenAI et comparaison de structure JSON.
//! Ne depend d'aucune crate du workspace.

mod fake_llm;
mod shape;

pub use fake_llm::{first_user_message, FakeLlm, Scripted, ScriptedToolCall};
pub use shape::assert_same_shape;

/// Un enregistrement du serveur d'origine (`tests/contract/recorded`, gardé brut), relu avec nos noms : le
/// contrat est le même, `hermes_home` s'appelle ici `neo_home` et le produit Neo.
pub fn with_our_names(recorded: &str) -> String {
    recorded
        .replace("Hermes Agent", "Neo")
        .replace("Hermes", "Neo")
        .replace("hermes", "neo")
}
