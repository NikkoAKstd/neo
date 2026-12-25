//! Plancher de l'approbation : cas portés des tests upstream (`tests/tools/test_hardline_*`,
//! `test_approval_ansi_c_quoting`, ...). Les tables sont générées dans `approval_cases/mod.rs`.

mod approval_cases;

use approval_cases::*;
use neo_core::approval::floor::hardline;
use neo_core::approval::shell::parse;

fn blocked(c: &str) -> bool {
    hardline(&parse(&neo_core::approval::floor::clean_text(c))).is_some()
}

/// Cas upstream que ce portage ne reprend pas, avec la raison (voir la table de parité).
const SKIP_BLOCK: &[&str] = &[];
const SKIP_ALLOW: &[&str] = &[];

#[test]
fn hardline_blocks_what_upstream_blocks() {
    let mut bad = Vec::new();
    for c in HARD_BLOCK.iter().filter(|c| !SKIP_BLOCK.contains(c)) {
        if !blocked(c) {
            bad.push(*c);
        }
    }
    assert!(bad.is_empty(), "{} not blocked:\n{:#?}", bad.len(), bad);
}

#[test]
fn hardline_allows_what_upstream_allows() {
    let mut bad = Vec::new();
    for c in HARD_ALLOW.iter().filter(|c| !SKIP_ALLOW.contains(c)) {
        if blocked(c) {
            bad.push(*c);
        }
    }
    assert!(bad.is_empty(), "{} wrongly blocked:\n{:#?}", bad.len(), bad);
}
