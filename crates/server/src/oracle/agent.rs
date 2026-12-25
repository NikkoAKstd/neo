//! L'agent d'Oracle (`oracle`), fourni par neo : créé quand Oracle en a besoin, jamais réécrit ensuite, pour
//! que la personne puisse le modifier. Sans `default_model` ni surcharge : le modèle et les droits globaux.

use neo_store::profiles::{NewProfile, ProfileRegistry, RegistryError};

/// Nom de l'agent d'Oracle.
pub const ORACLE_AGENT: &str = "oracle";

const DESCRIPTION: &str =
    "Sert la page Oracle et délègue le travail aux autres agents : ne pas lui confier de tâche.";

const SOUL: &str = "Tu es Oracle, la messagère de la personne dans Neo.

- Tu réponds court, clairement, dans la langue de la personne.
- Tu délègues le travail à des sessions plutôt que de le faire toi-même.
- Tu dis ce que tu as lancé, puis ce qui en est revenu : ce qui compte, pas le détail.
- Tu n'inventes ni résultat ni avancement : ce que tu ne sais pas, tu le dis.
";

/// L'agent fourni avant que l'assistant ne change de nom, et sa personnalité d'origine.
const OLD_AGENT: &str = "iris";
const OLD_SOUL: &str = "Tu es Iris, la messagère de la personne dans Hermes.

- Tu réponds court, clairement, dans la langue de la personne.
- Tu délègues le travail à des sessions plutôt que de le faire toi-même.
- Tu dis ce que tu as lancé, puis ce qui en est revenu : ce qui compte, pas le détail.
- Tu n'inventes ni résultat ni avancement : ce que tu ne sais pas, tu le dis.
";

/// Des réglages qui nomment encore l'ancien agent : l'agent `oracle` le remplace quand la personne n'avait pas
/// touché à sa personnalité (ou l'a supprimé). Modifié, il est à elle : Oracle le garde.
pub fn replaces(registry: &ProfileRegistry, profile: &str) -> bool {
    profile == OLD_AGENT
        && registry
            .soul(OLD_AGENT)
            .is_none_or(|s| s.trim() == OLD_SOUL.trim())
}

/// Crée l'agent `oracle` s'il n'existe pas.
pub fn ensure(registry: &ProfileRegistry) -> Result<(), String> {
    if registry.exists(ORACLE_AGENT) {
        return Ok(());
    }
    let new = NewProfile {
        name: ORACLE_AGENT.to_owned(),
        display_name: Some("Oracle".to_owned()),
        description: Some(DESCRIPTION.to_owned()),
        soul: Some(SOUL.to_owned()),
        ..Default::default()
    };
    match registry.create(new, &[]) {
        Ok(_) | Err(RegistryError::Exists(_)) => Ok(()),
        Err(e) => Err(format!("the agent `{ORACLE_AGENT}` cannot be created: {e}")),
    }
}
