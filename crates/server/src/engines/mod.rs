//! Harnais externes : Claude Code, Codex, Kimi… mènent le tour à la place de l'agent de Neo.
//!
//! Un modèle dont le provider est de type `engine-*` n'est pas appelé par l'API : le serveur lance le programme du
//! harnais (`command` + `args`), lui donne le message, lit ce qu'il émet (une ligne JSON par événement) et le
//! traduit en événements de tour, exactement ceux de l'agent natif : l'interface, l'historique, l'interruption, les
//! coûts et les notifications n'y voient pas de différence. Le harnais garde SA boucle d'outils et SES permissions
//! (il ne passe pas par les approbations de Neo) : c'est dit dans la doc et réservé à l'administrateur.
//!
//! Le processus ne reçoit de l'environnement du serveur que `PATH`, `HOME` et la locale, plus `env` du provider.
//! Les erreurs ne citent jamais sa sortie d'erreur ; un identifiant de fil (reprise) est gardé par session.

pub mod auth;
mod drivers;
pub mod install;
pub mod levels;
mod run;

pub use drivers::{parse_claude, parse_codex, parse_copilot, parse_kimi, parse_opencode, Ev};
pub use run::{run_turn, slot, token_secret, EngineRequest, EngineSandbox};
