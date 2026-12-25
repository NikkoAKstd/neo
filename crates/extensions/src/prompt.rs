//! Assemblage du prompt système d'une nouvelle session.

use crate::memory::MemorySnapshot;

/// `base`, puis l'index des skills, puis le bloc mémoire, chacun précédé d'une ligne vide et
/// omis s'il est vide. Le bloc mémoire vient **après** l'index (ordre d'upstream).
pub fn assemble_system_prompt(base: &str, memory: &MemorySnapshot, skills_index: &str) -> String {
    let mut out = base.to_owned();
    for part in [skills_index.to_owned(), memory.render()] {
        if !part.is_empty() {
            out.push_str("\n\n");
            out.push_str(&part);
        }
    }
    out
}
