//! `neo`: chat en terminal sur le même noyau que le serveur, sans serveur.
//!
//! Le binaire s'appelle `neo`, comme celui de hermes-agent, pour que les outils qui
//! l'appellent (`neo chat -q …`, `neo sessions list`, `neo --resume <id>`) marchent
//! tels quels. Il n'ouvre aucun port : il assemble le même [`neo_server::AppState`] que
//! `neo-server` (agent, outils du démon, skills, mémoire, MCP, politique d'approbation,
//! base SQLite et `config.yaml` partagés) et exécute les tours dans le processus. Seuls les
//! cartes d'approbation et `clarify` changent d'interface : elles s'affichent dans le terminal
//! (voir [`front`]).

pub mod acp;
mod agent_file;
mod agent_folders;
pub mod args;
pub mod attach;
pub mod backup;
pub mod bridge;
pub mod chat;
pub mod cmd;
pub mod code;
pub mod commit;
pub mod computer;
pub mod dial;
pub mod engine;
pub mod eval;
pub mod fan;
pub mod finder;
pub mod front;
pub mod fx;
pub mod input;
pub mod json_out;
pub mod local;
pub mod markdown;
pub mod mcp_serve;
pub mod models;
pub mod oracle;
pub mod plugins;
pub mod remote;
pub mod render;
pub mod repl;
mod retention;
pub mod setup;
pub mod skills;
pub mod status;
pub mod stream_in;
pub mod studio;
pub mod talk;
pub mod term;
pub mod turns;
pub mod ui;
pub mod update;
pub mod util;

use std::fmt;

/// Erreur affichable de la CLI (un message pour l'utilisateur).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError(pub String);

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CliError {}

pub type Result<T> = std::result::Result<T, CliError>;

/// Convertit n'importe quelle erreur affichable en [`CliError`].
impl From<neo_server::fullbackup::Error> for CliError {
    fn from(e: neo_server::fullbackup::Error) -> Self {
        CliError(e.0)
    }
}

pub fn cli_err<E: fmt::Display>(e: E) -> CliError {
    CliError(e.to_string())
}
