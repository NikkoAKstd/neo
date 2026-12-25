//! Assemblage du prompt système : base, index des skills, puis bloc mémoire.

use neo_extensions::memory::MemorySnapshot;
use neo_extensions::prompt::assemble_system_prompt;

fn snap(memory: Option<&str>, user: Option<&str>) -> MemorySnapshot {
    MemorySnapshot {
        memory: memory.map(str::to_owned),
        user: user.map(str::to_owned),
    }
}

#[test]
fn base_seule_quand_tout_est_vide() {
    assert_eq!(
        assemble_system_prompt("base", &snap(None, None), ""),
        "base"
    );
}

#[test]
fn index_puis_memoire_separes_par_une_ligne_vide() {
    let p = assemble_system_prompt("base", &snap(Some("M"), Some("U")), "## Skills\nx");
    assert_eq!(p, "base\n\n## Skills\nx\n\nM\n\nU");
}

#[test]
fn memoire_seule_ou_index_seul() {
    assert_eq!(
        assemble_system_prompt("base", &snap(Some("M"), None), ""),
        "base\n\nM"
    );
    assert_eq!(
        assemble_system_prompt("base", &snap(None, None), "IDX"),
        "base\n\nIDX"
    );
}
