//! neo-extensions : skills (catalogue en lecture seule, index du prompt, outils
//! `skills_list` / `skill_view`), mémoire, client MCP (`mcp`).
//! Ne dépend que de `neo-core` (et `neo-protocol`).

pub mod commands;
pub mod mcp;
pub mod memory;
pub mod prompt;
pub mod skills;
