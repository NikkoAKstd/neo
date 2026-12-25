//! Cas d'approbation ajoutés par upstream entre v0.23.1 et v0.23.5 (`tests/tools/test_approval_*`,
//! `test_hardline_*`, `test_docker_destruction_approval`) : la liste est extraite des tests
//! paramétrés d'upstream (`data/approval_v0235.json` : `yes` = doit être signalée, `no` = ne doit
//! pas l'être). Les écarts connus sont dans `KNOWN_GAPS`.

use neo_core::approval::detect::dangerous;
use neo_core::approval::floor::{clean_text, hardline};
use neo_core::approval::shell::parse;
use serde::Deserialize;

#[derive(Deserialize)]
struct Cases {
    yes: Vec<(String, String)>,
    no: Vec<(String, String)>,
}

/// Flagged by the approval rules, or refused outright by the hard floor.
fn flag(c: &str) -> Option<&'static str> {
    let parsed = parse(&clean_text(c));
    dangerous(c, &parsed).or_else(|| hardline(&parsed).map(|h| h.description()))
}

fn cases() -> Cases {
    serde_json::from_str(include_str!("data/approval_v0235.json")).unwrap()
}

/// Écarts connus, sans objet ou assumés : la CLI `neo config set` d'upstream n'existe pas ici (la
/// config se change par l'outil `config`, au plancher), `bash -n -e` est propre au motif regex
/// d'upstream (voir `approval_detect.rs`), et `tee a=/root/.bashrc` est un nom de fichier relatif.
fn known_gap(f: &str, cmd: &str) -> bool {
    f == "test_approval_hermes_config_set.py"
        || cmd.contains("bash -n -e")
        || cmd == "tee a=/root/.bashrc"
}

#[test]
fn what_upstream_flags_since_v0_23_1_is_flagged() {
    let missed: Vec<String> = cases()
        .yes
        .iter()
        .filter(|(f, cmd)| !known_gap(f, cmd) && flag(cmd).is_none())
        .map(|(f, cmd)| format!("{f}: {cmd}"))
        .collect();
    assert!(
        missed.is_empty(),
        "{} not flagged:\n{}",
        missed.len(),
        missed.join("\n")
    );
}

#[test]
fn what_upstream_leaves_alone_since_v0_23_1_is_not_flagged() {
    let wrong: Vec<String> = cases()
        .no
        .iter()
        .filter(|(_, cmd)| flag(cmd).is_some())
        .map(|(f, cmd)| format!("{f}: {cmd}"))
        .collect();
    assert!(
        wrong.is_empty(),
        "{} wrongly flagged:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
