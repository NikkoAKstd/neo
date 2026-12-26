//! Skills : catalogue lu depuis `<home>/skills/`, index du prompt et outils du modèle.
//!
//! Lecture seule, sans prétraitement : un skill est du texte et des fichiers de référence.

mod author;
pub mod backup;
mod catalog;
pub mod diff;
pub(crate) mod frontmatter;
pub mod fsutil;
pub mod guard;
mod index;
pub mod lifecycle;
pub mod manage;
pub mod preprocess;
pub mod sync;
mod tools;

pub use author::{
    check as check_skill_draft, Draft as SkillDraft, SkillAuthor, SkillCreateTool, AGENT_CATEGORY,
    AUTHORING_GUIDANCE, CONTENT_MAX_BYTES as SKILL_CREATE_MAX_BYTES, MAX_AGENT_SKILLS,
    TOOL_NAME as SKILL_CREATE_TOOL,
};
pub(crate) use catalog::read_regular;
pub use catalog::{valid_name, ReloadDiff, SkillCatalog, SkillMeta};
pub use index::{render_index, render_index_with};
pub use tools::{SkillSource, SkillViewTool, SkillsListTool};

/// Nombre maximal de skills retenus par un scan.
pub const MAX_SKILLS: usize = 200;
/// Taille maximale d'un `SKILL.md`.
pub const SKILL_MD_MAX_BYTES: usize = 65_536;
/// Taille maximale de l'en-tête YAML.
pub const FRONTMATTER_MAX_BYTES: usize = 4096;
/// Taille maximale d'un fichier lié servi par `skill_view`.
pub const LINKED_FILE_MAX_BYTES: usize = 262_144;
/// Nombre maximal de fichiers liés par skill (au-delà, le skill est écarté).
pub const MAX_FILES_PER_SKILL: usize = 200;
/// Un plugin regroupe plusieurs skills, des docs et des tests : sa limite est plus large (superpowers : plus de 200).
pub const MAX_FILES_PER_PLUGIN: usize = 1000;
/// Longueur maximale d'une description (en caractères).
pub const DESCRIPTION_MAX_CHARS: usize = 1024;
/// Longueur maximale d'une description dans l'index du prompt.
pub const INDEX_DESCRIPTION_MAX_CHARS: usize = 200;
/// Plafond de sortie de `skill_view`.
pub const SKILL_VIEW_MAX_OUTPUT: usize = 65_536;
