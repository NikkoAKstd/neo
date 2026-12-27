//! neo-testkit : faux LLM compatible OpenAI et comparaison de structure JSON.
//! Ne depend d'aucune crate du workspace.

mod fake_llm;
mod shape;

/// Set in the CI jobs that install what the tests need: a test that skips itself fails there.
const REQUIRE_ALL: &str = "NEO_REQUIRE_ALL_TESTS";

/// This machine lacks what the test needs (`why`): says so, and the caller returns. With
/// `NEO_REQUIRE_ALL_TESTS` set, the test fails instead: a green run must not hide it.
#[track_caller]
pub fn skip(why: impl std::fmt::Display) {
    assert!(
        std::env::var_os(REQUIRE_ALL).is_none(),
        "skipped with {REQUIRE_ALL} set: {why}"
    );
    eprintln!("SKIP: {why}");
}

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
